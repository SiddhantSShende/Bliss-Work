package service

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"errors"
	"net/url"
	"strings"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/store"
)

// OAuthSessionCookie is the cookie that binds an authorisation to the browser
// that started it.
const OAuthSessionCookie = "bw_extmail_oauth"

const stateTTL = 10 * time.Minute

// StartOAuth begins connecting (or re-authorising) a Gmail/Outlook mailbox. It
// returns the provider's consent URL and the random browser-session value the
// caller must set as an HttpOnly cookie. accountID != "" means re-authorise.
func (s *Service) StartOAuth(ctx context.Context, orgID, userID, plan, provider, accountID, redirectAfter string) (authURL, sessionSecret string, err error) {
	if provider != oauth.Gmail && provider != oauth.Microsoft {
		return "", "", ErrBadRequest
	}
	if !s.Entitled(provider, plan) {
		s.audit(ctx, orgID, userID, accountID, "entitlement.denied", provider)
		return "", "", ErrNotEntitled
	}
	if s.OAuth == nil || !s.OAuth.Configured(provider) {
		return "", "", ErrNotConfigured
	}
	var hint string
	if accountID != "" {
		a, err := s.Store.GetExtAccount(ctx, orgID, userID, accountID)
		if err != nil {
			return "", "", err
		}
		if a.Provider != provider {
			return "", "", ErrBadRequest
		}
		hint = a.Email
	}
	state, stateHash := oauth.NewState()
	verifier, challenge := oauth.NewPKCE()
	sb := make([]byte, 32)
	_, _ = rand.Read(sb)
	sessionSecret = base64.RawURLEncoding.EncodeToString(sb)
	sess := sha256.Sum256([]byte(sessionSecret))
	if err := s.Store.CreateExtOAuthState(ctx, store.ExtOAuthState{
		OrgID: orgID, UserID: userID, Provider: provider, AccountID: accountID,
		CodeVerifier: verifier, BrowserSessionHash: sess[:], RedirectAfter: s.safeRedirect(redirectAfter),
	}, stateHash, stateTTL); err != nil {
		return "", "", err
	}
	authURL, err = s.OAuth.AuthorizeURL(provider, state, challenge, s.redirectURI(provider), hint)
	return authURL, sessionSecret, err
}

func (s *Service) redirectURI(provider string) string {
	return strings.TrimRight(s.Cfg.RedirectBase, "/") + "/" + provider
}

// safeRedirect only ever returns a same-site path. The value round-trips through
// the provider and back to a public endpoint, so an absolute URL there would be
// an open redirect for anyone who can start a flow.
func (s *Service) safeRedirect(p string) string {
	if p == "" || len(p) > 300 || !strings.HasPrefix(p, "/") || strings.HasPrefix(p, "//") ||
		strings.ContainsAny(p, "\\") || strings.ContainsFunc(p, func(r rune) bool { return r < 0x20 || r == 0x7f }) {
		return ""
	}
	if u, err := url.Parse(p); err != nil || u.Host != "" || u.Scheme != "" {
		return ""
	}
	return p
}

// OAuthResult is where the user goes next and what to tell them.
type OAuthResult struct {
	Redirect  string // same-site path
	Outcome   string // "connected" | an error code (access_denied, auth_failed, …)
	AccountID string
}

// FinishOAuth handles the provider's redirect. It never trusts anything in the
// request except through the stored state: the org and user come from the state
// row, the code is redeemed with the stored PKCE verifier, and the browser must
// present the session cookie set at Start.
func (s *Service) FinishOAuth(ctx context.Context, provider, state, code, providerError, sessionCookie string) OAuthResult {
	res := s.finishOAuth(ctx, provider, state, code, providerError, sessionCookie)
	if provider == oauth.Gmail || provider == oauth.Microsoft {
		metrics.OAuthResults.WithLabelValues(provider, res.Outcome).Inc()
	}
	return res
}

