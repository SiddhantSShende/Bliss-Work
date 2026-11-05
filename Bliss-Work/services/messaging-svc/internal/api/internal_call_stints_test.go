package api

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

// The stint feed is how telemetry learns who was in which call. It must be reachable only
// with the internal secret, fail CLOSED when no secret is configured, and reject malformed
// cursors before it touches the store (these cases never reach the database).
func TestInternalCallStints_AuthAndInputValidation(t *testing.T) {
	old := internalToken
	t.Cleanup(func() { internalToken = old })
	s := &Server{} // a nil store proves every case below is decided before any query

	call := func(token, query string) int {
		req := httptest.NewRequest(http.MethodGet, "/internal/calls/stints"+query, nil)
		if token != "" {
			req.Header.Set("X-Internal-Token", token)
		}
		w := httptest.NewRecorder()
		s.internalCallStints(w, req)
		return w.Code
	}

	internalToken = "" // not configured: nobody gets in, not even with a header
	if got := call("anything", ""); got != http.StatusUnauthorized {
		t.Fatalf("unconfigured secret must fail closed, got %d", got)
	}

	internalToken = "s3cret"
	if got := call("", ""); got != http.StatusUnauthorized {
		t.Fatalf("missing token: want 401, got %d", got)
	}
	if got := call("wrong", ""); got != http.StatusUnauthorized {
		t.Fatalf("wrong token: want 401, got %d", got)
	}
	for _, q := range []string{
		"?afterUpdatedAt=yesterday",
		"?afterId=not-a-uuid",
		"?limit=0",
		"?limit=1001",
		"?limit=abc",
	} {
		if got := call("s3cret", q); got != http.StatusBadRequest {
			t.Fatalf("%s: want 400, got %d", q, got)
		}
	}
}
