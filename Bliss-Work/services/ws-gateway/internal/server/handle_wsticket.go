package server

import (
	"encoding/json"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/task-board/ws-gateway/internal/auth"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/wsticket"
)

// EnableTickets turns on POST /ws-ticket and `GET /ws?ticket=`. It must be
// called once, before Handler(). cfg.Keys == nil leaves tickets disabled
// (/ws-ticket answers 404) but still applies the WS_ALLOW_QUERY_TOKEN policy.
//
// STATUS: source-only, never compiled. See WS_TICKET_FINAL_DESIGN.md.
func (s *Server) EnableTickets(cfg wsticket.Config, st wsticket.Store) {
	s.ticketCfg = cfg
	s.rejectQueryToken = !cfg.AllowQueryToken
	if cfg.Keys == nil {
		return
	}
	cfgOrigin := Config{WebOrigin: s.cfg.WebOrigin}
	s.tickets = wsticket.NewService(cfg, st, s.verifier, func(o string) bool { return isAllowedOrigin(cfgOrigin, o) }, s.log)
}

// TicketService exposes the service (nil when disabled) so main can wire the
// session-revoke consumer's marker to it.
func (s *Server) TicketService() *wsticket.Service { return s.tickets }

func writeTicketJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func bearerFromAuthorization(r *http.Request) string {
	h := strings.TrimSpace(r.Header.Get("Authorization"))
	if len(h) > len("Bearer ") && strings.EqualFold(h[:len("Bearer ")], "Bearer ") {
		return strings.TrimSpace(h[len("Bearer "):])
	}
	return ""
}

// handleWSTicket implements POST /ws-ticket. Bodies are generic by design (no
// user/session existence signal); the credential comes from the Authorization
// header only and is never logged.
func (s *Server) handleWSTicket(w http.ResponseWriter, r *http.Request) {
	start := time.Now()
	defer func() { wsmetrics.WSTicketMintSeconds.Observe(time.Since(start).Seconds()) }()
	w.Header().Set("Cache-Control", "no-store")

	if r.Method != http.MethodPost {
		w.Header().Set("Allow", http.MethodPost)
		writeTicketJSON(w, http.StatusMethodNotAllowed, map[string]string{"error": "method_not_allowed"})
		return
	}
	if !s.tickets.Enabled() {
		wsmetrics.WSTicketMinted.WithLabelValues("disabled").Inc()
		writeTicketJSON(w, http.StatusNotFound, map[string]string{"error": "not_found"})
		return
	}
	r.Body = http.MaxBytesReader(w, r.Body, 1024) // the request has no body; cap anything sent

	out, fail := s.tickets.Mint(r.Context(), wsticket.MintInput{
		Bearer:   bearerFromAuthorization(r),
		Origin:   r.Header.Get("Origin"),
		ClientIP: wsticket.ClientIP(r.RemoteAddr, r.Header.Get("X-Forwarded-For"), s.ticketCfg.TrustedProxyHops),
	})
	if fail != nil {
		if fail.Status == http.StatusTooManyRequests {
			w.Header().Set("Retry-After", strconv.Itoa(int((fail.RetryAfter+time.Second-1)/time.Second)))
		}
		writeTicketJSON(w, fail.Status, map[string]string{"error": fail.Slug})
		return
	}
	writeTicketJSON(w, http.StatusOK, map[string]any{
		"ticket":     out.Ticket,
		"expires_in": out.ExpiresIn,
		"v":          1,
	})
}

// authenticateWS authenticates a /ws handshake and writes the failure response
// itself. ok=false means the response is already written.
//
// Selection (design §1.2): a `ticket` query parameter selects the ticket path
// EXCLUSIVELY — any `token` parameter or Authorization header is ignored, so a
// failed ticket can never be retried or downgraded within the same request.
// Otherwise the legacy path runs: an Authorization bearer header is always
// accepted (it is not a URL credential); `?token=` is accepted only while
// WS_ALLOW_QUERY_TOKEN is true and is counted either way.
func (s *Server) authenticateWS(w http.ResponseWriter, r *http.Request, origin string) (*auth.Claims, bool) {
	q := r.URL.Query()
	if q.Has("ticket") {
		if !s.tickets.Enabled() {
			http.Error(w, http.StatusText(http.StatusUnauthorized), http.StatusUnauthorized)
			return nil, false
		}
		claims, fail := s.tickets.Consume(r.Context(), q.Get("ticket"), origin)
		if fail != nil {
			http.Error(w, http.StatusText(fail.Status), fail.Status)
			return nil, false
		}
		return claims, true
	}

	if bearerFromAuthorization(r) == "" && strings.TrimSpace(q.Get("token")) != "" {
		platform := wsticket.OriginClass(origin)
		if s.rejectQueryToken {
			wsmetrics.WSLegacyQueryToken.WithLabelValues(platform, "rejected").Inc()
			http.Error(w, http.StatusText(http.StatusUnauthorized), http.StatusUnauthorized)
			return nil, false
		}
		wsmetrics.WSLegacyQueryToken.WithLabelValues(platform, "accepted").Inc()
	}

	token := extractToken(r)
	claims, err := s.verifier.VerifyFor(r.Context(), token, http.MethodGet)
	if err != nil {
		s.log.Warn("ws auth rejected", "err", err)
		http.Error(w, http.StatusText(authzStatus(err)), authzStatus(err))
		return nil, false
	}
	return claims, true
}
