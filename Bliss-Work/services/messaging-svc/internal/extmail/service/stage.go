package service

import (
	"bytes"
	"context"
	"crypto/sha256"
	"errors"
	"mime"
	"strings"

	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/smtpc"
	"github.com/task-board/messaging-svc/internal/store"
)

// Outgoing attachments. The rule is the same as for incoming ones and the same
// code enforces it: nothing is accepted, stored or sent that has not passed the type
// policy AND received a clean verdict from the malware scanner; a scanner that is
// down means the upload is REFUSED (never "stored unscanned, scan later").

// maxPendingQueueBytes bounds the message bytes one member may have waiting to send.
const maxPendingQueueBytes = 100 << 20

// StageAttachment validates, scans and stages one file for a later send from `accountID`.
//
// Order, cheapest first: ownership/entitlement → size → extension & declared-type deny
// list → content signature vs the claim → ClamAV. A refused file is recorded (hash +
// verdict, for the audit trail) and its bytes are discarded: nothing suspicious is
// kept anywhere, so "quarantine" here means refused-and-recorded, not retained.
func (s *Service) StageAttachment(ctx context.Context, orgID, userID, plan, accountID, filename, declaredType string, data []byte) (*store.StagedAttachment, error) {
	acct, err := s.Store.ExtAccountCreds(ctx, orgID, userID, accountID)
	if err != nil {
		return nil, err
	}
	if !s.Entitled(acct.Provider, plan) {
		return nil, ErrNotEntitled
	}
	if err := s.ensureEntitled(ctx, orgID, userID, acct.Provider); err != nil {
		return nil, err
	}
	max := s.Cfg.SendAttachmentsMax
	if max <= 0 {
		max = 18 << 20
	}
	if len(data) == 0 {
		return nil, ErrBadRequest
	}
	name := smtpc.SafeFilename(filename)
	sum := sha256.Sum256(data)
	reject := func(verdict, scanner string) (*store.StagedAttachment, error) {
		metrics.AttachmentVerdicts.WithLabelValues("outgoing_" + verdict).Inc()
		s.audit(ctx, orgID, userID, accountID, "attachment.upload_refused", verdict)
		_ = s.Store.RecordRejectedExtAttachment(ctx, orgID, userID, accountID, name, safeType(declaredType), int64(len(data)), sum[:], verdict, scanner)
		return nil, &ErrAttachmentRefused{Verdict: verdict}
	}

	pol := scan.Policy{MaxBytes: max}
	switch pol.CheckMetadata(name, declaredType, int64(len(data))) {
	case scan.TooLarge:
		return reject("too_large", "")
	case scan.BlockedType:
		return reject("blocked_type", "")
	}
	switch pol.CheckContent(name, declaredType, data) {
	case scan.BlockedType:
		return reject("blocked_type", "")
	case scan.TypeMismatch:
		return reject("type_mismatch", "")
	}
	if err := s.scanClean(ctx, data); err != nil {
		var ref *ErrAttachmentRefused
		if errors.As(err, &ref) && ref.Verdict == "infected" {
			return reject("infected", "clamav")
		}
		// Scanner unavailable: refuse, and do NOT record a verdict about the file —
		// nothing is known about it.
		metrics.AttachmentVerdicts.WithLabelValues("outgoing_scan_unavailable").Inc()
		return nil, &ErrAttachmentRefused{Verdict: "scan_unavailable"}
	}
	st, err := s.Store.StageExtAttachment(ctx, store.StageInput{
		OrgID: orgID, UserID: userID, AccountID: accountID, Filename: name, ContentType: safeType(declaredType), Data: data,
		MaxOrgStaged: s.Cfg.OrgStagedMax,
	})
	if err != nil {
		return nil, err
	}
	metrics.AttachmentVerdicts.WithLabelValues("outgoing_clean").Inc()
	s.audit(ctx, orgID, userID, accountID, "attachment.staged", "")
	return st, nil
}

