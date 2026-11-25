package api

// External mail through the REAL router: real JWT verification, handlers, service,
// store and Postgres with RLS enforcing; real IMAP and SMTP servers over real TLS;
// a real clamd when CLAMAV_TEST_ADDR is set. Opt-in (MESSAGING_API_TEST_DATABASE_URL,
// a NON-superuser role — see meeting_series_http_db_test.go).

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/base64"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/config"
	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/service"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/extmail/syncer"
	"github.com/task-board/messaging-svc/internal/store"
)

type extFixture struct {
	*httpFixture
	imap *imaptest.Server
	smtp *smtptest.Server
	svc  *service.Service
}

func (f *extFixture) tokenPlan(user, org, plan string) string {
	head := b64([]byte(`{"alg":"EdDSA","typ":"JWT","kid":"t"}`))
	now := time.Now().Unix()
	body, _ := json.Marshal(map[string]any{
		"iss": "task-board", "sub": user, "org_id": org, "username": "u", "roles": []string{"member"}, "plan": plan,
		"iat": now, "exp": now + 3600,
	})
	signing := head + "." + b64(body)
	return signing + "." + b64(ed25519.Sign(f.priv, []byte(signing)))
}

func newExtFixture(t *testing.T) *extFixture {
	t.Helper()
	f := newHTTPFixture(t)
	im := imaptest.Start(t, imaptest.ImplicitTLS)
	sm := smtptest.Start(t, smtptest.ImplicitTLS)
	im.SetBearerToken("good-token")
	var scanner scan.Scanner = scan.None{}
	if addr := os.Getenv("CLAMAV_TEST_ADDR"); addr != "" {
		scanner = &scan.ClamAV{Addr: addr, Timeout: 30 * time.Second, MaxBytes: 25 << 20}
	}
	oc := &oauth.Client{
		Apps:     map[string]oauth.App{oauth.Microsoft: {ClientID: "id", ClientSecret: "s"}, oauth.Gmail: {ClientID: "id", ClientSecret: "s"}},
		Override: map[string]oauth.Endpoints{oauth.Microsoft: {Authorize: "https://login.example/auth", Token: "http://127.0.0.1:1/unused"}},
	}
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	svc := &service.Service{
		Store: f.srv.store, OAuth: oc, Tokens: &oauth.Source{Store: f.srv.store, Client: oc}, Scanner: scanner,
		Policy: netguard.Policy{AllowPrivate: true, Ports: []int{im.Port, sm.Port}}, Log: log, TLSRoots: im.Roots,
		Cfg: service.Config{RedirectBase: "https://app.example/api/messaging/ext-mail/oauth/callback", WebBase: "https://app.example", AttachmentMax: 25 << 20},
	}
	cfg := config.ExtMailConfig{Enabled: true, OAuthRedirectBase: svc.Cfg.RedirectBase, WebBase: "https://app.example"}
	srv := NewServer(f.srv.store, f.srv.verifier, log, nil, nil, config.MediaConfig{MaxBytes: 100 << 20}, config.MapsConfig{}, nil).WithExtMail(svc, cfg)
	f.router = srv.Router("http://localhost:5173")
	f.srv = srv
	if err := srv.store.UpsertExtOrgState(context.Background(), store.ExtOrgState{OrgID: f.org, Plan: "enterprise", Source: "auth-svc"}); err != nil {
		t.Fatal(err)
	}
	return &extFixture{httpFixture: f, imap: im, smtp: sm, svc: svc}
}

func (f *extFixture) connectBody() map[string]any {
	return map[string]any{"email": f.imap.User, "displayName": "Ada", "username": f.imap.User, "password": f.imap.Pass,
		"imapHost": f.imap.Host, "imapPort": f.imap.Port, "imapSecurity": "tls",
		"smtpHost": f.smtp.Host, "smtpPort": f.smtp.Port, "smtpSecurity": "tls"}
}

func decodeJ[T any](t *testing.T, b []byte) T {
	t.Helper()
	var v T
	if err := json.Unmarshal(b, &v); err != nil {
		t.Fatalf("decode %q: %v", b, err)
	}
	return v
}

func (f *extFixture) connect(t *testing.T, user string) string {
	t.Helper()
	code, body := f.do("POST", "/api/v1/mail/ext/accounts", f.tokenPlan(user, f.org, "enterprise"), f.connectBody())
	if code != http.StatusCreated {
		t.Fatalf("connect: %d %s", code, body)
	}
	return decodeJ[struct{ ID string }](t, body).ID
}

