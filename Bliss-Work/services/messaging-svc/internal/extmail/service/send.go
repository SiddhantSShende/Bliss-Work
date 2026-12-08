package service

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/emersion/go-imap/v2"

	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/smtpc"
	"github.com/task-board/messaging-svc/internal/store"
)

// SendRequest is a composed message to send from one of the caller's mailboxes.
type SendRequest struct {
	AccountID   string
	To, Cc, Bcc []smtpc.Address
	Subject     string
	TextBody    string
	// ReplyToMessageID (a BlissWork external message id) threads the message:
	// In-Reply-To / References are taken from the stored original, never from the client.
	ReplyToMessageID string
	IdempotencyKey   string
	// AttachmentIDs are files previously staged with StageAttachment (≤ 10, ≤ SendAttachmentsMax in total).
	AttachmentIDs []string
}

// QueueSend validates and queues a message. Delivery is asynchronous (Sender):
// the API answers as soon as the message is durably queued, so a slow or briefly
// failing provider never holds a request open and a transient failure retries on
// its own.
func (s *Service) QueueSend(ctx context.Context, orgID, userID, plan string, r SendRequest) (string, error) {
	w, err := s.Store.ExtAccountCreds(ctx, orgID, userID, r.AccountID)
	if err != nil {
		return "", err
	}
	if !s.Entitled(w.Provider, plan) {
		s.audit(ctx, orgID, userID, r.AccountID, "entitlement.denied", w.Provider)
		return "", ErrNotEntitled
	}
	if err := s.ensureEntitled(ctx, orgID, userID, w.Provider); err != nil {
		return "", err
	}
	if w.Status == "needs_reauth" {
		return "", ErrNeedsReauth
	}
	maxBody := s.Cfg.MaxBodyBytes
	if maxBody <= 0 {
		maxBody = 1 << 20
	}
	if len(r.TextBody) > maxBody || len(r.Subject) > 998 {
		return "", fmt.Errorf("%w: message too large", ErrBadRequest)
	}
	// The Message-ID is fixed HERE, once, and survives every retry: it is what lets an
	// ambiguous send be found in the provider's Sent folder, and what lets a receiving
	// server de-duplicate in the rare case a copy does get through twice.
	mid := smtpc.NewMessageID(w.Email)
	m := &smtpc.Message{
		MessageID: mid,
		From:      smtpc.Address{Name: w.DisplayName, Address: w.Email},
		To:        r.To, Cc: r.Cc, Bcc: r.Bcc, Subject: r.Subject, TextBody: r.TextBody,
	}
	if r.ReplyToMessageID != "" {
		orig, err := s.Store.GetExtMessage(ctx, orgID, userID, r.ReplyToMessageID)
		if err != nil {
			return "", err
		}
		if orig.RFCID != "" {
			m.InReplyTo = "<" + orig.RFCID + ">"
			if orig.InReplyTo != "" {
				m.References = []string{"<" + orig.InReplyTo + ">"}
			}
			m.References = append(m.References, m.InReplyTo)
		}
	}
	perDay, pending := s.Cfg.SendPerDay, s.Cfg.SendPending
	if perDay <= 0 {
		perDay = 500
	}
	if pending <= 0 {
		pending = 50
	}
	recent, queued, err := s.Store.ExtOutgoingLoad(ctx, orgID, userID, s.now().Add(-24*time.Hour))
	if err != nil {
		return "", err
	}
	if recent >= perDay || queued >= pending {
		s.audit(ctx, orgID, userID, r.AccountID, "send.limited", "")
		return "", ErrSendLimit
	}
	// A client retry of the same send must return the SAME queued message and must not
	// touch its attachments (the first request already consumed them).
	if r.IdempotencyKey != "" {
		if prior, ok, err := s.Store.FindExtOutgoingByKey(ctx, orgID, userID, r.AccountID, r.IdempotencyKey); err != nil {
			return "", err
		} else if ok {
			return prior, nil
		}
	}
	if len(r.AttachmentIDs) > 0 {
		att, err := s.attachStaged(ctx, orgID, userID, r.AccountID, r.AttachmentIDs)
		if err != nil {
			return "", err
		}
		m.Attachments = att
	}
	raw, err := m.RFC822()
	if err != nil {
		return "", fmt.Errorf("%w: %v", ErrBadRequest, publicErr(err))
	}
	if pend, err := s.Store.CountPendingExtOutgoingBytes(ctx, orgID, userID); err != nil {
		return "", err
	} else if pend+int64(len(raw)) > maxPendingQueueBytes {
		s.audit(ctx, orgID, userID, r.AccountID, "send.limited", "queue_bytes")
		return "", ErrSendLimit
	}
	from, rcpts, err := m.Envelope()
	if err != nil {
		return "", fmt.Errorf("%w: %v", ErrBadRequest, publicErr(err))
	}
	id, created, err := s.Store.EnqueueExtOutgoing(ctx, store.EnqueueExtOutgoingInput{
		OrgID: orgID, UserID: userID, AccountID: r.AccountID, MailFrom: from, Rcpts: rcpts, Raw: raw, IdempotencyKey: r.IdempotencyKey, MessageID: mid, StagedIDs: r.AttachmentIDs})
	if err == nil && created {
		s.audit(ctx, orgID, userID, r.AccountID, "send.queued", "")
	}
	return id, err
}

