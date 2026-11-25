package service

import (
	"bytes"
	"context"
	"encoding/base64"
	"errors"
	"io"
	"mime"
	"mime/multipart"
	"net/mail"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/mimeparse"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/smtpc"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

var pdfBytes = []byte("%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n")

func refusal(err error) string {
	var r *ErrAttachmentRefused
	if errors.As(err, &r) {
		return r.Verdict
	}
	return ""
}

// stubScanner answers from a function, counting calls.
type stubScanner struct {
	calls atomic.Int64
	fn    func(n int64) (scan.Result, error)
}

func (s *stubScanner) Scan(context.Context, []byte) (scan.Result, error) {
	return s.fn(s.calls.Add(1))
}
func (s *stubScanner) Ping(context.Context) error { return nil }
func (s *stubScanner) Name() string               { return "stub" }

var cleanResult = scan.Result{Verdict: scan.Clean, Scanner: "stub"}

func stage(t *testing.T, e *env, name, ctype string, data []byte) (*store.StagedAttachment, error) {
	t.Helper()
	return e.svc.StageAttachment(context.Background(), e.org, e.user, "enterprise", e.acct.ID, name, ctype, data)
}

func TestUploadValidationPipelineRefusesAndRecordsButKeepsNothingSuspicious(t *testing.T) {
	needClam(t)
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	e.svc.Cfg.SendAttachmentsMax = 4096
	pe := append([]byte("MZ"), make([]byte, 300)...)
	cases := []struct {
		name, ctype string
		data        []byte
		verdict     string
	}{
		{"setup.exe", "application/octet-stream", pe, "blocked_type"},
		{"invoice.pdf.exe", "application/pdf", pdfBytes, "blocked_type"},
		{"report.pdf", "application/pdf", pe, "blocked_type"}, // a PE file renamed .pdf
		{"photo.png", "image/png", append([]byte("PK\x03\x04"), make([]byte, 50)...), "type_mismatch"},
		{"macro.docm", "application/vnd.ms-word.document.macroEnabled.12", pdfBytes, "blocked_type"},
		{"page.html", "text/html", []byte("<script>1</script>"), "blocked_type"},
		{"big.pdf", "application/pdf", append([]byte("%PDF-1.4\n"), make([]byte, 5000)...), "too_large"},
		{"eicar.txt", "text/plain", []byte(eicar), "infected"},
	}
	for _, c := range cases {
		st, err := stage(t, e, c.name, c.ctype, c.data)
		if st != nil || refusal(err) != c.verdict {
			t.Errorf("%s: got staged=%v err=%v, want refusal %q", c.name, st != nil, err, c.verdict)
		}
	}
	// Refused uploads are recorded (hash + verdict) but NO bytes were retained, and none are usable.
	var staged, rejected, withBytes int
	_ = e.st.ScanForTest(ctx, `SELECT count(*) FILTER (WHERE state='staged'), count(*) FILTER (WHERE state='rejected'),
		count(*) FILTER (WHERE bytes_enc IS NOT NULL) FROM ext_mail_staged_attachments WHERE org_id = $1`, []any{e.org}, &staged, &rejected, &withBytes)
	if staged != 0 || withBytes != 0 || rejected != len(cases) {
		t.Fatalf("staged=%d rejected=%d withBytes=%d (want 0 / %d / 0)", staged, rejected, withBytes, len(cases))
	}
	if u, _ := e.st.GetExtUsage(ctx, e.org); u.StagedBytes != 0 {
		t.Fatalf("staged-bytes counter %d for refused uploads", u.StagedBytes)
	}
	rows, _ := e.st.ListExtAudit(ctx, e.org, 100)
	n := 0
	for _, r := range rows {
		if r.Action == "attachment.upload_refused" {
			n++
		}
	}
	if n != len(cases) {
		t.Fatalf("%d refusals audited, want %d", n, len(cases))
	}
}

func TestUploadsFailClosedWhenTheScannerIsDown(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	for name, sc := range map[string]scan.Scanner{
		"none": scan.None{}, "nil": nil, "unreachable": &scan.ClamAV{Addr: "127.0.0.1:1", Timeout: 300 * time.Millisecond},
		"garbage verdict": &stubScanner{fn: func(int64) (scan.Result, error) { return scan.Result{Verdict: "maybe"}, nil }},
		"error":           &stubScanner{fn: func(int64) (scan.Result, error) { return scan.Result{}, errors.New("boom") }},
	} {
		e.svc.Scanner = sc
		st, err := stage(t, e, "ok.pdf", "application/pdf", pdfBytes)
		if st != nil || refusal(err) != "scan_unavailable" {
			t.Errorf("%s: staged=%v err=%v", name, st != nil, err)
		}
	}
	var n int
	_ = e.st.ScanForTest(ctx, `SELECT count(*) FROM ext_mail_staged_attachments WHERE org_id = $1 AND state = 'staged'`, []any{e.org}, &n)
	if n != 0 {
		t.Fatalf("%d files were staged without a scan", n)
	}
}

func TestStagedFilesAreOwnedEntitledAndEncrypted(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	e.svc.Scanner = &stubScanner{fn: func(int64) (scan.Result, error) { return cleanResult, nil }}
	st, err := stage(t, e, "ok.pdf", "application/pdf", pdfBytes)
	if err != nil {
		t.Fatal(err)
	}
	// Ciphertext at rest.
	var enc, name []byte
	_ = e.st.ScanForTest(ctx, `SELECT bytes_enc, filename_enc FROM ext_mail_staged_attachments WHERE id = $1`, []any{st.ID}, &enc, &name)
	if bytes.Contains(enc, []byte("%PDF")) || bytes.Contains(name, []byte("ok.pdf")) || len(enc) <= len(pdfBytes) {
		t.Fatal("staged bytes/filename are not ciphertext")
	}
	// Another member cannot stage to, use, or delete it.
	if _, err := e.svc.StageAttachment(ctx, e.org, newID(), "enterprise", e.acct.ID, "x.pdf", "application/pdf", pdfBytes); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("staged into someone else's mailbox: %v", err)
	}
	if err := e.svc.DeleteStaged(ctx, e.org, newID(), st.ID); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("a stranger deleted a staged file: %v", err)
	}
	r := e.sendReq()
	r.AttachmentIDs = []string{st.ID}
	if _, err := e.svc.QueueSend(ctx, e.org, newID(), "enterprise", r); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("a stranger sent from the mailbox: %v", err)
	}
	// Not entitled: no staging.
	if _, err := e.svc.StageAttachment(ctx, e.org, e.user, "free", e.acct.ID, "x.pdf", "application/pdf", pdfBytes); !errors.Is(err, ErrNotEntitled) {
		t.Fatalf("%v", err)
	}
	_ = e.st.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: e.org, Plan: "free", Source: "auth-svc"})
	if _, err := stage(t, e, "y.pdf", "application/pdf", pdfBytes); !errors.Is(err, ErrNotEntitled) {
		t.Fatalf("a downgraded org can still stage: %v", err)
	}
}

