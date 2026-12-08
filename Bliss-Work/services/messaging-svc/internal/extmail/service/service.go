// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package service is the business logic of external mail: connecting mailboxes,
// the OAuth flows, provider-side message actions, attachment delivery and sending.
// The HTTP layer (internal/api) is a thin translation of these methods.
package service

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"strings"
	"sync"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/entitle"
	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/smtpc"
	"github.com/task-board/messaging-svc/internal/store"
)

// Errors the HTTP layer maps to status codes. Messages are written for the end
// user: they never contain server-controlled text.
var (
	ErrNotEntitled   = errors.New("your plan does not include this mailbox type")
	ErrNotConfigured = errors.New("this mailbox type is not available on this deployment")
	ErrBadRequest    = errors.New("invalid request")
	ErrAuthFailed    = errors.New("the mail server rejected the credentials")
	ErrInsecure      = errors.New("the mail server could not provide a secure (TLS) connection")
	ErrBlockedHost   = errors.New("that mail server address is not allowed")
	ErrUnreachable   = errors.New("could not reach the mail server")
	ErrNeedsReauth   = errors.New("this mailbox needs to be reconnected")
	ErrStale         = errors.New("the mailbox changed on the server; refresh and try again")
	ErrUnsupported   = errors.New("this provider does not support that action")
	ErrBusy          = errors.New("too many attachment downloads are in progress; try again in a moment")
	ErrSendLimit     = errors.New("sending limit reached; try again later")
)

// maxConcurrentDownloads bounds how many attachments this process holds in memory
// at once. A download buffers up to the attachment cap (25 MiB by default) plus the
// transfer-encoded copy, and the per-user request limit alone would still let a few
// members' parallel requests exhaust the heap.
const maxConcurrentDownloads = 8

var downloadSlots = make(chan struct{}, maxConcurrentDownloads)

// Config is the service's static configuration.
type Config struct {
	// FreeProviders may be connected on every plan. Everything else needs
	// "enterprise". Default: microsoft (Outlook) only.
	FreeProviders []string
	// RedirectBase is the public URL prefix of the OAuth callback, with no
	// trailing slash; the provider name is appended.
	RedirectBase string
	// WebBase is where the user is sent back to after an OAuth round trip.
	WebBase string
	// AttachmentMax bounds a downloaded attachment (and must not exceed clamd's
	// StreamMaxLength). Default 25 MiB.
	AttachmentMax int64
	// MaxBodyBytes bounds an outgoing message body. Default 1 MiB.
	MaxBodyBytes int
	// SendPerDay bounds messages a member may queue per rolling 24h (default 500);
	// SendPending bounds how many may wait in the queue at once (default 50).
	// Gmail/Outlook sends go out under BlissWork's single OAuth app, so one member's
	// bulk mailing is a risk to everyone's access.
	SendPerDay, SendPending int
	// MaxRetentionDays is the org-level retention policy: no mailbox may mirror longer.
	MaxRetentionDays int
	// SendAttachmentsMax bounds the total attachment bytes of one outgoing message;
	// OrgStagedMax bounds the bytes an org may have staged (uploaded, not yet queued).
	SendAttachmentsMax, OrgStagedMax int64
}

// Service holds the dependencies.
type Service struct {
	Store   *store.Store
	OAuth   *oauth.Client
	Tokens  *oauth.Source
	Scanner scan.Scanner
	Policy  netguard.Policy
	Cfg     Config
	Log     *slog.Logger
	// TLSRoots trusts a test server's certificate. Production leaves it nil.
	TLSRoots *tls.Config
	Now      func() time.Time
	// PresetOverride replaces provider presets (tests point Gmail/Outlook at local servers).
	PresetOverride map[string]Preset
	// Checker answers "may this mailbox be served right now?" (plan, suspension,
	// member state). Shared with the workers; nil builds a default from Store/Cfg.
	Checker *entitle.Checker
	// Auth is auth-svc's internal entitlement endpoint. When configured, request-time
	// plan decisions come from it (see EffectivePlan), not from the JWT's plan claim.
	Auth *entitle.AuthClient
}