func (f *extFixture) syncAll(t *testing.T) {
	t.Helper()
	w := syncer.New(f.srv.store, f.svc.Tokens, syncer.Config{Policy: f.svc.Policy, TLSRoots: f.imap.Roots,
		Logger: slog.New(slog.NewTextHandler(io.Discard, nil))})
	// Only this fixture's account(s) are due: make everything due, then sync once.
	f.exec(`UPDATE ext_mail_accounts SET next_sync_at = now() - interval '1 second', lease_until = NULL WHERE org_id = $1`, f.org)
	w.RunOnce(context.Background())
}

func (f *extFixture) internalMail(t *testing.T, from, to, subject string) {
	t.Helper()
	ctx := context.Background()
	f.exec(`UPDATE user_projection SET email = $2 WHERE user_id = $1`, from, "u-"+from[:8]+"@acme.test")
	f.exec(`UPDATE user_projection SET email = $2 WHERE user_id = $1`, to, "u-"+to[:8]+"@acme.test")
	id, err := f.srv.store.CreateMailDraft(ctx, f.org, from)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := f.srv.store.SendMail(ctx, store.SendMailInput{OrgID: f.org, UserID: from, MailID: id,
		To: []string{"u-" + to[:8] + "@acme.test"}, Subject: subject, BodyText: "internal body"}); err != nil {
		t.Fatal(err)
	}
}

func extMsg(id, subject string, at time.Time) string {
	return "From: Bob <bob@example.org>\nTo: ada@example.com\nSubject: " + subject + "\nMessage-ID: <" + id + "@example.org>\nContent-Type: text/plain\n\nexternal body\n"
}

func TestExtMailRoutesDoNotExistWhenDisabled(t *testing.T) {
	f := newHTTPFixture(t) // default server: EXTMAIL_ENABLED off
	tok := f.token(f.ada, f.org)
	// "unified" is read as a mail id by the pre-existing /mail/{id} route → 400; the
	// route does not exist. Same for the account listing.
	for _, p := range []string{"/api/v1/mail/unified", "/api/v1/mail/ext/accounts"} {
		if code, _ := f.do("GET", p, tok, nil); code != http.StatusBadRequest && code != http.StatusNotFound {
			t.Errorf("%s: %d", p, code)
		}
	}
	if code, _ := f.do("GET", "/ext-mail/oauth/callback/microsoft", "", nil); code != http.StatusNotFound {
		t.Fatalf("callback must not exist when disabled: %d", code)
	}
}

func TestExtMailEveryBodyRouteIsCapped(t *testing.T) {
	f := newExtFixture(t)
	big := strings.Repeat("a", 2<<20)
	for _, c := range []struct{ method, path string }{
		{"POST", "/api/v1/mail/ext/accounts"}, {"PATCH", "/api/v1/mail/ext/accounts/" + uuid.NewString()},
		{"PUT", "/api/v1/mail/ext/accounts/" + uuid.NewString() + "/credentials"},
		{"POST", "/api/v1/mail/ext/oauth/microsoft/start"}, {"POST", "/api/v1/mail/ext/send"},
		{"POST", "/api/v1/mail/ext/messages/" + uuid.NewString() + "/read"},
	} {
		code, _ := f.do(c.method, c.path, f.tokenPlan(f.ada, f.org, "enterprise"), big)
		if code == http.StatusCreated || code == http.StatusOK || code == http.StatusAccepted || code == http.StatusNoContent {
			t.Errorf("%s %s accepted a 2 MiB body (%d)", c.method, c.path, code)
		}
	}
}

