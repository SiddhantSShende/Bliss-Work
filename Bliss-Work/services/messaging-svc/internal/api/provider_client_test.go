package api

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"
)

func providerGet(t *testing.T, url string) *http.Response {
	t.Helper()
	req, err := http.NewRequestWithContext(context.Background(), http.MethodGet, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	resp, err := providerHTTPClient.Do(req)
	if err != nil {
		t.Fatalf("request failed: %v", err)
	}
	t.Cleanup(func() { resp.Body.Close() })
	return resp
}

// A redirect to a different host must not be followed: the request URL carries
// the provider apiKey in its query string.
func TestProviderClientRefusesCrossHostRedirect(t *testing.T) {
	var otherHits atomic.Int32
	other := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		otherHits.Add(1)
		w.WriteHeader(http.StatusOK)
	}))
	defer other.Close()
	provider := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, other.URL+"/steal?"+r.URL.RawQuery, http.StatusFound)
	}))
	defer provider.Close()

	resp := providerGet(t, provider.URL+"/x?apiKey=secret")
	if resp.StatusCode != http.StatusFound {
		t.Fatalf("want the 302 handed back to the caller, got %d", resp.StatusCode)
	}
	if n := otherHits.Load(); n != 0 {
		t.Fatalf("cross-host redirect was followed (%d hits)", n)
	}
}

// Same-host redirects keep working, so an ordinary provider path move is not a
// behaviour change.
func TestProviderClientFollowsSameHostRedirect(t *testing.T) {
	mux := http.NewServeMux()
	mux.HandleFunc("/old", func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, "/new?"+r.URL.RawQuery, http.StatusMovedPermanently)
	})
	mux.HandleFunc("/new", func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
	})
	srv := httptest.NewServer(mux)
	defer srv.Close()

	resp := providerGet(t, srv.URL+"/old?apiKey=secret")
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("same-host redirect not followed, got %d", resp.StatusCode)
	}
}

func TestProviderClientStopsRedirectLoop(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, r.URL.Path, http.StatusFound)
	}))
	defer srv.Close()

	resp := providerGet(t, srv.URL+"/loop")
	if resp.StatusCode != http.StatusFound {
		t.Fatalf("redirect loop should end on a 302 handed back, got %d", resp.StatusCode)
	}
}

// providerHTTPClient has no Client.Timeout of its own; the callers' context
// deadline (staticMapTimeout / geocodeTimeout) is the bound. Prove a provider
// that never answers is cut off by that deadline and the failure surfaces as an
// error, not a hang.
func TestProviderClientHonoursContextDeadline(t *testing.T) {
	release := make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		select {
		case <-release:
		case <-r.Context().Done():
		}
	}))
	defer srv.Close()
	defer close(release)

	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, srv.URL+"/hang", nil)
	if err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	resp, err := providerHTTPClient.Do(req)
	if err == nil {
		resp.Body.Close()
		t.Fatal("hung provider returned a response")
	}
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("want context deadline error, got %v", err)
	}
	if d := time.Since(start); d > 2*time.Second {
		t.Fatalf("deadline not honoured promptly: %v", d)
	}
}