// publicErr returns only the part of a validation error that is about the
// caller's own input.
func publicErr(err error) string {
	switch {
	case errors.Is(err, smtpc.ErrHeaderInjection):
		return "a header or address contains a line break or control character"
	}
	return err.Error()
}

// ── the sender ───────────────────────────────────────────────────────────────
//
// What this does and does not guarantee (docs/external-mail/ARCHITECTURE.md):
//
//   - It does NOT claim exactly-once delivery. SMTP cannot give it: if the connection
//     dies after the message body was sent and before the server's final reply, the
//     sender cannot know whether the server accepted it.
//   - It DOES guarantee that it never retries in that situation by itself. The send
//     becomes 'ambiguous'. For providers that file a copy in Sent on acceptance
//     (Gmail, Outlook) the Message-ID is looked up there: found ⇒ sent; absent after a
//     grace period ⇒ safe to retry. For generic servers the member decides.
//   - A worker that crashes after the DATA phase began leaves the same 'ambiguous'
//     state (the DATA marker is written to the database before the command is sent).
//   - Everything before DATA (connection, TLS, auth, MAIL/RCPT) is retried freely: the
//     server never had the message.

// reconcileGrace is how long the provider is given to file an accepted message in
// Sent before its absence is read as "not accepted".
const reconcileGrace = 2 * time.Minute

// Sender delivers queued messages.
type Sender struct {
	*Service
	WorkerID    string
	PollEvery   time.Duration
	Concurrency int
	MaxAttempts int
	Lease       time.Duration
	Log         *slog.Logger
	// ReconcileGrace overrides reconcileGrace (tests).
	ReconcileGrace time.Duration
}

func (x *Sender) defaults() {
	if x.PollEvery <= 0 {
		x.PollEvery = 10 * time.Second
	}
	if x.Concurrency <= 0 {
		x.Concurrency = 4
	}
	if x.MaxAttempts <= 0 {
		x.MaxAttempts = 8
	}
	if x.Lease <= 0 {
		x.Lease = 5 * time.Minute
	}
	if x.Log == nil {
		x.Log = x.Service.Log
	}
	if x.ReconcileGrace <= 0 {
		x.ReconcileGrace = reconcileGrace
	}
}

// Run polls until ctx ends.
func (x *Sender) Run(ctx context.Context) {
	x.defaults()
	t := time.NewTicker(x.PollEvery)
	defer t.Stop()
	for {
		x.RunOnce(ctx)
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
	}
}

