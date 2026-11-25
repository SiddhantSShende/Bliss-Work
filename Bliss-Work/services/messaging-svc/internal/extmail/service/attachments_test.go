package service

import (
	"archive/zip"
	"bytes"
	"context"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

const eicar = `X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*`

func (e *env) attachmentOf(t *testing.T, subject string) (store.ExtMessageSummary, store.ExtAttachmentDTO) {
	t.Helper()
	m := e.only(t, subject)
	d, err := e.st.GetExtMessage(context.Background(), e.org, e.user, m.ID)
	if err != nil || len(d.Attachments) != 1 {
		t.Fatalf("attachments of %q: %+v %v", subject, d, err)
	}
	return m, d.Attachments[0]
}

func needClam(t *testing.T) {
	if os.Getenv("CLAMAV_TEST_ADDR") == "" {
		t.Skip("CLAMAV_TEST_ADDR not set (real clamd required)")
	}
}

func TestAttachmentDeliveryPipeline(t *testing.T) {
	needClam(t)
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	pdf := []byte("%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n")
	var zbuf bytes.Buffer
	zw := zip.NewWriter(&zbuf)
	f, _ := zw.Create("evil.txt")
	_, _ = f.Write([]byte(eicar))
	_ = zw.Close()
	pe := append([]byte("MZ"), make([]byte, 200)...)
	png := append([]byte("\x89PNG\r\n\x1a\n"), make([]byte, 64)...)

	e.imap.Deliver(t, "INBOX", withPart("clean pdf", "B1", "application/pdf", "report.pdf", b64(pdf)))
	e.imap.Deliver(t, "INBOX", withPart("eicar plain", "B2", "text/plain", "note.txt", b64([]byte(eicar))))
	e.imap.Deliver(t, "INBOX", withPart("eicar zip", "B3", "application/zip", "bundle.zip", b64(zbuf.Bytes())))
	e.imap.Deliver(t, "INBOX", withPart("exe by name", "B4", "application/octet-stream", "setup.exe", b64(pe)))
	e.imap.Deliver(t, "INBOX", withPart("pe as pdf", "B5", "application/pdf", "invoice.pdf", b64(pe)))
	e.imap.Deliver(t, "INBOX", withPart("png", "B6", "image/png", "pic.png", b64(png)))
	e.imap.Deliver(t, "INBOX", withPart("double ext", "B7", "application/pdf", "invoice.pdf.exe", b64(pdf)))
	e.syncNow(t)
	ctx := context.Background()

	dl := func(subject string, inline bool) (*Download, error, store.ExtAttachmentDTO, store.ExtMessageSummary) {
		m, a := e.attachmentOf(t, subject)
		d, err := e.svc.DownloadAttachment(ctx, e.org, e.user, m.ID, a.ID, inline)
		return d, err, a, m
	}
	verdict := func(m store.ExtMessageSummary) string {
		d, _ := e.st.GetExtMessage(ctx, e.org, e.user, m.ID)
		return d.Attachments[0].Verdict
	}

	// Clean file: scanned by the real clamd, served as an opaque download.
	d, err, _, m := dl("clean pdf", false)
	if err != nil || !bytes.Equal(d.Data, pdf) || d.ContentType != "application/octet-stream" || d.Inline || d.Filename != "report.pdf" {
		t.Fatalf("clean pdf: %+v %v", d, err)
	}
	if v := verdict(m); v != "clean" {
		t.Fatalf("verdict %q", v)
	}
	// Malware (plain and inside an archive): quarantined, never served.
	for _, subj := range []string{"eicar plain", "eicar zip"} {
		d, err, _, m := dl(subj, false)
		var ref *ErrAttachmentRefused
		if d != nil || !errors.As(err, &ref) || ref.Verdict != "infected" {
			t.Fatalf("%s: %+v %v", subj, d, err)
		}
		if v := verdict(m); v != "infected" {
			t.Fatalf("%s verdict %q", subj, v)
		}
	}
	// Type policy.
	for subj, want := range map[string]string{"exe by name": "blocked_type", "pe as pdf": "blocked_type", "double ext": "blocked_type"} {
		d, err, _, m := dl(subj, false)
		var ref *ErrAttachmentRefused
		if d != nil || !errors.As(err, &ref) || ref.Verdict != want {
			t.Fatalf("%s: %+v %v", subj, d, err)
		}
		if v := verdict(m); v != want {
			t.Fatalf("%s verdict %q want %q", subj, v, want)
		}
	}
	// Inline is allowed for a sniffed raster image only.
	d, err, _, _ = dl("png", true)
	if err != nil || !d.Inline || d.ContentType != "image/png" {
		t.Fatalf("inline png: %+v %v", d, err)
	}
	d, err, _, _ = dl("png", false)
	if err != nil || d.Inline || d.ContentType != "application/octet-stream" {
		t.Fatalf("non-inline png: %+v %v", d, err)
	}
	d, err, _, _ = dl("clean pdf", true) // pdf can never be inline
	if err != nil || d.Inline || d.ContentType != "application/octet-stream" {
		t.Fatalf("pdf inline request: %+v %v", d, err)
	}
}

// The central fail-closed property: with no working scanner, nothing is served —
// not "unscanned but probably fine", nothing — and nothing is ever recorded clean.
func TestAttachmentsAreNeverServedWithoutAScanner(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	pdf := []byte("%PDF-1.4\nhello\n")
	e.imap.Deliver(t, "INBOX", withPart("a pdf", "B1", "application/pdf", "a.pdf", b64(pdf)))
	e.syncNow(t)
	m, a := e.attachmentOf(t, "a pdf")
	ctx := context.Background()

	scanners := map[string]scan.Scanner{
		"none":        scan.None{},
		"nil":         nil,
		"unreachable": &scan.ClamAV{Addr: "127.0.0.1:1", Timeout: 500e6},
	}
	for name, sc := range scanners {
		e.svc.Scanner = sc
		d, err := e.svc.DownloadAttachment(ctx, e.org, e.user, m.ID, a.ID, false)
		var ref *ErrAttachmentRefused
		if d != nil || !errors.As(err, &ref) || ref.Verdict != "scan_unavailable" {
			t.Fatalf("%s scanner: served=%v err=%v", name, d != nil, err)
		}
		got, _ := e.st.GetExtMessage(ctx, e.org, e.user, m.ID)
		if v := got.Attachments[0].Verdict; v != "scan_unavailable" {
			t.Fatalf("%s: verdict %q (must never be 'clean' without a scanner)", name, v)
		}
	}
}

func TestOversizeAttachmentIsRefused(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.svc.Cfg.AttachmentMax = 1000
	e.imap.Deliver(t, "INBOX", withPart("big", "B1", "application/pdf", "big.pdf", b64(append([]byte("%PDF-1.4\n"), make([]byte, 5000)...))))
	e.syncNow(t)
	m, a := e.attachmentOf(t, "big")
	_, err := e.svc.DownloadAttachment(context.Background(), e.org, e.user, m.ID, a.ID, false)
	var ref *ErrAttachmentRefused
	if !errors.As(err, &ref) || ref.Verdict != "too_large" {
		t.Fatalf("%v", err)
	}
}

func TestConcurrentDownloadsAreBounded(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.imap.Deliver(t, "INBOX", withPart("a pdf", "B1", "application/pdf", "a.pdf", b64([]byte("%PDF-1.4\nx\n"))))
	e.syncNow(t)
	m, a := e.attachmentOf(t, "a pdf")
	// Occupy every slot, as a flood of in-flight downloads would.
	for i := 0; i < maxConcurrentDownloads; i++ {
		downloadSlots <- struct{}{}
	}
	defer func() {
		for i := 0; i < maxConcurrentDownloads; i++ {
			<-downloadSlots
		}
	}()
	start := time.Now()
	_, err := e.svc.DownloadAttachment(context.Background(), e.org, e.user, m.ID, a.ID, false)
	if !errors.Is(err, ErrBusy) || time.Since(start) > 6*time.Second {
		t.Fatalf("want ErrBusy promptly, got %v after %v", err, time.Since(start))
	}
}

func TestOneMemberCannotOccupyAllDownloadSlots(t *testing.T) {
	for i := 0; i < maxDownloadsPerUser; i++ {
		if !acquireUserDownload("u1") {
			t.Fatalf("slot %d refused", i)
		}
	}
	if acquireUserDownload("u1") {
		t.Fatal("a fourth concurrent download was allowed for one member")
	}
	if !acquireUserDownload("u2") {
		t.Fatal("another member was starved")
	}
	releaseUserDownload("u2")
	for i := 0; i < maxDownloadsPerUser; i++ {
		releaseUserDownload("u1")
	}
	if !acquireUserDownload("u1") {
		t.Fatal("slots not released")
	}
	releaseUserDownload("u1")
}