func TestExtMailAccountLifecycleAndPlanGate(t *testing.T) {
	f := newExtFixture(t)
	// Free plan cannot connect generic IMAP.
	code, body := f.do("POST", "/api/v1/mail/ext/accounts", f.tokenPlan(f.ada, f.org, "free"), f.connectBody())
	if code != http.StatusForbidden || !strings.Contains(string(body), "plan_required") {
		t.Fatalf("free plan: %d %s", code, body)
	}
	id := f.connect(t, f.ada)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")

	// The listing: capabilities and entitlements, and never a credential.
	code, body = f.do("GET", "/api/v1/mail/ext/accounts", tok, nil)
	if code != 200 {
		t.Fatalf("%d %s", code, body)
	}
	for _, leak := range []string{f.imap.Pass, `"password":`, `"secret`, "token", "Secret", "refresh"} {
		if strings.Contains(string(body), leak) {
			t.Fatalf("account listing contains %q: %s", leak, body)
		}
	}
	l := decodeJ[struct {
		Accounts     []struct{ ID, Provider, Email, Status string }
		Entitlements map[string]bool
		Available    map[string]bool
	}](t, body)
	if len(l.Accounts) != 1 || l.Accounts[0].ID != id || l.Accounts[0].Email != f.imap.User || !l.Entitlements["imap"] || !l.Available["microsoft"] {
		t.Fatalf("%+v", l)
	}
	// Free plan sees its own entitlements: Outlook yes, Gmail and IMAP no.
	_, body = f.do("GET", "/api/v1/mail/ext/accounts", f.tokenPlan(f.grace, f.org, "free"), nil)
	free := decodeJ[struct{ Entitlements map[string]bool }](t, body)
	if !free.Entitlements["microsoft"] || free.Entitlements["gmail"] || free.Entitlements["imap"] {
		t.Fatalf("free entitlements: %+v", free.Entitlements)
	}

	// A colleague in the same org, and a stranger in another, cannot touch it.
	for _, other := range []string{f.tokenPlan(f.grace, f.org, "enterprise"), f.tokenPlan(f.stranger, f.other, "enterprise")} {
		if code, _ := f.do("DELETE", "/api/v1/mail/ext/accounts/"+id, other, nil); code != http.StatusNotFound {
			t.Errorf("foreign delete: %d", code)
		}
		if code, _ := f.do("PATCH", "/api/v1/mail/ext/accounts/"+id, other, map[string]any{"syncEnabled": false}); code != http.StatusNotFound {
			t.Errorf("foreign patch: %d", code)
		}
	}
	// Settings.
	if code, _ := f.do("PATCH", "/api/v1/mail/ext/accounts/"+id, tok, map[string]any{"retentionDays": 30}); code != http.StatusNoContent {
		t.Fatalf("patch: %d", code)
	}
	for _, bad := range []any{map[string]any{"retentionDays": 0}, map[string]any{"retentionDays": 99999}, map[string]any{}, map[string]any{"bogus": 1}} {
		if code, _ := f.do("PATCH", "/api/v1/mail/ext/accounts/"+id, tok, bad); code != http.StatusBadRequest {
			t.Errorf("bad patch %v: %d", bad, code)
		}
	}
	// Wrong password → 422 auth_failed and nothing stored.
	b := f.connectBody()
	b["email"], b["password"] = "other@example.com", "wrong"
	code, body = f.do("POST", "/api/v1/mail/ext/accounts", tok, b)
	if code != http.StatusUnprocessableEntity || !strings.Contains(string(body), "auth_failed") {
		t.Fatalf("%d %s", code, body)
	}
	// Disconnect.
	if code, _ := f.do("DELETE", "/api/v1/mail/ext/accounts/"+id, tok, nil); code != http.StatusNoContent {
		t.Fatalf("delete: %d", code)
	}
	_, body = f.do("GET", "/api/v1/mail/ext/accounts", tok, nil)
	if n := len(decodeJ[struct{ Accounts []any }](t, body).Accounts); n != 0 {
		t.Fatalf("%d accounts remain", n)
	}
}

func TestExtMailConnectIsRateLimited(t *testing.T) {
	f := newExtFixture(t)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	bad := f.connectBody()
	bad["password"] = "wrong"
	var last int
	for i := 0; i < 8; i++ {
		last, _ = f.do("POST", "/api/v1/mail/ext/accounts", tok, bad)
		if last == http.StatusTooManyRequests {
			if i < extConnectBudget {
				t.Fatalf("limited too early (attempt %d)", i+1)
			}
			return
		}
	}
	t.Fatalf("never rate limited (last status %d)", last)
}