func TestOrgStagedQuotaCannotBeOvershotByConcurrentUploads(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	e.svc.Scanner = &stubScanner{fn: func(int64) (scan.Result, error) { return cleanResult, nil }}
	e.svc.Cfg.OrgStagedMax = int64(len(pdfBytes)) * 5
	var wg sync.WaitGroup
	var ok, quota atomic.Int64
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, err := stage(t, e, "f.pdf", "application/pdf", pdfBytes)
			switch {
			case err == nil:
				ok.Add(1)
			case errors.Is(err, store.ErrStagedQuota):
				quota.Add(1)
			default:
				t.Error(err)
			}
		}()
	}
	wg.Wait()
	u, _ := e.st.GetExtUsage(ctx, e.org)
	if ok.Load() != 5 || quota.Load() != 15 || u.StagedBytes != int64(len(pdfBytes))*5 {
		t.Fatalf("accepted=%d refused=%d stagedBytes=%d (want 5 / 15 / %d)", ok.Load(), quota.Load(), u.StagedBytes, len(pdfBytes)*5)
	}
}

func TestExpiredUploadsAreReapedAndStopCounting(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	e.svc.Scanner = &stubScanner{fn: func(int64) (scan.Result, error) { return cleanResult, nil }}
	st, _ := stage(t, e, "old.pdf", "application/pdf", pdfBytes)
	_, _ = stage(t, e, "new.pdf", "application/pdf", pdfBytes)
	_ = e.st.WithBypassForTest(ctx, func(exec func(string, ...any) error) error {
		return exec(`UPDATE ext_mail_staged_attachments SET expires_at = now() - interval '1 minute' WHERE id = $1`, st.ID)
	})
	// An expired file can no longer be attached…
	r := e.sendReq()
	r.AttachmentIDs = []string{st.ID}
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, store.ErrStagedGone) {
		t.Fatalf("%v", err)
	}
	// …and is reaped, freeing its quota.
	if n, err := e.st.ReapStagedExtAttachments(ctx); err != nil || n < 1 {
		t.Fatalf("reaped %d %v", n, err)
	}
	if u, _ := e.st.GetExtUsage(ctx, e.org); u.StagedBytes != int64(len(pdfBytes)) {
		t.Fatalf("staged bytes %d, want exactly the unexpired file", u.StagedBytes)
	}
}