// safeType returns a well-formed, non-active media type to put on an outgoing part;
// anything unparsable or markup-ish becomes application/octet-stream. The recipient's
// client decides what to do with a file; we never label one as something executable
// or renderable on the strength of the uploader's claim.
func safeType(declared string) string {
	mt, _, err := mime.ParseMediaType(declared)
	if err != nil || len(mt) > 100 {
		return "application/octet-stream"
	}
	mt = strings.ToLower(mt)
	// Must be a real type/subtype: ParseMediaType accepts a bare token like "garbage".
	if i := strings.IndexByte(mt, '/'); i <= 0 || i == len(mt)-1 || strings.Count(mt, "/") != 1 {
		return "application/octet-stream"
	}
	switch {
	case strings.HasPrefix(mt, "text/html"), strings.Contains(mt, "javascript"), strings.Contains(mt, "xml") && !strings.HasPrefix(mt, "application/vnd."),
		strings.HasPrefix(mt, "multipart/"), strings.HasPrefix(mt, "message/"):
		return "application/octet-stream"
	}
	return mt
}

// scanClean returns nil only for a clean verdict from the scanner. Anything else —
// infected, unreachable, timed out, unconfigured, unrecognised — is an error.
func (s *Service) scanClean(ctx context.Context, data []byte) error {
	sc := s.Scanner
	if sc == nil {
		sc = scan.None{}
	}
	res, err := sc.Scan(ctx, data)
	if err == nil && res.Verdict == scan.Clean {
		return nil
	}
	if res.Verdict == scan.Infected {
		s.Log.Warn("outgoing attachment quarantined", "signature", res.Signature)
		return &ErrAttachmentRefused{Verdict: "infected"}
	}
	if err != nil {
		s.Log.Warn("malware scan unavailable", "scanner", sc.Name())
	}
	return &ErrAttachmentRefused{Verdict: "scan_unavailable"}
}

// DeleteStaged removes one of the caller's staged files.
func (s *Service) DeleteStaged(ctx context.Context, orgID, userID, id string) error {
	return s.Store.DeleteStagedExtAttachment(ctx, orgID, userID, id)
}

// attachStaged loads the staged files for a send and RE-VERIFIES them: the bytes must
// still hash to what was scanned at upload (tamper / corruption check on the temporary
// store), must still pass the type policy, and are scanned AGAIN — signatures move,
// and a file can sit staged for up to a day.
func (s *Service) attachStaged(ctx context.Context, orgID, userID, accountID string, ids []string) ([]smtpc.Attachment, error) {
	files, err := s.Store.LoadStagedForSend(ctx, orgID, userID, accountID, ids)
	if err != nil {
		return nil, err
	}
	seen := map[string]bool{}
	max := s.Cfg.SendAttachmentsMax
	if max <= 0 {
		max = 18 << 20
	}
	var total int64
	out := make([]smtpc.Attachment, 0, len(files))
	pol := scan.Policy{MaxBytes: max}
	for _, f := range files {
		if seen[f.ID] {
			return nil, store.ErrStagedGone
		}
		seen[f.ID] = true
		if sum := sha256.Sum256(f.Data); !bytes.Equal(sum[:], f.SHA256) {
			s.Log.Error("staged attachment failed its integrity check", "attachment", f.ID)
			return nil, store.ErrStagedGone
		}
		total += int64(len(f.Data))
		if total > max {
			return nil, &ErrAttachmentRefused{Verdict: "too_large"}
		}
		if pol.CheckMetadata(f.Filename, f.ContentType, int64(len(f.Data))) != scan.PolicyOK ||
			pol.CheckContent(f.Filename, f.ContentType, f.Data) != scan.PolicyOK {
			return nil, &ErrAttachmentRefused{Verdict: "blocked_type"}
		}
		if err := s.scanClean(ctx, f.Data); err != nil {
			return nil, err
		}
		out = append(out, smtpc.Attachment{Filename: f.Filename, ContentType: f.ContentType, Content: f.Data})
	}
	return out, nil
}
