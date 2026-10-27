package middleware

import (
	"encoding/json"
	"net/http"
)

// PerIPMiddleware caps requests by source IP. Use this as the outermost layer
// on the authed group so anonymous floods (token-spray, scrapers) are blocked
// before they ever hit JWT verification.
func (l *Limiter) PerIPMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ip := clientIP(r)
		if !l.AllowCtx(r.Context(), "ip:"+ip, l.Limits.IPPerMinute) {
			writeRateLimited(w, r, l.Limits.IPPerMinute)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// PerIPBudget caps by IP with an explicit allowance, in a bucket of its own.
//
// For a public route whose legitimate sender is a SERVICE rather than a
// browser, and which therefore has a completely different natural rate. The
// per-IP default is sized for a person clicking things; a machine reporting
// every participant and track event in every room on the deployment shares one
// source address and will exceed it while behaving perfectly normally.
//
// Still capped, and still by IP: the route is unauthenticated at the transport
// layer, so an allowance is what stops an open endpoint being an amplifier. The
// separate `name` keeps that budget from being spent by, or spending, the
// ordinary per-IP allowance for the same address.
func (l *Limiter) PerIPBudget(name string, perMinute int) func(http.Handler) http.Handler {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if !l.AllowCtx(r.Context(), name+":"+clientIP(r), perMinute) {
				writeRateLimited(w, r, perMinute)
				return
			}
			next.ServeHTTP(w, r)
		})
	}
}

// PerUserMiddleware caps requests by JWT subject. Writes (POST/PUT/PATCH/
// DELETE) are limited harder than reads, and they bucket independently — a
// chatty inbox-poller shouldn't lock the user out of sending a message. The
// extractor returns the user id from the verified JWT context; an empty
// string falls through (the per-IP limit already covered the anonymous case).
func (l *Limiter) PerUserMiddleware(userExtractor func(*http.Request) string) func(http.Handler) http.Handler {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			uid := userExtractor(r)
			if uid == "" {
				next.ServeHTTP(w, r)
				return
			}
			key := "user:" + uid + ":r"
			budget := l.Limits.UserReadsPerMin
			if isWrite(r.Method) {
				key = "user:" + uid + ":w"
				budget = l.Limits.UserWritesPerMin
			}
			if !l.AllowCtx(r.Context(), key, budget) {
				writeRateLimited(w, r, budget)
				return
			}
			next.ServeHTTP(w, r)
		})
	}
}

func isWrite(method string) bool {
	switch method {
	case http.MethodPost, http.MethodPut, http.MethodPatch, http.MethodDelete:
		return true
	}
	return false
}

// rateLimitedBody is the same envelope shape errors.go's apiErrorBody
// produces (packages/shared/src/types/errors.ts ApiErrorBody) — duplicated
// rather than imported, since internal/api already imports this package and
// importing back would cycle.
type rateLimitedBody struct {
	Error rateLimitedPayload `json:"error"`
}

type rateLimitedPayload struct {
	Code      string `json:"code"`
	Message   string `json:"message"`
	RequestID string `json:"requestId"`
}

// writeRateLimited emits 429 + canonical body + Retry-After.
func writeRateLimited(w http.ResponseWriter, r *http.Request, perMin int) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Retry-After", "60") // one bucket window
	w.WriteHeader(http.StatusTooManyRequests)
	// json.Marshal, not string concatenation: rid is the caller-supplied
	// X-Request-Id header (requestid.go accepts anything up to 128 bytes with
	// no character filtering, by design — it exists to echo back whatever the
	// client sent). Splicing it into a hand-built JSON literal let a quote or
	// brace in that header inject arbitrary sibling keys into this response
	// body; Marshal escapes it like any other string value instead.
	body, err := json.Marshal(rateLimitedBody{Error: rateLimitedPayload{
		Code:      "rate_limited",
		Message:   "too many requests",
		RequestID: RequestIDFromContext(r.Context()),
	}})
	if err != nil {
		// Every field above is a plain string; Marshal cannot fail on this
		// shape. Fall back to a body with no requestId rather than 0 bytes.
		body = []byte(`{"error":{"code":"rate_limited","message":"too many requests"}}`)
	}
	_, _ = w.Write(body)
	_ = perMin // reserved for future per-route budget labels
}