func decodeAttachments(t *testing.T, raw string) (names []string, contents [][]byte) {
	t.Helper()
	msg, err := mail.ReadMessage(strings.NewReader(raw))
	if err != nil {
		t.Fatal(err)
	}
	mt, params, err := mime.ParseMediaType(msg.Header.Get("Content-Type"))
	if err != nil || !strings.HasPrefix(mt, "multipart/mixed") {
		t.Fatalf("not multipart/mixed: %q %v", mt, err)
	}
	mr := multipart.NewReader(msg.Body, params["boundary"])
	for {
		p, err := mr.NextPart()
		if err == io.EOF {
			return
		}
		if err != nil {
			t.Fatal(err)
		}
		if p.FileName() == "" {
			continue
		}
		body, _ := io.ReadAll(p)
		if p.Header.Get("Content-Transfer-Encoding") != "base64" {
			t.Fatalf("attachment not base64: %v", p.Header)
		}
		dec, err := base64.StdEncoding.DecodeString(strings.ReplaceAll(strings.ReplaceAll(string(body), "\r\n", ""), "\n", ""))
		if err != nil {
			t.Fatal(err)
		}
		names, contents = append(names, p.FileName()), append(contents, dec)
	}
}

func TestSendWithAttachmentsDeliversProviderCompatibleMIMEAndConsumesTheStagedFiles(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	e.svc.Scanner = &stubScanner{fn: func(int64) (scan.Result, error) { return cleanResult, nil }}
	png := append([]byte("\x89PNG\r\n\x1a\n"), []byte(strings.Repeat("p", 3000))...)
	a, err := stage(t, e, "Quarterly report.pdf", "application/pdf", pdfBytes)
	if err != nil {
		t.Fatal(err)
	}
	b, err := stage(t, e, "Übersicht – 2026.png", "image/png", png)
	if err != nil {
		t.Fatal(err)
	}
	r := e.sendReq()
	r.AttachmentIDs = []string{a.ID, b.ID}
	id, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r)
	if err != nil {
		t.Fatal(err)
	}
	// Idempotent resubmission returns the SAME send and does not need the (now consumed) files.
	if again, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); err != nil || again != id {
		t.Fatalf("resubmission: %s vs %s (%v)", again, id, err)
	}
	e.sender().RunOnce(ctx)
	if st := status(t, e, id); st.Status != "sent" {
		t.Fatalf("%+v", st)
	}
	got := e.smtp.Messages()
	if len(got) != 1 {
		t.Fatalf("%d messages", len(got))
	}
	// Provider-compatible: multipart/mixed, base64 parts, names (incl. non-ASCII) and bytes intact.
	names, contents := decodeAttachments(t, got[0].Data)
	if len(names) != 2 || names[0] != "Quarterly report.pdf" || names[1] != "Übersicht – 2026.png" {
		t.Fatalf("attachment names: %q", names)
	}
	if !bytes.Equal(contents[0], pdfBytes) || !bytes.Equal(contents[1], png) {
		t.Fatal("attachment bytes changed in transit")
	}
	for _, line := range strings.Split(got[0].Data, "\r\n") {
		if len(line) > 998 {
			t.Fatalf("a %d-byte line breaks RFC 5322", len(line))
		}
	}
	// The same message parses with our own hostile-input parser as having two attachments.
	if p, err := mimeparse.Parse([]byte(got[0].Data), mimeparse.Limits{}); err != nil || len(p.Attachments) != 2 || p.Attachments[1].Filename != "Übersicht – 2026.png" {
		t.Fatalf("%+v %v", p, err)
	}
	// Staged files are consumed: their bytes are erased and they cannot ride on a second send.
	var live int
	_ = e.st.ScanForTest(ctx, `SELECT count(*) FROM ext_mail_staged_attachments WHERE org_id = $1 AND bytes_enc IS NOT NULL`, []any{e.org}, &live)
	if live != 0 {
		t.Fatalf("%d staged files still hold bytes after the send was queued", live)
	}
	r2 := e.sendReq()
	r2.AttachmentIDs = []string{a.ID}
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r2); !errors.Is(err, store.ErrStagedGone) {
		t.Fatalf("a consumed attachment was attached to a second send: %v", err)
	}
	if u, _ := e.st.GetExtUsage(ctx, e.org); u.StagedBytes != 0 {
		t.Fatalf("staged bytes %d after use", u.StagedBytes)
	}
}