func TestUnifiedMailMergesSourcesAndPaginatesWithoutLossOrDuplicates(t *testing.T) {
	f := newExtFixture(t)
	f.connect(t, f.ada)
	// Interleave in time: external, internal, external, internal … (ordered by arrival).
	for i := 0; i < 4; i++ {
		f.imap.Deliver(t, "INBOX", extMsg(uuid.NewString()[:8], "ext-"+string(rune('A'+i)), time.Now()))
		f.syncAll(t)
		f.internalMail(t, f.grace, f.ada, "int-"+string(rune('A'+i)))
		time.Sleep(15 * time.Millisecond)
	}
	f.internalMail(t, f.ada, f.grace, "int-sent-by-ada") // ada's SENT copy
	tok := f.tokenPlan(f.ada, f.org, "enterprise")

	type item struct {
		Source, ID, Folder, Subject, At, AccountEmail string
	}
	type page struct {
		Items      []item
		NextCursor *string
	}
	get := func(q string) page {
		code, body := f.do("GET", "/api/v1/mail/unified?"+q, tok, nil)
		if code != 200 {
			t.Fatalf("%s: %d %s", q, code, body)
		}
		return decodeJ[page](t, body)
	}

	all := get("source=all&folder=inbox&limit=100")
	if len(all.Items) != 8 {
		t.Fatalf("inbox has %d items, want 4 internal + 4 external: %+v", len(all.Items), all.Items)
	}
	var ints, exts int
	for i, it := range all.Items {
		switch it.Source {
		case "INTERNAL":
			ints++
			if it.Folder != "inbox" || !strings.HasPrefix(it.Subject, "int-") || it.AccountEmail != "" {
				t.Errorf("%+v", it)
			}
		case "EXTERNAL":
			exts++
			if it.AccountEmail != f.imap.User || !strings.HasPrefix(it.Subject, "ext-") {
				t.Errorf("%+v", it)
			}
		default:
			t.Errorf("unclassified: %+v", it)
		}
		if i > 0 {
			prev, _ := time.Parse(time.RFC3339Nano, all.Items[i-1].At)
			cur, _ := time.Parse(time.RFC3339Nano, it.At)
			if prev.Before(cur) {
				t.Errorf("not newest-first at %d: %s then %s", i, all.Items[i-1].At, it.At)
			}
		}
	}
	if ints != 4 || exts != 4 {
		t.Fatalf("internal=%d external=%d", ints, exts)
	}
	for _, it := range all.Items {
		if it.Subject == "int-sent-by-ada" {
			t.Fatal("ada's own SENT mail appeared in her inbox")
		}
	}

	// Filters.
	if p := get("source=internal&folder=inbox&limit=100"); len(p.Items) != 4 {
		t.Fatalf("internal only: %d", len(p.Items))
	}
	if p := get("source=external&folder=inbox&limit=100"); len(p.Items) != 4 {
		t.Fatalf("external only: %d", len(p.Items))
	}
	if p := get("source=internal&folder=sent&limit=100"); len(p.Items) != 1 || p.Items[0].Subject != "int-sent-by-ada" {
		t.Fatalf("internal sent: %+v", p.Items)
	}
	if p := get("source=all&folder=inbox&q=ext-b&limit=100"); len(p.Items) != 1 || p.Items[0].Source != "EXTERNAL" {
		t.Fatalf("search: %+v", p.Items)
	}
	if p := get("source=all&folder=inbox&q=int-c&limit=100"); len(p.Items) != 1 || p.Items[0].Source != "INTERNAL" {
		t.Fatalf("search internal: %+v", p.Items)
	}
	acct := decodeJ[struct{ Accounts []struct{ ID string } }](t, mustBody(f.do("GET", "/api/v1/mail/ext/accounts", tok, nil))).Accounts[0].ID
	if p := get("source=all&folder=inbox&accountId=" + acct + "&limit=100"); len(p.Items) != 4 || p.Items[0].Source != "EXTERNAL" {
		t.Fatalf("account filter must exclude internal mail: %+v", p.Items)
	}

	// Pagination across both streams, several page sizes: every item exactly once, in order.
	for _, size := range []int{1, 2, 3, 5} {
		var got []item
		cursor := ""
		for pages := 0; pages < 30; pages++ {
			q := "source=all&folder=inbox&limit=" + string(rune('0'+size))
			if cursor != "" {
				q += "&cursor=" + cursor
			}
			p := get(q)
			got = append(got, p.Items...)
			if p.NextCursor == nil {
				break
			}
			cursor = *p.NextCursor
		}
		if len(got) != len(all.Items) {
			t.Fatalf("page size %d: got %d items, want %d", size, len(got), len(all.Items))
		}
		seen := map[string]bool{}
		for i, it := range got {
			if seen[it.ID] {
				t.Fatalf("page size %d: duplicate %s", size, it.Subject)
			}
			seen[it.ID] = true
			if it.ID != all.Items[i].ID {
				t.Fatalf("page size %d: order differs at %d (%s vs %s)", size, i, it.Subject, all.Items[i].Subject)
			}
		}
	}

	// Another member sees none of ada's external mail, and cannot open it.
	other := f.tokenPlan(f.grace, f.org, "enterprise")
	code, body := f.do("GET", "/api/v1/mail/unified?source=external&limit=100", other, nil)
	if code != 200 || len(decodeJ[page](t, body).Items) != 0 {
		t.Fatalf("grace sees external mail: %d %s", code, body)
	}
	if code, _ := f.do("GET", "/api/v1/mail/ext/messages/"+all.Items[0].ID, other, nil); code != http.StatusNotFound && all.Items[0].Source == "EXTERNAL" {
		t.Fatalf("foreign message read: %d", code)
	}
	for _, bad := range []string{"source=bogus", "folder=bogus", "accountId=nope", "cursor=!!!", "cursor=" + base64.RawURLEncoding.EncodeToString([]byte(`{"e":{"id":"x"}}`))} {
		if code, _ := f.do("GET", "/api/v1/mail/unified?"+bad, tok, nil); code != http.StatusBadRequest {
			t.Errorf("%s: %d", bad, code)
		}
	}
}

