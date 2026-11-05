package api

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// A cross-origin client (the web app, and every desktop file:// renderer) can
// only read response headers the server lists in Access-Control-Expose-Headers.
// Retry-After is how a 429 or a "still converting" 202 says how long to wait; if
// it is not exposed the client silently falls back to guessing.
func TestCORSExposesRetryAfterAndRequestID(t *testing.T) {
	h := testRouter(t)

	req := httptest.NewRequest(http.MethodGet, "/healthz", nil)
	req.Header.Set("Origin", "file://")
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)

	exposed := strings.ToLower(rec.Header().Get("Access-Control-Expose-Headers"))
	for _, want := range []string{"retry-after", "x-request-id"} {
		if !strings.Contains(exposed, want) {
			t.Fatalf("Access-Control-Expose-Headers = %q, want it to include %q", exposed, want)
		}
	}
}
