package api

// The hardening work through the REAL router: outgoing attachments, delivery
// resolution, required idempotency, entitlement bookkeeping, retention policy.

import (
	"bytes"
	"context"
	"errors"
	"github.com/google/uuid"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"net/textproto"
	"strings"
	"testing"

	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/service"
	"github.com/task-board/messaging-svc/internal/store"
)

type apiStub struct{ verdict scan.Verdict }

func (s *apiStub) Scan(context.Context, []byte) (scan.Result, error) {
	if s.verdict == scan.Clean {
		return scan.Result{Verdict: scan.Clean, Scanner: "stub"}, nil
	}
	if s.verdict == scan.Infected {
		return scan.Result{Verdict: scan.Infected, Signature: "Test.Sig", Scanner: "stub"}, nil
	}
	return scan.Result{Verdict: scan.Unavailable}, errors.New("down")
}
func (s *apiStub) Ping(context.Context) error { return nil }
func (s *apiStub) Name() string               { return "stub" }

var pdf = []byte("%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n")

func upload(f *extFixture, token, accountID, filename, ctype string, data []byte, accountFirst bool) (int, []byte) {
	var buf bytes.Buffer
	mw := multipart.NewWriter(&buf)
	field := func() {
		if accountID != "" {
			_ = mw.WriteField("accountId", accountID)
		}
	}
	if accountFirst {
		field()
	}
	h := textproto.MIMEHeader{}
	h.Set("Content-Disposition", `form-data; name="file"; filename="`+filename+`"`)
	h.Set("Content-Type", ctype)
	w, _ := mw.CreatePart(h)
	_, _ = w.Write(data)
	if !accountFirst {
		field()
	}
	_ = mw.Close()
	req := httptest.NewRequest("POST", "/api/v1/mail/ext/attachments", &buf)
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("Content-Type", mw.FormDataContentType())
	rec := httptest.NewRecorder()
	f.router.ServeHTTP(rec, req)
	return rec.Code, rec.Body.Bytes()
}