func mustBody(_ int, b []byte) []byte { return b }

func TestExtMailMessageActionsAndSendOverHTTP(t *testing.T) {
	f := newExtFixture(t)
	acct := f.connect(t, f.ada)
	f.imap.Deliver(t, "INBOX", extMsg("m1", "Hello ext", time.Now()))
	f.syncAll(t)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	_, body := f.do("GET", "/api/v1/mail/ext/messages?folder=inbox", tok, nil)
	msgs := decodeJ[struct{ Items []struct{ ID string } }](t, body).Items
	if len(msgs) != 1 {
		t.Fatalf("%s", body)
	}
	id := msgs[0].ID

	code, body := f.do("GET", "/api/v1/mail/ext/messages/"+id, tok, nil)
	d := decodeJ[struct {
		Subject, BodyText string
		Source            string
		To                []any
	}](t, body)
	if code != 200 || d.Subject != "Hello ext" || d.Source != "EXTERNAL" || !strings.Contains(d.BodyText, "external body") {
		t.Fatalf("%d %s", code, body)
	}
	if code, _ := f.do("POST", "/api/v1/mail/ext/messages/"+id+"/read", tok, map[string]any{}); code != http.StatusBadRequest {
		t.Fatalf("missing value: %d", code)
	}
	if code, _ := f.do("POST", "/api/v1/mail/ext/messages/"+id+"/read", tok, map[string]any{"value": true}); code != http.StatusNoContent {
		t.Fatalf("read: %d", code)
	}
	if code, _ := f.do("POST", "/api/v1/mail/ext/messages/"+id+"/star", tok, map[string]any{"value": true}); code != http.StatusNoContent {
		t.Fatalf("star: %d", code)
	}
	if code, _ := f.do("POST", "/api/v1/mail/ext/messages/"+id+"/read", f.tokenPlan(f.grace, f.org, "enterprise"), map[string]any{"value": true}); code != http.StatusNotFound {
		t.Fatalf("foreign action: %d", code)
	}
	if code, _ := f.do("POST", "/api/v1/mail/ext/messages/"+id+"/archive", tok, nil); code != http.StatusNoContent {
		t.Fatalf("archive: %d", code)
	}

	// Send: 202, polled to "sent", idempotent via the standard header.
	send := map[string]any{"accountId": acct, "to": []map[string]string{{"name": "Bob", "address": "bob@example.org"}}, "subject": "Hi", "bodyText": "hello"}
	post := func() (int, []byte) {
		req := httptest.NewRequest("POST", "/api/v1/mail/ext/send", bytes.NewReader(extJSON(send)))
		req.Header.Set("Authorization", "Bearer "+tok)
		req.Header.Set("Idempotency-Key", "k-123")
		rec := httptest.NewRecorder()
		f.router.ServeHTTP(rec, req)
		return rec.Code, rec.Body.Bytes()
	}
	c1, b1 := post()
	c2, b2 := post()
	id1, id2 := decodeJ[struct{ OutgoingID string }](t, b1).OutgoingID, decodeJ[struct{ OutgoingID string }](t, b2).OutgoingID
	if c1 != http.StatusAccepted || c2 != http.StatusAccepted || id1 == "" || id1 != id2 {
		t.Fatalf("idempotent send: %d %s / %d %s", c1, b1, c2, b2)
	}
	(&service.Sender{Service: f.svc, WorkerID: "t"}).RunOnce(context.Background())
	_, body = f.do("GET", "/api/v1/mail/ext/outgoing/"+id1, tok, nil)
	if st := decodeJ[struct{ Status string }](t, body).Status; st != "sent" {
		t.Fatalf("%s", body)
	}
	if n := len(f.smtp.Messages()); n != 1 {
		t.Fatalf("delivered %d", n)
	}
	if code, _ := f.do("GET", "/api/v1/mail/ext/outgoing/"+id1, f.tokenPlan(f.grace, f.org, "enterprise"), nil); code != http.StatusNotFound {
		t.Fatalf("outgoing status leaked: %d", code)
	}
	send["subject"] = "bad\r\nBcc: evil@x.com"
	if c, _ := f.do("POST", "/api/v1/mail/ext/send", tok, send); c != http.StatusBadRequest {
		t.Fatalf("injection: %d", c)
	}
}

