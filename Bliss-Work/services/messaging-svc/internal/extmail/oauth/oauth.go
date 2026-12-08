// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package oauth is the OAuth2 (authorization code + PKCE) client for the two
// providers BlissWork connects centrally: Google (Gmail) and Microsoft
// (Outlook / Exchange Online).
//
// The applications are BlissWork's own, configured once for the deployment —
// customers do not register apps. Everything here is verified only against a
// local fake token endpoint in tests: real Google/Microsoft logins need real
// credentials and, for Gmail's restricted scope, Google's verification and CASA
// assessment (docs/external-mail/ARCHITECTURE.md §12).
package oauth

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

// Provider names, shared with the account table's CHECK.
const (
	Gmail     = "gmail"
	Microsoft = "microsoft"
)

// Errors callers branch on.
var (
	// ErrNotConfigured: this deployment has no OAuth app for the provider.
	ErrNotConfigured = errors.New("oauth provider not configured")
	// ErrGrantRevoked: the refresh token no longer works (revoked, expired,
	// consent withdrawn). The user must re-authorise.
	ErrGrantRevoked = errors.New("oauth grant revoked")
)

// App is one provider's registered application.
type App struct {
	ClientID     string
	ClientSecret string
	// Tenant is the Microsoft directory: "common" (any work or personal account),
	// "organizations", or a tenant id. Ignored for Google.
	Tenant string
}

// Endpoints are overridable so tests can point at a local server.
type Endpoints struct {
	Authorize, Token, Revoke string
}

func (c *Client) endpoints(provider string) Endpoints {
	if e, ok := c.Override[provider]; ok {
		return e
	}
	switch provider {
	case Gmail:
		return Endpoints{
			Authorize: "https://accounts.google.com/o/oauth2/v2/auth",
			Token:     "https://oauth2.googleapis.com/token",
			Revoke:    "https://oauth2.googleapis.com/revoke",
		}
	case Microsoft:
		t := c.Apps[Microsoft].Tenant
		if t == "" {
			t = "common"
		}
		base := "https://login.microsoftonline.com/" + url.PathEscape(t) + "/oauth2/v2.0"
		return Endpoints{Authorize: base + "/authorize", Token: base + "/token"}
	}
	return Endpoints{}
}

// Scopes requested per provider. Least privilege that still permits IMAP + SMTP:
//   - Gmail has no narrower scope for IMAP than the full-mailbox one — which is
//     why Google classes it "restricted" and requires verification + CASA.
//   - Microsoft: IMAP and SMTP-submission scopes on the Outlook resource, plus
//     offline_access for the refresh token, plus OIDC scopes for the identity.
func Scopes(provider string) []string {
	switch provider {
	case Gmail:
		return []string{"openid", "email", "https://mail.google.com/"}
	case Microsoft:
		return []string{"openid", "email", "profile", "offline_access",
			"https://outlook.office.com/IMAP.AccessAsUser.All", "https://outlook.office.com/SMTP.Send"}
	}
	return nil
}

// Client performs the OAuth operations.
type Client struct {
	Apps     map[string]App
	HTTP     *http.Client
	Override map[string]Endpoints // tests
	Now      func() time.Time
}

func (c *Client) now() time.Time {
	if c.Now != nil {
		return c.Now()
	}
	return time.Now()
}

func (c *Client) http() *http.Client {
	if c.HTTP != nil {
		return c.HTTP
	}
	return &http.Client{Timeout: 15 * time.Second}
}

// Configured reports whether the deployment has an app for provider.
func (c *Client) Configured(provider string) bool {
	a, ok := c.Apps[provider]
	return ok && a.ClientID != "" && a.ClientSecret != ""
}

// NewPKCE returns a verifier and its S256 challenge.
func NewPKCE() (verifier, challenge string) {
	b := make([]byte, 48)
	_, _ = rand.Read(b)
	verifier = base64.RawURLEncoding.EncodeToString(b)
	sum := sha256.Sum256([]byte(verifier))
	return verifier, base64.RawURLEncoding.EncodeToString(sum[:])
}

// NewState returns an unguessable state value and its sha256 (what is stored).
func NewState() (state string, hash []byte) {
	b := make([]byte, 32)
	_, _ = rand.Read(b)
	state = base64.RawURLEncoding.EncodeToString(b)
	return state, HashState(state)
}

// HashState is the stored form of a state value.
func HashState(state string) []byte {
	h := sha256.Sum256([]byte(state))
	return h[:]
}

// AuthorizeURL builds the consent URL.
func (c *Client) AuthorizeURL(provider, state, challenge, redirectURI, loginHint string) (string, error) {
	if !c.Configured(provider) {
		return "", ErrNotConfigured
	}
	q := url.Values{
		"client_id":             {c.Apps[provider].ClientID},
		"redirect_uri":          {redirectURI},
		"response_type":         {"code"},
		"scope":                 {strings.Join(Scopes(provider), " ")},
		"state":                 {state},
		"code_challenge":        {challenge},
		"code_challenge_method": {"S256"},
	}
	switch provider {
	case Gmail:
		// offline + consent: a refresh token is only issued on a consent screen.
		q.Set("access_type", "offline")
		q.Set("prompt", "consent")
		q.Set("include_granted_scopes", "false")
	case Microsoft:
		q.Set("prompt", "select_account")
	}
	if loginHint != "" {
		q.Set("login_hint", loginHint)
	}
	return c.endpoints(provider).Authorize + "?" + q.Encode(), nil
}

