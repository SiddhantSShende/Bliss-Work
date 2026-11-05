package server

import (
	"crypto/hmac"
	"crypto/sha1" // #nosec G505 -- coturn REST API mandates HMAC-SHA1 for TURN creds
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http"
	"os"
	"strings"
	"time"

	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

// TURN REST config (coturn use-auth-secret). The static secret never leaves the
// server; clients get a short-lived username/password derived from it. STUN/TURN
// URLs are injected from the environment so the same binary runs anywhere.
var (
	turnSecret = os.Getenv("TURN_SECRET")
	turnURLs   = splitList(os.Getenv("TURN_URLS"))
	stunURLs   = splitList(os.Getenv("STUN_URLS"))
)

// turnTTL is how long a minted TURN credential stays valid (seconds). The client
// re-fetches before placing a call, so a call never starts on a stale credential.
const turnTTL = 3600

func splitList(s string) []string {
	var out []string
	for _, p := range strings.Split(s, ",") {
		if p = strings.TrimSpace(p); p != "" {
			out = append(out, p)
		}
	}
	return out
}

// handleTurnCredentials returns the ICE servers for a WebRTC call. STUN entries
// need no auth; TURN entries carry a short-lived HMAC-SHA1 credential (the coturn
// long-term-credential REST API). A valid access token is required so only
// authenticated users can mint TURN credentials. When TURN is unconfigured it
// returns STUN-only (or an empty list) so calls degrade gracefully.
func (s *Server) handleTurnCredentials(w http.ResponseWriter, r *http.Request) {
	claims, err := s.verifier.VerifyFor(r.Context(), extractToken(r), r.Method)
	if err != nil {
		http.Error(w, http.StatusText(authzStatus(err)), authzStatus(err))
		return
	}
	type iceServer struct {
		URLs       []string `json:"urls"`
		Username   string   `json:"username,omitempty"`
		Credential string   `json:"credential,omitempty"`
	}
	servers := make([]iceServer, 0, 2)
	if len(stunURLs) > 0 {
		servers = append(servers, iceServer{URLs: stunURLs})
	}
	// Whether a relay was actually on offer, not just whether the request
	// succeeded. With no TURN secret or URL this endpoint still answers 200 —
	// with STUN only — and every client behind a symmetric NAT then fails to
	// connect while the API looks perfectly healthy. Counting the two cases
	// apart is what makes that visible; `turn="unavailable"` climbing means
	// calls are failing for a reason no error rate will show.
	turnState := wsmetrics.TurnUnavailable
	if turnSecret != "" && len(turnURLs) > 0 {
		turnState = wsmetrics.TurnOffered
	}
	wsmetrics.TurnCredentialsTotal.WithLabelValues(turnState).Inc()

	if turnSecret != "" && len(turnURLs) > 0 {
		// coturn REST: username = "<expiryUnix>:<userId>", credential =
		// base64(HMAC-SHA1(secret, username)).
		expiry := time.Now().Add(turnTTL * time.Second).Unix()
		username := fmt.Sprintf("%d:%s", expiry, claims.UserID)
		mac := hmac.New(sha1.New, []byte(turnSecret))
		_, _ = mac.Write([]byte(username))
		servers = append(servers, iceServer{
			URLs:       turnURLs,
			Username:   username,
			Credential: base64.StdEncoding.EncodeToString(mac.Sum(nil)),
		})
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(map[string]any{"iceServers": servers, "ttl": turnTTL})
}