func TestExtMailUploadPipelineOverHTTP(t *testing.T) {
	f := newExtFixture(t)
	acct := f.connect(t, f.ada)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	stub := &apiStub{verdict: scan.Clean}
	f.svc.Scanner = stub

	code, body := upload(f, tok, acct, "report.pdf", "application/pdf", pdf, true)
	if code != http.StatusCreated {
		t.Fatalf("%d %s", code, body)
	}
	att := decodeJ[struct {
		ID, Filename string
		Size         int
	}](t, body)
	if att.ID == "" || att.Filename != "report.pdf" || att.Size != len(pdf) {
		t.Fatalf("%+v", att)
	}

	// Refusals carry stable machine codes.
	cases := []struct {
		name  string
		do    func() (int, []byte)
		code  int
		match string
	}{
		{"executable", func() (int, []byte) {
			return upload(f, tok, acct, "setup.exe", "application/octet-stream", append([]byte("MZ"), make([]byte, 100)...), true)
		}, 422, "attachment_blocked_type"},
		{"type mismatch", func() (int, []byte) {
			return upload(f, tok, acct, "photo.png", "image/png", append([]byte("PK\x03\x04"), make([]byte, 50)...), true)
		}, 422, "attachment_type_mismatch"},
		{"file before accountId", func() (int, []byte) { return upload(f, tok, acct, "a.pdf", "application/pdf", pdf, false) }, 400, ""},
		{"no accountId", func() (int, []byte) { return upload(f, tok, "", "a.pdf", "application/pdf", pdf, true) }, 400, ""},
		{"bad accountId", func() (int, []byte) { return upload(f, tok, "nope", "a.pdf", "application/pdf", pdf, true) }, 400, ""},
		{"someone else's mailbox", func() (int, []byte) {
			return upload(f, f.tokenPlan(f.grace, f.org, "enterprise"), acct, "a.pdf", "application/pdf", pdf, true)
		}, 404, ""},
		{"free plan", func() (int, []byte) {
			return upload(f, f.tokenPlan(f.ada, f.org, "free"), acct, "a.pdf", "application/pdf", pdf, true)
		}, 403, "plan_required"},
	}
	for _, c := range cases {
		code, body := c.do()
		if code != c.code || (c.match != "" && !strings.Contains(string(body), c.match)) {
			t.Errorf("%s: %d %s (want %d %q)", c.name, code, body, c.code, c.match)
		}
	}
	stub.verdict = scan.Infected
	if code, body := upload(f, tok, acct, "x.pdf", "application/pdf", pdf, true); code != 422 || !strings.Contains(string(body), "attachment_infected") {
		t.Errorf("infected: %d %s", code, body)
	}
	stub.verdict = scan.Unavailable
	if code, body := upload(f, tok, acct, "x.pdf", "application/pdf", pdf, true); code != 503 || !strings.Contains(string(body), "attachment_scan_unavailable") {
		t.Errorf("scanner down: %d %s", code, body)
	}
	stub.verdict = scan.Clean

	// The body is streamed and capped: far more than the limit is refused, not buffered.
	f.srv.extCfg.SendAttachmentsMax = 64 << 10
	huge := bytes.Repeat([]byte("A"), 2<<20)
	if code, _ := upload(f, tok, acct, "big.bin", "application/octet-stream", huge, true); code < 400 {
		t.Fatalf("a 2 MiB upload against a 64 KiB limit returned %d", code)
	}
	f.srv.extCfg.SendAttachmentsMax = 0

	// Send with the staged file; the staged file is consumed.
	send := map[string]any{"accountId": acct, "to": []map[string]string{{"address": "bob@example.org"}}, "subject": "With file",
		"bodyText": "see attached", "idempotencyKey": "k-attach", "attachmentIds": []string{att.ID}}
	code, body = f.do("POST", "/api/v1/mail/ext/send", tok, send)
	if code != http.StatusAccepted {
		t.Fatalf("%d %s", code, body)
	}
	outID := decodeJ[struct{ OutgoingID string }](t, body).OutgoingID
	(&service.Sender{Service: f.svc, WorkerID: "t"}).RunOnce(context.Background())
	if m := f.smtp.Messages(); len(m) != 1 || !strings.Contains(m[0].Data, "filename=report.pdf") {
		t.Fatalf("%+v", m)
	}
	// Retrying the identical request is the same send; reusing the consumed file is refused.
	if code, body := f.do("POST", "/api/v1/mail/ext/send", tok, send); code != http.StatusAccepted || decodeJ[struct{ OutgoingID string }](t, body).OutgoingID != outID {
		t.Fatalf("retry: %d %s", code, body)
	}
	send["idempotencyKey"] = "k-other"
	if code, body := f.do("POST", "/api/v1/mail/ext/send", tok, send); code != http.StatusConflict || !strings.Contains(string(body), "attachment_gone") {
		t.Fatalf("reuse: %d %s", code, body)
	}
	send["attachmentIds"] = []string{"not-a-uuid"}
	if code, _ := f.do("POST", "/api/v1/mail/ext/send", tok, send); code != http.StatusBadRequest {
		t.Fatalf("bad id: %d", code)
	}

	// Remove a staged file: owner yes, stranger no.
	code, body = upload(f, tok, acct, "again.pdf", "application/pdf", pdf, true)
	id2 := decodeJ[struct{ ID string }](t, body).ID
	if c, _ := f.do("DELETE", "/api/v1/mail/ext/attachments/"+id2, f.tokenPlan(f.grace, f.org, "enterprise"), nil); c != http.StatusNotFound {
		t.Fatalf("stranger delete: %d", c)
	}
	if c, _ := f.do("DELETE", "/api/v1/mail/ext/attachments/"+id2, tok, nil); c != http.StatusNoContent {
		t.Fatalf("owner delete: %d", c)
	}
}

func TestExtMailSendRequiresAnIdempotencyKey(t *testing.T) {
	f := newExtFixture(t)
	acct := f.connect(t, f.ada)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	send := map[string]any{"accountId": acct, "to": []map[string]string{{"address": "bob@example.org"}}, "subject": "x", "bodyText": "y"}
	code, body := f.do("POST", "/api/v1/mail/ext/send", tok, send)
	if code != http.StatusBadRequest || !strings.Contains(string(body), "idempotency_key_required") {
		t.Fatalf("%d %s", code, body)
	}
}