// RunOnce settles stale sends, reconciles ambiguous ones, and delivers whatever is
// due; returns how many deliveries it attempted.
func (x *Sender) RunOnce(ctx context.Context) int {
	x.defaults()
	if n, err := x.Store.SettleStaleExtSending(ctx); err != nil {
		if ctx.Err() == nil {
			x.Log.Error("settle stale sends failed", "err", err)
		}
	} else if n > 0 {
		x.Log.Warn("sends whose worker vanished after DATA were marked ambiguous", "count", n)
		metrics.SendResults.WithLabelValues("ambiguous").Add(float64(n))
	}
	x.reconcileAmbiguous(ctx)

	work, err := x.Store.ClaimExtOutgoing(ctx, x.Concurrency, x.Lease)
	if err != nil {
		if ctx.Err() == nil {
			x.Log.Error("claim outgoing failed", "err", err)
		}
		return 0
	}
	var wg sync.WaitGroup
	for _, w := range work {
		wg.Add(1)
		go func() {
			defer wg.Done()
			defer func() {
				if r := recover(); r != nil {
					x.Log.Error("send panicked", "outgoing", w.ID, "panic", fmt.Sprint(r))
					// A panic after DATA started is ambiguous (never retried by itself);
					// before it, the server never had the message and retrying is safe; and
					// a row that was already settled before the panic stays as it is.
					fin := context.WithoutCancel(ctx)
					st, err := x.Store.SettleExtSendPanic(fin, w.OrgID, w.ID, x.retryIn(w.Attempts))
					if err != nil {
						x.Log.Error("settle after panic failed", "outgoing", w.ID, "err", err)
						return
					}
					switch st {
					case "ambiguous":
						x.finishAttemptLogged(fin, w, "ambiguous", true)
						metrics.SendResults.WithLabelValues("ambiguous").Inc()
					case "queued":
						x.finishAttemptLogged(fin, w, "network", false)
						metrics.SendResults.WithLabelValues("retry").Inc()
					}
				}
			}()
			x.deliver(ctx, w)
		}()
	}
	wg.Wait()
	return len(work)
}

func (x *Sender) retryIn(attempts int) time.Duration {
	d := 30 * time.Second
	for i := 1; i < attempts && d < 2*time.Hour; i++ {
		d *= 3
	}
	return d
}

// settle records the outcome on both the attempt and the send.
func (x *Sender) settle(ctx context.Context, w store.ExtOutgoingWork, outcome string, r store.ExtOutgoingResult, dataSent bool, code int, reply string) {
	if err := x.Store.FinishExtSendAttempt(ctx, w.OrgID, w.AttemptID, outcome, code, reply, dataSent); err != nil {
		x.Log.Error("finish attempt failed", "outgoing", w.ID, "err", err)
	}
	r.ProviderCode, r.ProviderReply = code, reply
	if err := x.Store.FinishExtOutgoing(ctx, w.OrgID, w.ID, r); err != nil {
		x.Log.Error("finish outgoing failed", "outgoing", w.ID, "err", err)
	}
	label := r.Status
	if label == "queued" {
		label = "retry"
	}
	metrics.SendResults.WithLabelValues(label).Inc()
	x.Log.Info("send settled", "outgoing", w.ID, "org", w.OrgID, "status", r.Status, "outcome", outcome, "code", r.ErrCode, "attempt", w.Attempts)
}

// finishAttemptLogged records a send attempt's outcome on a path that has no
// further recovery step of its own. Its error used to be dropped; it is logged
// the way settle logs the same call.
func (x *Sender) finishAttemptLogged(ctx context.Context, w store.ExtOutgoingWork, outcome string, dataSent bool) {
	if err := x.Store.FinishExtSendAttempt(ctx, w.OrgID, w.AttemptID, outcome, 0, "", dataSent); err != nil {
		x.Log.Error("finish attempt failed", "outgoing", w.ID, "outcome", outcome, "err", err)
	}
}

// holdLogged parks a send for a later retry. Its error used to be dropped; it is
// now logged so a failed hold is visible instead of silent.
func (x *Sender) holdLogged(ctx context.Context, w store.ExtOutgoingWork, d time.Duration) {
	if err := x.Store.HoldExtOutgoing(ctx, w.OrgID, w.ID, d); err != nil {
		x.Log.Error("hold outgoing failed", "outgoing", w.ID, "hold", d.String(), "err", err)
	}
}

