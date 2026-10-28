package server

import (
	"net/http"
	"net/url"
	"regexp"
	"strings"
)

// Electron desktop origins (file://, app://, and the "null" Origin Chromium
// sends from a file:// document) are allowed in every environment; loopback
// origins only in non-prod (gated in isAllowedOrigin on the web-origin
// scheme).
var desktopOriginRe = regexp.MustCompile(`(?i)^(file://.*|app://.*|null)$`)
var localhostOriginRe = regexp.MustCompile(`(?i)^https?://(localhost|127\.0\.0\.1)(:\d+)?$`)

// isAllowedOrigin is the single Origin-validation policy shared by the
// credentialed CORS middleware (plain HTTP routes) and the WebSocket upgrade
// handler (handleWS). Keeping one function means the WS path can never drift
// from — or be weaker than — the allowlist already enforced for HTTP.
//
// The comparison is exact, not substring/suffix/prefix: origin is parsed
// with net/url and its scheme+host (host includes the port) is compared
// character-for-character against cfg.WebOrigin's parsed scheme+host. This
// deliberately rejects classic bypass attempts such as:
//   - "https://evil-example.com"            (naive suffix match on "example.com")
//   - "https://example.com.evil.com"        (naive prefix match on "example.com")
//   - "https://exampleXcom"                  (naive character-class confusion)
//
// Electron's renderer sends either "null" or a "file://"/"app://" Origin
// (verified against apps/desktop's WebSocketImpl — Electron's net/WebSocket
// stack has no HTTP(S) origin to send for a packaged app loaded from disk).
// That is the one documented, narrow carve-out: those three literal forms
// are allowed in every environment because there is no "real" origin for a
// desktop build to send, and the connection is additionally authenticated by
// the caller's JWT regardless of Origin (see handleWS). Everything else —
// empty, missing, or unparseable Origin — is rejected.
func isAllowedOrigin(cfg Config, origin string) bool {
	if desktopOriginRe.MatchString(origin) {
		return true
	}
	if origin == "" {
		return false
	}
	u, err := url.Parse(origin)
	if err != nil || u.Scheme == "" || u.Host == "" {
		return false
	}
	// Reject anything carrying userinfo, a path, query, or fragment — a
	// well-formed browser/Electron Origin header never has any of those, and
	// allowing them would widen the exact-match surface unnecessarily.
	if u.User != nil || u.Path != "" && u.Path != "/" || u.RawQuery != "" || u.Fragment != "" {
		return false
	}

	normalized := u.Scheme + "://" + u.Host

	if want, err := url.Parse(cfg.WebOrigin); err == nil && want.Scheme != "" && want.Host != "" {
		if normalized == want.Scheme+"://"+want.Host {
			return true
		}
	} else if normalized == cfg.WebOrigin {
		// cfg.WebOrigin itself failed to parse (should not happen in
		// practice); fall back to exact string equality rather than failing
		// open.
		return true
	}

	allowLocalhost := !strings.HasPrefix(cfg.WebOrigin, "https://")
	if allowLocalhost && localhostOriginRe.MatchString(normalized) {
		return true
	}
	return false
}

// cors applies credentialed CORS for the configured web origin and Electron.
// Credentialed requests forbid the "*" wildcard, so echo the specific origin
// and the requested headers.
func (s *Server) cors(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		origin := r.Header.Get("Origin")
		if origin != "" && isAllowedOrigin(s.cfg, origin) {
			w.Header().Set("Access-Control-Allow-Origin", origin)
			w.Header().Set("Vary", "Origin")
			w.Header().Set("Access-Control-Allow-Credentials", "true")
			w.Header().Set("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
			reqHeaders := r.Header.Get("Access-Control-Request-Headers")
			if reqHeaders == "" {
				reqHeaders = "Authorization, Content-Type"
			}
			w.Header().Set("Access-Control-Allow-Headers", reqHeaders)
		}
		if r.Method == http.MethodOptions {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		next.ServeHTTP(w, r)
	})
}