func (s *Service) checker() *entitle.Checker {
	if s.Checker != nil {
		return s.Checker
	}
	return &entitle.Checker{Store: s.Store, FreeProviders: s.Cfg.FreeProviders}
}

// ensureEntitled gates anything that TOUCHES the provider on behalf of a member:
// provider-side actions, attachment downloads, queueing a send. Reading mail that
// is already mirrored locally is deliberately not gated — a downgrade must never
// make a member's own stored mail vanish — but nothing reaches out to the provider
// for an org or member that is not entitled.
func (s *Service) ensureEntitled(ctx context.Context, orgID, ownerID, provider string) error {
	d, err := s.checker().Check(ctx, orgID, ownerID, provider)
	if err != nil {
		return ErrUnreachable
	}
	if !d.OK {
		s.audit(ctx, orgID, ownerID, "", "entitlement.denied", d.Reason)
		return ErrNotEntitled
	}
	return nil
}

func (s *Service) free() map[string]bool {
	m := map[string]bool{}
	fp := s.Cfg.FreeProviders
	if fp == nil {
		fp = []string{oauth.Microsoft}
	}
	for _, p := range fp {
		m[p] = true
	}
	return m
}

// Entitled reports whether an org on `plan` may connect `provider`.
func (s *Service) Entitled(provider, plan string) bool {
	return s.free()[provider] || strings.EqualFold(plan, "enterprise")
}

func (s *Service) attMax() int64 {
	if s.Cfg.AttachmentMax > 0 {
		return s.Cfg.AttachmentMax
	}
	return 25 << 20
}

// Preset is what is known about a provider, not asked of the user.
type Preset struct {
	IMAPHost, SMTPHost         string
	IMAPPort, SMTPPort         int
	IMAPSecurity, SMTPSecurity string
	// ArchiveRole is the folder role "archive" moves a message to ("" → no archive).
	ArchiveRole string
	// SentCopyAutomatic: the provider files a copy in Sent when mail is submitted
	// over SMTP. Where it does not (generic IMAP), we APPEND one ourselves.
	SentCopyAutomatic bool
}

// PresetFor returns the provider's built-in preset.
func PresetFor(provider string) Preset {
	switch provider {
	case oauth.Gmail:
		// Gmail has no "Archive" folder: archiving is removing the Inbox label,
		// which over IMAP is moving the message to All Mail.
		return Preset{"imap.gmail.com", "smtp.gmail.com", 993, 465, "tls", "tls", "all", true}
	case oauth.Microsoft:
		return Preset{"outlook.office365.com", "smtp.office365.com", 993, 587, "tls", "starttls", "archive", true}
	}
	return Preset{ArchiveRole: "archive"}
}

// Capabilities tells the UI which actions are real for an account, so it never
// shows a control that cannot work.
type Capabilities struct {
	Archive bool `json:"archive"`
	Trash   bool `json:"trash"`
	Send    bool `json:"send"`
	Reauth  bool `json:"reauth"` // OAuth accounts re-authorise through the provider; password accounts re-enter a password
}

// AccountView is an account plus its capabilities.
type AccountView struct {
	store.ExtAccount
	Capabilities Capabilities `json:"capabilities"`
}

// ListAccounts returns the caller's mailboxes with capabilities.
func (s *Service) ListAccounts(ctx context.Context, orgID, userID string) ([]AccountView, error) {
	accts, err := s.Store.ListExtAccounts(ctx, orgID, userID)
	if err != nil {
		return nil, err
	}
	out := make([]AccountView, 0, len(accts))
	for _, a := range accts {
		v := AccountView{ExtAccount: a}
		v.Capabilities = Capabilities{Send: a.Status == "active", Reauth: true, Trash: true}
		if role := PresetFor(a.Provider).ArchiveRole; role != "" {
			if _, err := s.Store.ExtFolderByRole(ctx, orgID, a.ID, role); err == nil {
				v.Capabilities.Archive = true
			}
		}
		if _, err := s.Store.ExtFolderByRole(ctx, orgID, a.ID, "trash"); err != nil {
			v.Capabilities.Trash = false
		}
		out = append(out, v)
	}
	return out, nil
}