func (x *Sender) deliver(ctx context.Context, w store.ExtOutgoingWork) {
	fin := context.WithoutCancel(ctx)

	acct, err := x.Store.ExtAccountCreds(ctx, w.OrgID, w.OwnerUserID, w.AccountID)
	if err != nil {
		x.settle(fin, w, "rejected", store.ExtOutgoingResult{Status: "failed", ErrCode: "account_gone"}, false, 0, "")
		x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.failed", "account_gone")
		return
	}
	// Entitlement: not entitled right now ⇒ HOLD, not send, not fail. The message
	// resumes on reinstatement; one held longer than the limit is failed.
	d, derr := x.checker().Check(ctx, w.OrgID, w.OwnerUserID, acct.Provider)
	if derr != nil {
		x.finishAttemptLogged(fin, w, "held", false)
		x.holdLogged(fin, w, time.Minute)
		return
	}
	if !d.OK {
		metrics.EntitlementPauses.WithLabelValues(d.Reason).Inc()
		if time.Since(w.CreatedAt) > store.ExtOutgoingHoldLimit {
			x.settle(fin, w, "held", store.ExtOutgoingResult{Status: "failed", ErrCode: "not_entitled"}, false, 0, "")
			x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.failed", "not_entitled")
			return
		}
		x.finishAttemptLogged(fin, w, "held", false)
		x.holdLogged(fin, w, 10*time.Minute)
		x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.held", d.Reason)
		return
	}

	cfg, err := x.smtpConfig(ctx, acct)
	if err != nil {
		if errors.Is(err, oauth.ErrGrantRevoked) {
			x.settle(fin, w, "auth", store.ExtOutgoingResult{Status: "failed", ErrCode: "needs_reauth"}, false, 0, "")
			x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.failed", "needs_reauth")
			return
		}
		x.retryOrFail(fin, w, "network", "token_unavailable")
		return
	}

	rec, err := smtpc.SendWithReceipt(ctx, cfg, w.MailFrom, w.Rcpts, w.Raw, smtpc.Hooks{
		BeforeData: func() error { return x.Store.MarkExtDataStarted(fin, w.OrgID, w.ID, w.Attempts) },
	})
	dataSent := rec != nil && rec.DataStarted
	code, text := 0, ""
	if rec != nil {
		code, text = rec.Code, rec.Text
	}
	switch {
	case err == nil:
		x.settle(fin, w, "sent", store.ExtOutgoingResult{Status: "sent"}, dataSent, code, text)
		x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.sent", "")
		if !x.preset(acct.Provider).SentCopyAutomatic {
			x.fileSentCopy(ctx, acct, w.Raw)
		}
	case errors.Is(err, smtpc.ErrAmbiguous):
		// Never retried automatically. The raw message is KEPT so the member can resend.
		x.settle(fin, w, "ambiguous", store.ExtOutgoingResult{Status: "ambiguous", ErrCode: "outcome_unknown"}, true, 0, "")
		x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.ambiguous", "")
	case errors.Is(err, smtpc.ErrAuth):
		x.settle(fin, w, "auth", store.ExtOutgoingResult{Status: "failed", ErrCode: "auth_failed"}, dataSent, code, text)
		x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.failed", "auth_failed")
	case errors.Is(err, smtpc.ErrPermanent):
		x.settle(fin, w, "rejected", store.ExtOutgoingResult{Status: "failed", ErrCode: "rejected"}, dataSent, permanentCode(err), "")
		x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.failed", "rejected")
	case errors.Is(err, netguard.ErrBlocked):
		x.settle(fin, w, "rejected", store.ExtOutgoingResult{Status: "failed", ErrCode: "blocked_host"}, false, 0, "")
		x.audit(fin, w.OrgID, w.OwnerUserID, w.AccountID, "send.failed", "blocked_host")
	case errors.Is(err, smtpc.ErrInsecure):
		x.retryOrFail(fin, w, "tls", "tls_failed")
	case errors.Is(err, smtpc.ErrTemporary):
		x.retryOrFail(fin, w, "temporary", "temporary")
	default:
		x.retryOrFail(fin, w, "network", "unreachable")
	}
}

// permanentCode extracts the 5xx code from an ErrPermanent ("smtp: permanent failure: 554").
func permanentCode(err error) int {
	s := err.Error()
	if i := strings.LastIndex(s, ": "); i >= 0 {
		if n, e := strconv.Atoi(strings.TrimSpace(s[i+2:])); e == nil {
			return n
		}
	}
	return 0
}

// retryOrFail applies the retry policy to a failure after which the server DEFINITELY
// does not hold the message. Giving up is a failure, not an ambiguity.
func (x *Sender) retryOrFail(ctx context.Context, w store.ExtOutgoingWork, outcome, code string) {
	if w.Attempts >= x.MaxAttempts {
		x.settle(ctx, w, outcome, store.ExtOutgoingResult{Status: "failed", ErrCode: code}, false, 0, "")
		x.audit(ctx, w.OrgID, w.OwnerUserID, w.AccountID, "send.failed", code)
		return
	}
	x.settle(ctx, w, outcome, store.ExtOutgoingResult{Status: "queued", ErrCode: code, Retry: x.retryIn(w.Attempts)}, false, 0, "")
}