func (s *Service) finishOAuth(ctx context.Context, provider, state, code, providerError, sessionCookie string) OAuthResult {
	var st *store.ExtOAuthState
	fail := func(redirect, outcome string) OAuthResult {
		if st != nil {
			s.audit(ctx, st.OrgID, st.UserID, st.AccountID, "oauth.failed", outcome)
		}
		return OAuthResult{Redirect: redirect, Outcome: outcome}
	}
	if state == "" {
		return fail("", "invalid_state")
	}
	var err error
	st, err = s.Store.ConsumeExtOAuthState(ctx, oauth.HashState(state))
	if err != nil || st.Provider != provider {
		return fail("", "invalid_state")
	}
	sess := sha256.Sum256([]byte(sessionCookie))
	if sessionCookie == "" || subtle.ConstantTimeCompare(sess[:], st.BrowserSessionHash) != 1 {
		return fail("", "invalid_state")
	}
	if providerError != "" {
		return fail(st.RedirectAfter, "access_denied")
	}
	if code == "" || len(code) > 4096 {
		return fail(st.RedirectAfter, "invalid_request")
	}
	tctx, cancel := context.WithTimeout(ctx, 40*time.Second)
	defer cancel()

	tok, err := s.OAuth.Exchange(tctx, provider, code, st.CodeVerifier, s.redirectURI(provider))
	if err != nil || tok.Refresh == "" {
		// No refresh token means no way to keep syncing: treat it as a failed
		// connection rather than storing an account that dies in an hour.
		return fail(st.RedirectAfter, "exchange_failed")
	}
	id, err := oauth.IdentityFromIDToken(tok.IDToken)
	if err != nil {
		return fail(st.RedirectAfter, "identity_failed")
	}

	// Prove the grant actually works for IMAP before keeping it. For Microsoft this
	// is where "admin consent required" or "IMAP disabled for this mailbox" shows.
	p := s.preset(provider)
	ic := imapc.Config{Host: p.IMAPHost, Port: p.IMAPPort, Security: imapc.Security(p.IMAPSecurity),
		Username: id.Email, AccessToken: tok.Access, Policy: s.Policy}
	if s.TLSRoots != nil {
		ic = ic.TestTLS(s.TLSRoots)
	}
	c, err := imapc.Dial(tctx, ic)
	if err != nil {
		return fail(st.RedirectAfter, "imap_denied")
	}
	_ = c.Close()

	if st.AccountID != "" {
		// Re-authorisation must be for the SAME mailbox, or one member could swap
		// another account's grant into a row that shows the old address.
		a, err := s.Store.GetExtAccount(ctx, st.OrgID, st.UserID, st.AccountID)
		if err != nil || !strings.EqualFold(a.Email, id.Email) {
			return fail(st.RedirectAfter, "wrong_account")
		}
		if err := s.Store.ReplaceExtAccountSecret(ctx, st.OrgID, st.UserID, st.AccountID, tok.Refresh); err != nil {
			return fail(st.RedirectAfter, "internal")
		}
		s.audit(ctx, st.OrgID, st.UserID, st.AccountID, "account.reauthorised", provider)
		return OAuthResult{Redirect: st.RedirectAfter, Outcome: "connected", AccountID: st.AccountID}
	}
	a, err := s.Store.CreateExtAccount(ctx, store.CreateExtAccountInput{
		OrgID: st.OrgID, UserID: st.UserID, Provider: provider, AuthKind: "oauth",
		Email: id.Email, DisplayName: id.Name, Username: id.Email, Secret: tok.Refresh,
		IMAPHost: p.IMAPHost, IMAPPort: p.IMAPPort, IMAPSecurity: p.IMAPSecurity,
		SMTPHost: p.SMTPHost, SMTPPort: p.SMTPPort, SMTPSecurity: p.SMTPSecurity,
	})
	switch {
	case errors.Is(err, store.ErrExtAccountExists):
		return fail(st.RedirectAfter, "already_connected")
	case errors.Is(err, store.ErrExtAccountLimit):
		return fail(st.RedirectAfter, "limit_reached")
	case err != nil:
		return fail(st.RedirectAfter, "internal")
	}
	// The grant we just redeemed carries a fresh access token; cache it so the
	// first sync does not immediately refresh.
	s.audit(ctx, st.OrgID, st.UserID, a.ID, "account.connected", provider)
	return OAuthResult{Redirect: st.RedirectAfter, Outcome: "connected", AccountID: a.ID}
}
