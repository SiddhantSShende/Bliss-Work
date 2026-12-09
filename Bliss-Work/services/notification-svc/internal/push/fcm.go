// Package push delivers notification-svc's notifications to Android devices
// through Firebase Cloud Messaging (HTTP v1 API).
//
// It is deliberately dependency-free (standard library only): the service
// account's private key signs a short-lived JWT, Google's token endpoint turns
// that into an OAuth access token, and that token authorises each send. The
// private key never leaves this process — the mobile app only ever holds the
// public google-services.json.
package push

import (
	"bytes"
	"context"
	"crypto"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"
)

const (
	fcmScope        = "https://www.googleapis.com/auth/firebase.messaging"
	defaultTokenURI = "https://oauth2.googleapis.com/token"
	defaultFCMBase  = "https://fcm.googleapis.com"
)

// ErrUnregistered means FCM says this registration token will never work again
// (the app was uninstalled or its data cleared, or the token belongs to another
// Firebase project). The caller must delete it; retrying is pointless.
var ErrUnregistered = errors.New("fcm: token unregistered")

// ErrTransient marks failures worth one retry: FCM/OAuth 5xx, 429, or a network error.
var ErrTransient = errors.New("fcm: transient failure")

// serviceAccount is the subset of a Firebase service-account key file we use.
type serviceAccount struct {
	ProjectID   string `json:"project_id"`
	ClientEmail string `json:"client_email"`
	PrivateKey  string `json:"private_key"`
	TokenURI    string `json:"token_uri"`
}

// FCM sends messages through the HTTP v1 API. Safe for concurrent use.
type FCM struct {
	sa      serviceAccount
	key     *rsa.PrivateKey
	client  *http.Client
	fcmBase string
	now     func() time.Time

	mu      sync.Mutex
	access  string
	expires time.Time
}

// ParseServiceAccount builds an FCM sender from the contents of a service-account
// key file. Raw JSON and base64-encoded JSON are both accepted, because a
// multi-line JSON blob is awkward to carry in an environment variable.
func ParseServiceAccount(raw []byte) (*FCM, error) {
	raw = bytes.TrimSpace(raw)
	if len(raw) > 0 && raw[0] != '{' {
		dec, err := base64.StdEncoding.DecodeString(string(raw))
		if err != nil {
			return nil, fmt.Errorf("fcm service account is neither JSON nor base64 JSON: %w", err)
		}
		raw = dec
	}
	var sa serviceAccount
	if err := json.Unmarshal(raw, &sa); err != nil {
		return nil, fmt.Errorf("parse fcm service account: %w", err)
	}
	if sa.ProjectID == "" || sa.ClientEmail == "" || sa.PrivateKey == "" {
		return nil, errors.New("fcm service account is missing project_id, client_email or private_key")
	}
	if sa.TokenURI == "" {
		sa.TokenURI = defaultTokenURI
	}
	block, _ := pem.Decode([]byte(sa.PrivateKey))
	if block == nil {
		return nil, errors.New("fcm service account private_key is not PEM")
	}
	parsed, err := x509.ParsePKCS8PrivateKey(block.Bytes)
	if err != nil {
		return nil, fmt.Errorf("parse fcm private key: %w", err)
	}
	key, ok := parsed.(*rsa.PrivateKey)
	if !ok {
		return nil, errors.New("fcm private key is not RSA")
	}
	return &FCM{
		sa:      sa,
		key:     key,
		client:  newFCMHTTPClient(),
		fcmBase: defaultFCMBase,
		now:     time.Now,
	}, nil
}

// ProjectID is the Firebase project this sender posts to.
func (f *FCM) ProjectID() string { return f.sa.ProjectID }