// ── connecting a generic IMAP/SMTP mailbox ───────────────────────────────────

// ConnectIMAPRequest is what the user types.
type ConnectIMAPRequest struct {
	Email, DisplayName, Username, Password string
	IMAPHost                               string
	IMAPPort                               int
	IMAPSecurity                           string
	SMTPHost                               string
	SMTPPort                               int
	SMTPSecurity                           string
}

func validSecurity(s string) bool { return s == "tls" || s == "starttls" }

// ConnectIMAP validates the settings, PROVES them against the real servers
// (IMAP login and SMTP authentication), and only then stores the account.
func (s *Service) ConnectIMAP(ctx context.Context, orgID, userID, plan string, r ConnectIMAPRequest) (*store.ExtAccount, error) {
	if !s.Entitled("imap", plan) {
		s.audit(ctx, orgID, userID, "", "entitlement.denied", "imap")
		return nil, ErrNotEntitled
	}
	email, err := smtpc.ParseAddress(r.Email)
	if err != nil || len(email) > 254 {
		return nil, fmt.Errorf("%w: email address", ErrBadRequest)
	}
	if r.Username == "" || len(r.Username) > 320 || strings.ContainsAny(r.Username, "\x00\r\n") ||
		r.Password == "" || len(r.Password) > 1024 || strings.ContainsAny(r.Password, "\x00\r\n") || len(r.DisplayName) > 200 {
		return nil, fmt.Errorf("%w: credentials", ErrBadRequest)
	}
	if !validSecurity(r.IMAPSecurity) || !validSecurity(r.SMTPSecurity) {
		return nil, fmt.Errorf("%w: connection security must be tls or starttls", ErrBadRequest)
	}
	if err := s.Policy.ValidateHostPort(r.IMAPHost, r.IMAPPort); err != nil {
		return nil, ErrBlockedHost
	}
	if err := s.Policy.ValidateHostPort(r.SMTPHost, r.SMTPPort); err != nil {
		return nil, ErrBlockedHost
	}

	ic := imapc.Config{Host: r.IMAPHost, Port: r.IMAPPort, Security: imapc.Security(r.IMAPSecurity),
		Username: r.Username, Password: r.Password, Policy: s.Policy}
	sc := smtpc.Config{Host: r.SMTPHost, Port: r.SMTPPort, Security: smtpc.Security(r.SMTPSecurity),
		Username: r.Username, Password: r.Password, Policy: s.Policy}
	if s.TLSRoots != nil {
		ic, sc = ic.TestTLS(s.TLSRoots), sc.TestTLS(s.TLSRoots)
	}
	tctx, cancel := context.WithTimeout(ctx, 40*time.Second)
	defer cancel()
	c, err := imapc.Dial(tctx, ic)
	if err != nil {
		return nil, classifyConnect(err)
	}
	_ = c.Close()
	if err := smtpc.Verify(tctx, sc); err != nil {
		return nil, classifyConnect(err)
	}

	a, err := s.Store.CreateExtAccount(ctx, store.CreateExtAccountInput{
		OrgID: orgID, UserID: userID, Provider: "imap", AuthKind: "password",
		Email: email, DisplayName: strings.TrimSpace(r.DisplayName), Username: r.Username, Secret: r.Password,
		IMAPHost: strings.ToLower(r.IMAPHost), IMAPPort: r.IMAPPort, IMAPSecurity: r.IMAPSecurity,
		SMTPHost: strings.ToLower(r.SMTPHost), SMTPPort: r.SMTPPort, SMTPSecurity: r.SMTPSecurity,
	})
	if err == nil {
		s.audit(ctx, orgID, userID, a.ID, "account.connected", "imap")
	}
	return a, err
}