func TestQueueTimeRescanTamperCheckAndLimits(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	sc := &stubScanner{fn: func(int64) (scan.Result, error) { return cleanResult, nil }}
	e.svc.Scanner = sc
	f, _ := stage(t, e, "ok.pdf", "application/pdf", pdfBytes)
	send := func(ids ...string) (string, error) {
		r := e.sendReq()
		r.IdempotencyKey = newID()
		r.AttachmentIDs = ids
		return e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r)
	}

	// 1. Signatures changed since upload: the file is now detected ⇒ refused, and NOT consumed.
	sc.fn = func(int64) (scan.Result, error) {
		return scan.Result{Verdict: scan.Infected, Signature: "New.Sig"}, nil
	}
	if _, err := send(f.ID); refusal(err) != "infected" {
		t.Fatalf("a file that became detectable was sent: %v", err)
	}
	// 2. Scanner down at queue time ⇒ refused (fail closed), file still usable later.
	sc.fn = func(int64) (scan.Result, error) { return scan.Result{}, errors.New("down") }
	if _, err := send(f.ID); refusal(err) != "scan_unavailable" {
		t.Fatalf("%v", err)
	}
	sc.fn = func(int64) (scan.Result, error) { return cleanResult, nil }
	// 3. Tamper: the stored hash no longer matches the bytes.
	_ = e.st.WithBypassForTest(ctx, func(exec func(string, ...any) error) error {
		return exec(`UPDATE ext_mail_staged_attachments SET sha256 = '\x00' WHERE id = $1`, f.ID)
	})
	if _, err := send(f.ID); !errors.Is(err, store.ErrStagedGone) {
		t.Fatalf("a staged file that failed its integrity check was sent: %v", err)
	}
	if e.smtp.DataCalls() != 0 {
		t.Fatal("something was sent")
	}
	// 4. A failed queue leaves other staged files untouched and usable.
	g, _ := stage(t, e, "g.pdf", "application/pdf", pdfBytes)
	e.svc.Cfg.SendPending = 1
	r := e.sendReq()
	r.IdempotencyKey = newID()
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); err != nil { // fills the queue
		t.Fatal(err)
	}
	if _, err := send(g.ID); !errors.Is(err, ErrSendLimit) {
		t.Fatalf("%v", err)
	}
	e.svc.Cfg.SendPending = 50
	if _, err := send(g.ID); err != nil {
		t.Fatalf("the staged file was lost when an earlier queue attempt was refused: %v", err)
	}
	// 5. Limits: too many files; too many bytes.
	many := make([]string, store.MaxStagedPerMessage+1)
	for i := range many {
		many[i] = newID()
	}
	if _, err := send(many...); !errors.Is(err, store.ErrStagedTooMany) {
		t.Fatalf("%v", err)
	}
	e.svc.Cfg.SendAttachmentsMax = int64(len(pdfBytes))*2 - 1
	h1, _ := e.svc.StageAttachment(ctx, e.org, e.user, "enterprise", e.acct.ID, "h1.pdf", "application/pdf", pdfBytes)
	h2, _ := e.svc.StageAttachment(ctx, e.org, e.user, "enterprise", e.acct.ID, "h2.pdf", "application/pdf", pdfBytes)
	if _, err := send(h1.ID, h2.ID); refusal(err) != "too_large" {
		t.Fatalf("total attachment size not bounded: %v", err)
	}
}

func TestFailedSendsLeaveNoAttachmentBytesBehind(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	e.svc.Scanner = &stubScanner{fn: func(int64) (scan.Result, error) { return cleanResult, nil }}
	f, _ := stage(t, e, "ok.pdf", "application/pdf", pdfBytes)
	r := e.sendReq()
	r.AttachmentIDs = []string{f.ID}
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r)
	e.smtp.ReplyToData(554, "no")
	e.sender().RunOnce(ctx)
	if st := status(t, e, id); st.Status != "failed" {
		t.Fatalf("%+v", st)
	}
	var raw, staged int
	_ = e.st.ScanForTest(ctx, `SELECT octet_length(raw_enc) FROM ext_mail_outgoing WHERE id = $1`, []any{id}, &raw)
	_ = e.st.ScanForTest(ctx, `SELECT count(*) FROM ext_mail_staged_attachments WHERE org_id = $1 AND bytes_enc IS NOT NULL`, []any{e.org}, &staged)
	if raw != 0 || staged != 0 {
		t.Fatalf("after a failed send: queue body %d bytes, %d staged files with bytes", raw, staged)
	}
}

func TestOutgoingMediaTypesNeverClaimActiveContent(t *testing.T) {
	for in, want := range map[string]string{
		"application/pdf": "application/pdf", "IMAGE/PNG": "image/png", "": "application/octet-stream", "garbage": "application/octet-stream",
		"text/html": "application/octet-stream", "text/html; charset=utf-8": "application/octet-stream", "application/javascript": "application/octet-stream",
		"image/svg+xml": "application/octet-stream", "multipart/mixed; boundary=x": "application/octet-stream", "message/rfc822": "application/octet-stream",
		"application/vnd.openxmlformats-officedocument.wordprocessingml.document": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
	} {
		if got := safeType(in); got != want {
			t.Errorf("safeType(%q) = %q, want %q", in, got, want)
		}
	}
	_ = smtpc.SafeFilename
}