func TestExtMailAttachmentHTTPContract(t *testing.T) {
	if os.Getenv("CLAMAV_TEST_ADDR") == "" {
		t.Skip("CLAMAV_TEST_ADDR not set")
	}
	f := newExtFixture(t)
	f.connect(t, f.ada)
	pdf := base64.StdEncoding.EncodeToString([]byte("%PDF-1.4\nhi\n"))
	eicar := base64.StdEncoding.EncodeToString([]byte(`X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*`))
	mk := func(subj, ct, name, b64 string) string {
		return "From: c@example.org\nTo: ada@example.com\nSubject: " + subj + "\nMessage-ID: <" + uuid.NewString()[:8] + "@x>\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"B\"\n\n--B\nContent-Type: text/plain\n\nx\n--B\nContent-Type: " + ct + "; name=\"" + name + "\"\nContent-Disposition: attachment; filename=\"" + name + "\"\nContent-Transfer-Encoding: base64\n\n" + b64 + "\n--B--\n"
	}
	f.imap.Deliver(t, "INBOX", mk("good", "application/pdf", "a.pdf", pdf))
	f.imap.Deliver(t, "INBOX", mk("bad", "text/plain", "n.txt", eicar))
	f.syncAll(t)
	tok := f.tokenPlan(f.ada, f.org, "enterprise")
	_, body := f.do("GET", "/api/v1/mail/ext/messages?folder=inbox&q=good", tok, nil)
	gid := decodeJ[struct{ Items []struct{ ID string } }](t, body).Items[0].ID
	_, body = f.do("GET", "/api/v1/mail/ext/messages/"+gid, tok, nil)
	att := decodeJ[struct{ Attachments []struct{ ID string } }](t, body).Attachments[0].ID

	req := httptest.NewRequest("GET", "/api/v1/mail/ext/messages/"+gid+"/attachments/"+att, nil)
	req.Header.Set("Authorization", "Bearer "+tok)
	rec := httptest.NewRecorder()
	f.router.ServeHTTP(rec, req)
	h := rec.Header()
	if rec.Code != 200 || h.Get("X-Content-Type-Options") != "nosniff" || h.Get("Content-Type") != "application/octet-stream" ||
		!strings.HasPrefix(h.Get("Content-Disposition"), "attachment") || !strings.Contains(h.Get("Content-Security-Policy"), "sandbox") ||
		h.Get("Cache-Control") != "private, no-store" {
		t.Fatalf("%d %v", rec.Code, h)
	}
	// Infected → 422 with a stable code; and another member cannot fetch even a clean one.
	_, body = f.do("GET", "/api/v1/mail/ext/messages?folder=inbox&q=bad", tok, nil)
	bid := decodeJ[struct{ Items []struct{ ID string } }](t, body).Items[0].ID
	_, body = f.do("GET", "/api/v1/mail/ext/messages/"+bid, tok, nil)
	batt := decodeJ[struct{ Attachments []struct{ ID string } }](t, body).Attachments[0].ID
	code, body := f.do("GET", "/api/v1/mail/ext/messages/"+bid+"/attachments/"+batt, tok, nil)
	if code != http.StatusUnprocessableEntity || !strings.Contains(string(body), "attachment_infected") {
		t.Fatalf("%d %s", code, body)
	}
	if code, _ := f.do("GET", "/api/v1/mail/ext/messages/"+gid+"/attachments/"+att, f.tokenPlan(f.grace, f.org, "enterprise"), nil); code != http.StatusNotFound {
		t.Fatalf("foreign download: %d", code)
	}
	// No scanner → 503, never a file.
	f.svc.Scanner = scan.None{}
	if code, body := f.do("GET", "/api/v1/mail/ext/messages/"+gid+"/attachments/"+att, tok, nil); code != http.StatusServiceUnavailable || !strings.Contains(string(body), "scan_unavailable") {
		t.Fatalf("no scanner: %d %s", code, body)
	}
}