// classifyConnect maps a dial/login error to a user-facing error. The remote
// server's own text is never passed through.
func classifyConnect(err error) error {
	var ne net.Error
	switch {
	case errors.Is(err, netguard.ErrResolvedReserved):
		return ErrUnreachable // do not reveal which internal names exist
	case errors.Is(err, netguard.ErrBlocked):
		return ErrBlockedHost
	case errors.Is(err, imapc.ErrAuth), errors.Is(err, smtpc.ErrAuth), errors.Is(err, oauth.ErrGrantRevoked):
		return ErrAuthFailed
	case errors.Is(err, imapc.ErrInsecure), errors.Is(err, smtpc.ErrInsecure):
		return ErrInsecure
	case errors.As(err, &ne), errors.Is(err, context.DeadlineExceeded):
		return ErrUnreachable
	}
	return ErrUnreachable
}

// Disconnect removes a mailbox and its local mirror. A Google grant is revoked
// at Google (best effort); the member's mail on their provider is never touched.
func (s *Service) Disconnect(ctx context.Context, orgID, userID, id string) error {
	w, err := s.Store.ExtAccountCreds(ctx, orgID, userID, id)
	if err != nil {
		return err
	}
	if w.AuthKind == "oauth" && w.Provider == oauth.Gmail && s.OAuth != nil {
		rctx, cancel := context.WithTimeout(ctx, 5*time.Second)
		if err := s.OAuth.Revoke(rctx, oauth.Gmail, w.Secret); err != nil {
			s.Log.Warn("google revoke failed", "account", id, "err", err)
		}
		cancel()
	}
	if err := s.Store.DeleteExtAccount(ctx, orgID, userID, id); err != nil {
		return err
	}
	s.audit(ctx, orgID, userID, id, "account.disconnected", w.Provider)
	return nil
}

// ReconnectPassword re-credentials a password account after the member changed
// their mailbox password: the new one is PROVEN against the real servers first.
func (s *Service) ReconnectPassword(ctx context.Context, orgID, userID, id, password string) error {
	w, err := s.Store.ExtAccountCreds(ctx, orgID, userID, id)
	if err != nil {
		return err
	}
	if w.AuthKind != "password" {
		return ErrBadRequest
	}
	if password == "" || len(password) > 1024 || strings.ContainsAny(password, "\x00\r\n") {
		return fmt.Errorf("%w: credentials", ErrBadRequest)
	}
	ic := imapc.Config{Host: w.IMAPHost, Port: w.IMAPPort, Security: imapc.Security(w.IMAPSecurity), Username: w.Username, Password: password, Policy: s.Policy}
	sc := smtpc.Config{Host: w.SMTPHost, Port: w.SMTPPort, Security: smtpc.Security(w.SMTPSecurity), Username: w.Username, Password: password, Policy: s.Policy}
	if s.TLSRoots != nil {
		ic, sc = ic.TestTLS(s.TLSRoots), sc.TestTLS(s.TLSRoots)
	}
	tctx, cancel := context.WithTimeout(ctx, 40*time.Second)
	defer cancel()
	c, err := imapc.Dial(tctx, ic)
	if err != nil {
		return classifyConnect(err)
	}
	_ = c.Close()
	if err := smtpc.Verify(tctx, sc); err != nil {
		return classifyConnect(err)
	}
	if err := s.Store.ReplaceExtAccountSecret(ctx, orgID, userID, id, password); err != nil {
		return err
	}
	s.audit(ctx, orgID, userID, id, "account.reauthorised", "password")
	return nil
}

// ── connections used by actions, downloads and sending ───────────────────────

