package service

import (
	"context"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/extmail/mimeparse"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
)

// ErrAttachmentRefused wraps why an attachment was not served. Verdict is one of
// the values in ext_mail_attachments.verdict.
type ErrAttachmentRefused struct{ Verdict string }

func (e *ErrAttachmentRefused) Error() string {
	switch e.Verdict {
	case "infected":
		return "this attachment was blocked because it contains malware"
	case "blocked_type":
		return "this attachment type is blocked for safety"
	case "type_mismatch":
		return "this attachment was blocked because its contents do not match its type"
	case "too_large":
		return "this attachment is too large to download here"
	case "scan_unavailable":
		return "attachments cannot be delivered right now because the malware scan is unavailable"
	}
	return "this attachment was blocked"
}

// Download is an attachment cleared for delivery.
type Download struct {
	Filename    string
	ContentType string // safe to send: application/octet-stream unless a known-safe inline image
	Inline      bool   // may be shown inline (sniffed raster image only)
	Data        []byte
}

var inlineSafe = map[string]string{"png": "image/png", "jpeg": "image/jpeg", "gif": "image/gif", "webp": "image/webp"}

// DownloadAttachment fetches ONE part from the provider, then — before a single
// byte reaches the caller — applies, in order:
//
//  1. size cap and extension / declared-type deny list (no bytes needed);
//  2. content signature check against the claimed type (executables are refused
//     whatever they are named);
//  3. the malware scanner. Not configured, unreachable, timed out, or an
//     unrecognised answer ⇒ the attachment is NOT served ("fail closed").
//
// The outcome is recorded on the attachment so the UI can say why. "clean" is only
// ever written after the scanner itself said so.
func (s *Service) DownloadAttachment(ctx context.Context, orgID, userID, messageID, attID string, wantInline bool) (*Download, error) {
	ref, err := s.Store.GetExtAttachmentRef(ctx, orgID, userID, messageID, attID)
	if err != nil {
		return nil, err
	}
	if !acquireUserDownload(userID) {
		return nil, ErrBusy
	}
	defer releaseUserDownload(userID)
	select {
	case downloadSlots <- struct{}{}:
		defer func() { <-downloadSlots }()
	case <-time.After(3 * time.Second):
		return nil, ErrBusy
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	pol := scan.Policy{MaxBytes: s.attMax()}
	refuse := func(v string) (*Download, error) {
		metrics.AttachmentVerdicts.WithLabelValues(v).Inc()
		s.audit(ctx, orgID, userID, ref.Message.AccountID, "attachment.refused", v)
		s.recordVerdict(ctx, orgID, attID, v, "")
		return nil, &ErrAttachmentRefused{Verdict: v}
	}
	switch pol.CheckMetadata(ref.Filename, ref.ContentType, ref.Size) {
	case scan.BlockedType:
		return refuse("blocked_type")
	case scan.TooLarge:
		return refuse("too_large")
	}

	path, err := parsePath(ref.PartPath)
	if err != nil {
		return nil, ErrBadRequest
	}
	c, _, err := s.connect(ctx, orgID, userID, ref.Message.AccountID)
	if err != nil {
		return nil, err
	}
	defer func() { _ = c.Close() }()
	st, err := c.Select(ref.Message.FolderName, false)
	if err != nil {
		return nil, ErrUnreachable
	}
	if int64(st.UIDValidity) != ref.Message.UIDValidity {
		return nil, ErrStale
	}
	// The wire size of a base64 part is ~4/3 of its decoded size; allow for that
	// plus MIME framing so a legitimate max-size attachment is not rejected.
	enc, err := c.FetchPart(ref.Message.UID, path, s.attMax()*4/3+4096)
	if err != nil {
		if errors.Is(err, imapc.ErrTooLarge) {
			return refuse("too_large")
		}
		return nil, ErrUnreachable
	}
	data, err := mimeparse.DecodeTransfer(ref.Encoding, enc, s.attMax())
	if err != nil {
		if errors.Is(err, mimeparse.ErrTooLarge) {
			return refuse("too_large")
		}
		return nil, ErrUnreachable
	}

	switch pol.CheckContent(ref.Filename, ref.ContentType, data) {
	case scan.BlockedType:
		return refuse("blocked_type")
	case scan.TypeMismatch:
		return refuse("type_mismatch")
	}

	scanner := s.Scanner
	if scanner == nil {
		scanner = scan.None{}
	}
	res, err := scanner.Scan(ctx, data)
	if err != nil || res.Verdict != scan.Clean {
		if res.Verdict == scan.Infected {
			s.Log.Warn("attachment quarantined", "attachment", attID, "signature", res.Signature)
			metrics.AttachmentVerdicts.WithLabelValues("infected").Inc()
			s.audit(ctx, orgID, userID, ref.Message.AccountID, "attachment.refused", "infected")
			s.recordVerdict(ctx, orgID, attID, "infected", res.Scanner)
			return nil, &ErrAttachmentRefused{Verdict: "infected"}
		}
		if err != nil {
			s.Log.Warn("malware scan unavailable", "scanner", scanner.Name(), "err", err)
		}
		return refuse("scan_unavailable")
	}
	metrics.AttachmentVerdicts.WithLabelValues("clean").Inc()
	s.audit(ctx, orgID, userID, ref.Message.AccountID, "attachment.served", "")
	s.recordVerdict(ctx, orgID, attID, "clean", res.Scanner)

	d := &Download{Filename: ref.Filename, ContentType: "application/octet-stream", Data: data}
	if wantInline {
		head := data
		if len(head) > 512 {
			head = head[:512]
		}
		if k := sniffRaster(head); k != "" {
			d.ContentType, d.Inline = inlineSafe[k], true
		}
	}
	return d, nil
}

func parsePath(p string) ([]int, error) {
	var out []int
	for _, seg := range strings.Split(p, ".") {
		n, err := strconv.Atoi(seg)
		if err != nil || n < 1 {
			return nil, fmt.Errorf("bad part path")
		}
		out = append(out, n)
	}
	return out, nil
}

func sniffRaster(b []byte) string {
	switch {
	case len(b) > 8 && string(b[:8]) == "\x89PNG\r\n\x1a\n":
		return "png"
	case len(b) > 3 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF:
		return "jpeg"
	case len(b) > 6 && (string(b[:6]) == "GIF87a" || string(b[:6]) == "GIF89a"):
		return "gif"
	case len(b) > 12 && string(b[:4]) == "RIFF" && string(b[8:12]) == "WEBP":
		return "webp"
	}
	return ""
}

// recordVerdict stores an attachment's scan verdict. The verdict that was just
// reached has already been acted on (the download was refused or served), so a
// failed write does not change the answer; it used to vanish silently and is
// now logged, like the audit write beside it (see audit()).
func (s *Service) recordVerdict(ctx context.Context, orgID, attID, verdict, scanner string) {
	if err := s.Store.RecordExtAttachmentVerdict(ctx, orgID, attID, verdict, scanner); err != nil {
		s.Log.Error("attachment verdict write failed", "attachment", attID, "verdict", verdict, "err", err)
	}
}
