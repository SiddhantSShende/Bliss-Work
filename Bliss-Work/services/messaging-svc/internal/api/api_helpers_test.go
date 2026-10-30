package api

import (
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

// TestClearBodyDeadlines verifies that the function used to exempt the
// large-body routes (attachment upload/download, recordings, previews, mail
// attachments) from the server-wide ReadTimeout/WriteTimeout does not error
// against a real http.ResponseWriter. httptest.NewRecorder does not
// implement http.Hijacker/SetReadDeadline, so this exercises it against an
// actual net/http connection via httptest.Server instead of asserting
// anything about ResponseRecorder.
func TestClearBodyDeadlines(t *testing.T) {
	called := false
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		clearBodyDeadlines(w)
		called = true
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	resp, err := http.Get(srv.URL)
	if err != nil {
		t.Fatalf("request failed: %v", err)
	}
	defer resp.Body.Close()

	if !called {
		t.Fatal("handler did not run")
	}
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("got status %d, want 200", resp.StatusCode)
	}
}

// TestClearBodyDeadlines_ActuallyLiftsDeadline strengthens the above: rather
// than only checking the handler ran without error, it configures the
// server with a very short ReadTimeout/WriteTimeout, calls
// clearBodyDeadlines, then has the handler sleep well past (5x) that
// timeout before writing its response. There is no exported getter for a
// net.Conn's deadline, so this is observed the only way that matters in
// practice: if clearBodyDeadlines had not actually lifted the deadline, the
// slow write below would fail (deadline exceeded) instead of succeeding.
func TestClearBodyDeadlines_ActuallyLiftsDeadline(t *testing.T) {
	const shortTimeout = 150 * time.Millisecond

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}

	srv := &http.Server{
		Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			clearBodyDeadlines(w)
			// Sleep 5x the server's WriteTimeout. If the deadline were
			// still in force, the subsequent write would be aborted.
			time.Sleep(5 * shortTimeout)
			w.WriteHeader(http.StatusOK)
			_, _ = w.Write([]byte("ok"))
		}),
		ReadTimeout:  shortTimeout,
		WriteTimeout: shortTimeout,
		IdleTimeout:  shortTimeout,
	}
	go srv.Serve(ln)
	defer srv.Close()

	client := &http.Client{Timeout: 5 * time.Second}
	resp, err := client.Get("http://" + ln.Addr().String() + "/")
	if err != nil {
		t.Fatalf("request failed (deadline was not lifted): %v", err)
	}
	defer resp.Body.Close()

	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("reading body failed (deadline was not lifted): %v", err)
	}
	if resp.StatusCode != http.StatusOK || string(body) != "ok" {
		t.Fatalf("got status %d body %q, want 200 \"ok\"", resp.StatusCode, body)
	}
}