// accessToken returns a cached OAuth token, refreshing it a minute before expiry.
func (f *FCM) accessToken(ctx context.Context) (string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.access != "" && f.now().Before(f.expires.Add(-time.Minute)) {
		return f.access, nil
	}
	assertion, err := f.signedJWT()
	if err != nil {
		return "", err
	}
	form := url.Values{
		"grant_type": {"urn:ietf:params:oauth:grant-type:jwt-bearer"},
		"assertion":  {assertion},
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, f.sa.TokenURI, strings.NewReader(form.Encode()))
	if err != nil {
		return "", err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	resp, err := f.client.Do(req)
	if err != nil {
		return "", fmt.Errorf("%w: oauth: %v", ErrTransient, err)
	}
	defer resp.Body.Close()
	body, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if resp.StatusCode != http.StatusOK {
		err := fmt.Errorf("oauth token endpoint returned %d: %s", resp.StatusCode, truncate(string(body), 300))
		if resp.StatusCode >= 500 || resp.StatusCode == http.StatusTooManyRequests {
			return "", fmt.Errorf("%w: %v", ErrTransient, err)
		}
		return "", err
	}
	var tok struct {
		AccessToken string `json:"access_token"`
		ExpiresIn   int    `json:"expires_in"`
	}
	if err := json.Unmarshal(body, &tok); err != nil || tok.AccessToken == "" {
		return "", fmt.Errorf("oauth token response unreadable: %v", err)
	}
	f.access = tok.AccessToken
	f.expires = f.now().Add(time.Duration(tok.ExpiresIn) * time.Second)
	return f.access, nil
}

func (f *FCM) signedJWT() (string, error) {
	iat := f.now().Unix()
	header, _ := json.Marshal(map[string]string{"alg": "RS256", "typ": "JWT"})
	claims, _ := json.Marshal(map[string]any{
		"iss":   f.sa.ClientEmail,
		"scope": fcmScope,
		"aud":   f.sa.TokenURI,
		"iat":   iat,
		"exp":   iat + 3600,
	})
	enc := base64.RawURLEncoding
	signing := enc.EncodeToString(header) + "." + enc.EncodeToString(claims)
	sum := sha256.Sum256([]byte(signing))
	sig, err := rsa.SignPKCS1v15(rand.Reader, f.key, crypto.SHA256, sum[:])
	if err != nil {
		return "", fmt.Errorf("sign fcm jwt: %w", err)
	}
	return signing + "." + enc.EncodeToString(sig), nil
}

// Send delivers one message to one registration token.
func (f *FCM) Send(ctx context.Context, token string, m Message) error {
	access, err := f.accessToken(ctx)
	if err != nil {
		return err
	}
	payload, err := json.Marshal(map[string]any{"message": m.wire(token)})
	if err != nil {
		return err
	}
	endpoint := fmt.Sprintf("%s/v1/projects/%s/messages:send", f.fcmBase, url.PathEscape(f.sa.ProjectID))
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(payload))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Authorization", "Bearer "+access)
	resp, err := f.client.Do(req)
	if err != nil {
		return fmt.Errorf("%w: %v", ErrTransient, err)
	}
	defer resp.Body.Close()
	body, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if resp.StatusCode == http.StatusOK {
		return nil
	}
	if resp.StatusCode == http.StatusUnauthorized {
		// The cached OAuth token was rejected (revoked / clock skew). Drop it so
		// the retry mints a fresh one.
		f.mu.Lock()
		f.access = ""
		f.mu.Unlock()
		return fmt.Errorf("%w: fcm rejected the access token", ErrTransient)
	}
	if isUnregistered(resp.StatusCode, body) {
		return ErrUnregistered
	}
	err = fmt.Errorf("fcm returned %d: %s", resp.StatusCode, truncate(string(body), 300))
	if resp.StatusCode >= 500 || resp.StatusCode == http.StatusTooManyRequests {
		return fmt.Errorf("%w: %v", ErrTransient, err)
	}
	return err
}

// isUnregistered reports whether an FCM error response means the token is dead.
// INVALID_ARGUMENT is deliberately NOT included: it is also what a malformed
// payload produces, and treating our own bug as "token dead" would delete every
// user's registration.
func isUnregistered(status int, body []byte) bool {
	var e struct {
		Error struct {
			Status  string `json:"status"`
			Details []struct {
				ErrorCode string `json:"errorCode"`
			} `json:"details"`
		} `json:"error"`
	}
	_ = json.Unmarshal(body, &e)
	for _, d := range e.Error.Details {
		if d.ErrorCode == "UNREGISTERED" || d.ErrorCode == "SENDER_ID_MISMATCH" {
			return true
		}
	}
	return status == http.StatusNotFound || e.Error.Status == "NOT_FOUND"
}

func truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return s[:n] + "…"
}

// newFCMHTTPClient returns the FCM client. A nil Transport would use
// http.DefaultTransport, which keeps only 2 idle connections per host: with several
// dispatcher workers all posting to fcm.googleapis.com, every call beyond the second
// concurrent one closed its connection and paid a new TCP + TLS handshake.
func newFCMHTTPClient() *http.Client {
	tr := http.DefaultTransport.(*http.Transport).Clone()
	tr.MaxIdleConnsPerHost = 16
	tr.IdleConnTimeout = 90 * time.Second
	return &http.Client{Transport: tr, Timeout: 10 * time.Second}
}