// reconcileAmbiguous tries to settle ambiguous sends without bothering the member,
// for providers where it is knowable.
func (x *Sender) reconcileAmbiguous(ctx context.Context) {
	amb, err := x.Store.ListExtAmbiguous(ctx, 20)
	if err != nil {
		if ctx.Err() == nil {
			x.Log.Error("list ambiguous failed", "err", err)
		}
		return
	}
	for _, a := range amb {
		if ctx.Err() != nil {
			return
		}
		x.reconcileOne(ctx, a)
	}
}

func (x *Sender) reconcileOne(ctx context.Context, a store.ExtAmbiguous) {
	if a.MessageID == "" || time.Since(a.DataStartedAt) < x.ReconcileGrace {
		return
	}
	acct, err := x.Store.ExtAccountCreds(ctx, a.OrgID, a.OwnerUserID, a.AccountID)
	if err != nil || !x.preset(acct.Provider).SentCopyAutomatic {
		return // generic servers do not file a copy on acceptance: only the member can decide
	}
	// Reconciliation reads the provider: it is only done for an entitled member.
	if d, err := x.checker().Check(ctx, a.OrgID, a.OwnerUserID, acct.Provider); err != nil || !d.OK {
		return
	}
	cfg, err := x.imapConfig(ctx, acct)
	if err != nil {
		return
	}
	c, err := imapc.Dial(ctx, cfg)
	if err != nil {
		return
	}
	defer func() { _ = c.Close() }()
	folders, err := c.ListFolders()
	if err != nil {
		return
	}
	var sentName string
	for _, f := range folders {
		if f.Role == imapc.RoleSent && f.Selectable {
			sentName = f.Name
			break
		}
	}
	if sentName == "" {
		return
	}
	if _, err := c.Select(sentName, false); err != nil {
		return
	}
	uids, err := c.SearchMessageID(a.MessageID)
	if err != nil {
		return
	}
	fin := context.WithoutCancel(ctx)
	if len(uids) > 0 {
		// The provider filed it: it was accepted.
		if err := x.Store.FinishExtOutgoing(fin, a.OrgID, a.ID, store.ExtOutgoingResult{Status: "sent", Resolution: "found_in_sent"}); err != nil {
			x.Log.Error("finish outgoing failed", "outgoing", a.ID, "err", err)
		}
		x.audit(fin, a.OrgID, a.OwnerUserID, a.AccountID, "send.resolved", "found_in_sent")
		metrics.SendResults.WithLabelValues("resolved_sent").Inc()
		return
	}
	// Past the grace period and absent from Sent: the provider did not accept it, so
	// sending it again cannot duplicate it.
	if ok, _ := x.Store.RequeueExtAmbiguous(fin, a.OrgID, a.ID, "not_found_in_sent_retry"); ok {
		x.audit(fin, a.OrgID, a.OwnerUserID, a.AccountID, "send.resolved", "not_found_in_sent_retry")
		metrics.SendResults.WithLabelValues("resolved_retry").Inc()
	}
}

// ResolveSend applies a member's decision on an ambiguous send: "resend" (accepting
// that a duplicate is possible) or "discard".
func (s *Service) ResolveSend(ctx context.Context, orgID, userID, id, action string) error {
	if action != "resend" && action != "discard" {
		return ErrBadRequest
	}
	if err := s.Store.ResolveExtOutgoing(ctx, orgID, userID, id, action); err != nil {
		return err
	}
	s.audit(ctx, orgID, userID, "", "send."+action, "")
	return nil
}

// fileSentCopy APPENDs the sent message to the Sent folder, for servers that do
// not do it themselves. Best effort: the message has already been delivered, so a
// failure here is logged, never retried (retrying could duplicate the copy).
func (x *Sender) fileSentCopy(ctx context.Context, acct *store.ExtAccountWork, raw []byte) {
	sent, err := x.Store.ExtFolderByRole(ctx, acct.OrgID, acct.ID, "sent")
	if err != nil {
		return
	}
	cfg, err := x.imapConfig(ctx, acct)
	if err != nil {
		return
	}
	c, err := imapc.Dial(ctx, cfg)
	if err != nil {
		x.Log.Warn("sent-copy: connect failed", "account", acct.ID)
		return
	}
	defer func() { _ = c.Close() }()
	if err := c.Append(sent, raw, []imap.Flag{imap.FlagSeen}, x.now()); err != nil {
		x.Log.Warn("sent-copy: append failed", "account", acct.ID)
	}
}

func (s *Service) now() time.Time {
	if s.Now != nil {
		return s.Now()
	}
	return time.Now()
}