func (s *Service) imapConfig(ctx context.Context, w *store.ExtAccountWork) (imapc.Config, error) {
	cfg := imapc.Config{Host: w.IMAPHost, Port: w.IMAPPort, Security: imapc.Security(w.IMAPSecurity), Username: w.Username, Policy: s.Policy}
	if w.AuthKind == "oauth" {
		tok, err := s.Tokens.AccessToken(ctx, w.OrgID, w.ID)
		if err != nil {
			return cfg, err
		}
		cfg.AccessToken, cfg.Username = tok, w.Email
	} else {
		cfg.Password = w.Secret
	}
	if s.TLSRoots != nil {
		cfg = cfg.TestTLS(s.TLSRoots)
	}
	return cfg, nil
}

func (s *Service) smtpConfig(ctx context.Context, w *store.ExtAccountWork) (smtpc.Config, error) {
	cfg := smtpc.Config{Host: w.SMTPHost, Port: w.SMTPPort, Security: smtpc.Security(w.SMTPSecurity), Username: w.Username, Policy: s.Policy}
	if w.AuthKind == "oauth" {
		tok, err := s.Tokens.AccessToken(ctx, w.OrgID, w.ID)
		if err != nil {
			return cfg, err
		}
		cfg.AccessToken, cfg.Username = tok, w.Email
	} else {
		cfg.Password = w.Secret
	}
	if s.TLSRoots != nil {
		cfg = cfg.TestTLS(s.TLSRoots)
	}
	return cfg, nil
}

// connect opens an IMAP session for an account the caller owns.
func (s *Service) connect(ctx context.Context, orgID, userID, accountID string) (*imapc.Client, *store.ExtAccountWork, error) {
	w, err := s.Store.ExtAccountCreds(ctx, orgID, userID, accountID)
	if err != nil {
		return nil, nil, err
	}
	if w.Status == "needs_reauth" {
		return nil, nil, ErrNeedsReauth
	}
	if err := s.ensureEntitled(ctx, orgID, userID, w.Provider); err != nil {
		return nil, nil, err
	}
	cfg, err := s.imapConfig(ctx, w)
	if err != nil {
		if errors.Is(err, oauth.ErrGrantRevoked) {
			return nil, nil, ErrNeedsReauth
		}
		return nil, nil, ErrUnreachable
	}
	c, err := imapc.Dial(ctx, cfg)
	if err != nil {
		return nil, nil, classifyConnect(err)
	}
	return c, w, nil
}

// preset resolves a provider's preset, honouring test overrides.
func (s *Service) preset(provider string) Preset {
	if p, ok := s.PresetOverride[provider]; ok {
		return p
	}
	return PresetFor(provider)
}

// audit records a security-relevant action. Best effort: it runs AFTER the action
// succeeded, so a failure to write the record is logged loudly rather than turned
// into an error for a user whose mailbox operation actually worked.
func (s *Service) audit(ctx context.Context, orgID, userID, accountID, action, detail string) {
	if err := s.Store.ExtAudit(context.WithoutCancel(ctx), orgID, userID, accountID, action, detail); err != nil {
		s.Log.Error("audit write failed", "action", action, "err", err)
	}
}

// userDownloads bounds concurrent attachment downloads per member, so one member
// (or a message with a hundred inline images) cannot occupy every slot or saturate
// the shared scanner.
var userDownloads = struct {
	mu sync.Mutex
	m  map[string]int
}{m: map[string]int{}}

const maxDownloadsPerUser = 3

func acquireUserDownload(user string) bool {
	userDownloads.mu.Lock()
	defer userDownloads.mu.Unlock()
	if userDownloads.m[user] >= maxDownloadsPerUser {
		return false
	}
	userDownloads.m[user]++
	return true
}

func releaseUserDownload(user string) {
	userDownloads.mu.Lock()
	defer userDownloads.mu.Unlock()
	if userDownloads.m[user]--; userDownloads.m[user] <= 0 {
		delete(userDownloads.m, user)
	}
}