func TestExtMailOAuthStartAndCallbackOverHTTP(t *testing.T) {
	f := newExtFixture(t)
	tok := f.tokenPlan(f.ada, f.org, "free") // Outlook is free
	req := httptest.NewRequest("POST", "/api/v1/mail/ext/oauth/microsoft/start", strings.NewReader(`{"redirectAfter":"/app/mail"}`))
	req.Header.Set("Authorization", "Bearer "+tok)
	req.Header.Set("Content-Type", "application/json")
	rec := httptest.NewRecorder()
	f.router.ServeHTTP(rec, req)
	if rec.Code != 200 {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
	var cookie *http.Cookie
	for _, c := range rec.Result().Cookies() {
		if c.Name == service.OAuthSessionCookie {
			cookie = c
		}
	}
	if cookie == nil || !cookie.HttpOnly || !cookie.Secure || cookie.SameSite != http.SameSiteLaxMode || cookie.MaxAge <= 0 || cookie.Value == "" {
		t.Fatalf("session cookie not hardened: %+v", cookie)
	}
	u := decodeJ[struct{ URL string }](t, rec.Body.Bytes()).URL
	if !strings.HasPrefix(u, "https://login.example/auth?") || !strings.Contains(u, "code_challenge_method=S256") || strings.Contains(u, cookie.Value) {
		t.Fatalf("authorize url: %s", u)
	}
	// Gmail is not on the free plan; unknown providers are rejected.
	req = httptest.NewRequest("POST", "/api/v1/mail/ext/oauth/gmail/start", nil)
	req.Header.Set("Authorization", "Bearer "+tok)
	rec = httptest.NewRecorder()
	f.router.ServeHTTP(rec, req)
	if rec.Code != http.StatusForbidden {
		t.Fatalf("gmail on free: %d", rec.Code)
	}
	req = httptest.NewRequest("POST", "/api/v1/mail/ext/oauth/yahoo/start", nil)
	req.Header.Set("Authorization", "Bearer "+tok)
	rec = httptest.NewRecorder()
	f.router.ServeHTTP(rec, req)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("unknown provider: %d", rec.Code)
	}

	// The public callback: no JWT; a forged/unknown state is a redirect carrying our own
	// fixed error code, never provider text, and no account appears.
	cb := httptest.NewRequest("GET", "/ext-mail/oauth/callback/microsoft?state=forged&code=x&error_description=%3Cscript%3E", nil)
	rec = httptest.NewRecorder()
	f.router.ServeHTTP(rec, cb)
	loc := rec.Header().Get("Location")
	if rec.Code != http.StatusFound || loc != "https://app.example/app/mail?extmail=invalid_state" {
		t.Fatalf("%d %q", rec.Code, loc)
	}
	if rec.Header().Get("Cache-Control") != "no-store" || rec.Header().Get("Referrer-Policy") != "no-referrer" {
		t.Fatalf("headers: %v", rec.Header())
	}
	_, body := f.do("GET", "/api/v1/mail/ext/accounts", tok, nil)
	if n := len(decodeJ[struct{ Accounts []any }](t, body).Accounts); n != 0 {
		t.Fatal("a forged callback created an account")
	}
}

func extJSON(v any) []byte { b, _ := json.Marshal(v); return b }