func TestExtMailAmbiguousSendResolutionOverHTTP(t *testing.T) {
	f := newExtFixture(t)
	acct := f.connect(t, f.ada)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	f.smtp.DropAfterData.Store(true)
	send := map[string]any{"accountId": acct, "to": []map[string]string{{"address": "bob@example.org"}}, "subject": "x", "bodyText": "y", "idempotencyKey": "k1"}
	_, body := f.do("POST", "/api/v1/mail/ext/send", tok, send)
	id := decodeJ[struct{ OutgoingID string }](t, body).OutgoingID
	snd := &service.Sender{Service: f.svc, WorkerID: "t"}
	snd.RunOnce(context.Background())

	_, body = f.do("GET", "/api/v1/mail/ext/outgoing/"+id, tok, nil)
	st := decodeJ[struct{ Status, Error string }](t, body)
	if st.Status != "ambiguous" || st.Error != "outcome_unknown" {
		t.Fatalf("%s", body)
	}
	other := f.tokenPlan(f.grace, f.org, "enterprise")
	if c, _ := f.do("POST", "/api/v1/mail/ext/outgoing/"+id+"/resend", other, nil); c != http.StatusNotFound {
		t.Fatalf("stranger resend: %d", c)
	}
	if c, _ := f.do("POST", "/api/v1/mail/ext/outgoing/not-a-uuid/resend", tok, nil); c != http.StatusBadRequest {
		t.Fatalf("bad id: %d", c)
	}
	f.smtp.DropAfterData.Store(false)
	if c, _ := f.do("POST", "/api/v1/mail/ext/outgoing/"+id+"/resend", tok, nil); c != http.StatusNoContent {
		t.Fatalf("resend: %d", c)
	}
	snd.RunOnce(context.Background())
	_, body = f.do("GET", "/api/v1/mail/ext/outgoing/"+id, tok, nil)
	if st := decodeJ[struct{ Status, Resolution string }](t, body); st.Status != "sent" || st.Resolution != "user_resend" {
		t.Fatalf("%s", body)
	}
	// Only an ambiguous send can be resolved.
	if c, body := f.do("POST", "/api/v1/mail/ext/outgoing/"+id+"/discard", tok, nil); c != http.StatusConflict || !strings.Contains(string(body), "not_ambiguous") {
		t.Fatalf("%d %s", c, body)
	}
}

func TestExtMailEntitlementBookkeepingOverHTTP(t *testing.T) {
	f := newExtFixture(t)
	ctx := context.Background()
	tok := f.tokenPlan(f.ada, f.org, "enterprise")

	// auth-svc said "free"; a (stale) enterprise token must not undo it.
	if err := f.srv.store.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: f.org, Plan: "free", Source: "auth-svc"}); err != nil {
		t.Fatal(err)
	}
	f.do("GET", "/api/v1/mail/ext/accounts", tok, nil)
	if facts, _ := f.srv.store.GetExtEligibilityFacts(ctx, f.org, f.ada); facts.Plan != "free" {
		t.Fatalf("a member's token overrode auth-svc: %q", facts.Plan)
	}
	// An org nobody has asked auth-svc about yet is SEEDED from the token.
	fresh := uuid.NewString()
	freshUser := uuid.NewString()
	f.exec(`INSERT INTO user_projection (user_id, org_id, username, display_name) VALUES ($1,$2,$3,$3)`, freshUser, fresh, "fresh-"+freshUser[:6])
	f.do("GET", "/api/v1/mail/ext/accounts", f.tokenPlan(freshUser, fresh, "enterprise"), nil)
	if facts, _ := f.srv.store.GetExtEligibilityFacts(ctx, fresh, freshUser); !facts.HavePlan || facts.Plan != "enterprise" {
		t.Fatalf("%+v", facts)
	}
	// Tokens without a plan record nothing.
	other := uuid.NewString()
	f.do("GET", "/api/v1/mail/ext/accounts", f.tokenPlan(uuid.NewString(), other, ""), nil)
	if facts, _ := f.srv.store.GetExtEligibilityFacts(ctx, other, uuid.NewString()); facts.HavePlan {
		t.Fatal("an empty plan claim was recorded")
	}
}

func TestExtMailAccountListingShowsWhyAMailboxIsPaused(t *testing.T) {
	f := newExtFixture(t)
	acct := f.connect(t, f.ada)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	if err := f.srv.store.SetExtPausedReason(context.Background(), f.org, acct, "plan_required"); err != nil {
		t.Fatal(err)
	}
	_, body := f.do("GET", "/api/v1/mail/ext/accounts", tok, nil)
	l := decodeJ[struct {
		Accounts []struct {
			PausedReason string
			StoredBytes  int64
			Status       string
		}
	}](t, body)
	if len(l.Accounts) != 1 || l.Accounts[0].PausedReason != "plan_required" || l.Accounts[0].Status != "active" {
		t.Fatalf("%s", body)
	}
}

func TestExtMailRetentionIsCappedByTheOrgPolicy(t *testing.T) {
	f := newExtFixture(t)
	acct := f.connect(t, f.ada)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	f.srv.extCfg.MaxRetentionDays = 30
	for _, d := range []int{31, 365, 3650} {
		if c, _ := f.do("PATCH", "/api/v1/mail/ext/accounts/"+acct, tok, map[string]any{"retentionDays": d}); c != http.StatusBadRequest {
			t.Errorf("retention %d beyond the org's 30-day policy accepted (%d)", d, c)
		}
	}
	if c, _ := f.do("PATCH", "/api/v1/mail/ext/accounts/"+acct, tok, map[string]any{"retentionDays": 30}); c != http.StatusNoContent {
		t.Fatalf("%d", c)
	}
}