// Tokens is a token-endpoint grant.
type Tokens struct {
	Access  string
	Refresh string
	Expires time.Time
	IDToken string
}

type tokenResp struct {
	AccessToken  string `json:"access_token"`
	RefreshToken string `json:"refresh_token"`
	ExpiresIn    int64  `json:"expires_in"`
	IDToken      string `json:"id_token"`
	Error        string `json:"error"`
}

func (c *Client) tokenRequest(ctx context.Context, provider string, form url.Values) (*Tokens, error) {
	if !c.Configured(provider) {
		return nil, ErrNotConfigured
	}
	app := c.Apps[provider]
	form.Set("client_id", app.ClientID)
	form.Set("client_secret", app.ClientSecret)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.endpoints(provider).Token, strings.NewReader(form.Encode()))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	req.Header.Set("Accept", "application/json")
	resp, err := c.http().Do(req)
	if err != nil {
		return nil, fmt.Errorf("token endpoint: %w", redact(err))
	}
	defer resp.Body.Close()
	body, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	var tr tokenResp
	_ = json.Unmarshal(body, &tr)
	if resp.StatusCode != http.StatusOK || tr.AccessToken == "" {
		// invalid_grant is the provider saying the refresh token is dead; every
		// other failure (5xx, throttling, a bad request) is transient or ours.
		if tr.Error == "invalid_grant" || tr.Error == "interaction_required" || tr.Error == "consent_required" {
			return nil, ErrGrantRevoked
		}
		return nil, fmt.Errorf("token endpoint: http %d %s", resp.StatusCode, safeCode(tr.Error))
	}
	exp := c.now().Add(time.Duration(tr.ExpiresIn) * time.Second)
	if tr.ExpiresIn <= 0 {
		exp = c.now().Add(30 * time.Minute)
	}
	return &Tokens{Access: tr.AccessToken, Refresh: tr.RefreshToken, Expires: exp, IDToken: tr.IDToken}, nil
}

// Exchange redeems an authorization code.
func (c *Client) Exchange(ctx context.Context, provider, code, verifier, redirectURI string) (*Tokens, error) {
	t, err := c.tokenRequest(ctx, provider, url.Values{
		"grant_type": {"authorization_code"}, "code": {code}, "code_verifier": {verifier}, "redirect_uri": {redirectURI}})
	if errors.Is(err, ErrGrantRevoked) {
		return nil, errors.New("authorization code rejected")
	}
	return t, err
}

// Refresh exchanges a refresh token for a fresh access token.
func (c *Client) Refresh(ctx context.Context, provider, refreshToken string) (*Tokens, error) {
	return c.tokenRequest(ctx, provider, url.Values{"grant_type": {"refresh_token"}, "refresh_token": {refreshToken}})
}

// Revoke tells Google to forget a grant (best effort). Microsoft offers no
// per-token revocation endpoint; the user removes the grant from their account.
func (c *Client) Revoke(ctx context.Context, provider, token string) error {
	ep := c.endpoints(provider).Revoke
	if ep == "" || token == "" {
		return nil
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, ep, strings.NewReader(url.Values{"token": {token}}.Encode()))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	resp, err := c.http().Do(req)
	if err != nil {
		return redact(err)
	}
	resp.Body.Close()
	return nil
}

// Identity is who authorised.
type Identity struct{ Email, Name string }

// IdentityFromIDToken reads the account email from the OIDC id_token.
//
// The signature is deliberately NOT verified: OIDC Core §3.1.3.7 allows skipping
// it when the token was received directly from the token endpoint over TLS, which
// is the only way it reaches this function. It is used to LABEL the account, never
// to authenticate a BlissWork user — the BlissWork identity comes from the state
// row bound to the logged-in session.
func IdentityFromIDToken(idToken string) (Identity, error) {
	parts := strings.Split(idToken, ".")
	if len(parts) != 3 {
		return Identity{}, errors.New("malformed id_token")
	}
	raw, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil {
		return Identity{}, errors.New("malformed id_token")
	}
	var c struct {
		Email             string `json:"email"`
		PreferredUsername string `json:"preferred_username"`
		Name              string `json:"name"`
	}
	if err := json.Unmarshal(raw, &c); err != nil {
		return Identity{}, errors.New("malformed id_token")
	}
	email := c.Email
	if email == "" {
		email = c.PreferredUsername // Microsoft work/school accounts
	}
	email = strings.ToLower(strings.TrimSpace(email))
	if !strings.Contains(email, "@") || strings.ContainsAny(email, "\r\n\x00 ") || len(email) > 320 {
		return Identity{}, errors.New("id_token carries no usable email")
	}
	return Identity{Email: email, Name: strings.TrimSpace(c.Name)}, nil
}

// redact strips the request URL from a transport error; url.Error includes it
// and the token endpoint URL is harmless, but form bodies are never included —
// this keeps that invariant explicit.
func redact(err error) error {
	var ue *url.Error
	if errors.As(err, &ue) {
		return fmt.Errorf("%s: %w", ue.Op, ue.Err)
	}
	return err
}

// safeCode keeps a provider error code only if it looks like one (a short
// snake_case token), so server-controlled text never reaches a log line.
func safeCode(s string) string {
	if s == "" || len(s) > 40 {
		return ""
	}
	for _, r := range s {
		if !(r >= 'a' && r <= 'z' || r == '_') {
			return ""
		}
	}
	return s
}
