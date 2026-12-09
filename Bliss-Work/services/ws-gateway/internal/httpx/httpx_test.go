package httpx

import (
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// burst fires `conc` concurrent GETs, `rounds` times, and returns how many TCP
// connections the server saw. Every request holds its connection briefly so the
// burst really is concurrent.
func burst(t *testing.T, c *http.Client, conc, rounds int) int64 {
	t.Helper()
	var conns int64
	srv := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		time.Sleep(20 * time.Millisecond)
		_, _ = w.Write([]byte("ok"))
	}))
	srv.Config.ConnState = func(_ net.Conn, s http.ConnState) {
		if s == http.StateNew {
			atomic.AddInt64(&conns, 1)
		}
	}
	srv.Start()
	defer srv.Close()
	for r := 0; r < rounds; r++ {
		var wg sync.WaitGroup
		for i := 0; i < conc; i++ {
			wg.Add(1)
			go func() {
				defer wg.Done()
				resp, err := c.Get(srv.URL)
				if err != nil {
					t.Errorf("get: %v", err)
					return
				}
				_, _ = io.Copy(io.Discard, resp.Body)
				_ = resp.Body.Close()
			}()
		}
		wg.Wait()
	}
	return atomic.LoadInt64(&conns)
}

func TestNewClientReusesConnectionsUnderConcurrency(t *testing.T) {
	const conc, rounds = 16, 5
	def := burst(t, &http.Client{Timeout: 5 * time.Second}, conc, rounds)
	tuned := burst(t, NewClient(5*time.Second), conc, rounds)
	t.Logf("TCP connections opened for %d rounds x %d concurrent requests: default transport=%d, httpx.NewClient=%d", rounds, conc, def, tuned)
	if tuned > conc+2 {
		t.Fatalf("tuned client opened %d connections; want <= %d (only the first burst should dial)", tuned, conc+2)
	}
	if def <= tuned {
		t.Fatalf("expected the default transport to open more connections than the tuned one (default=%d tuned=%d)", def, tuned)
	}
}

func TestNewClientKeepsTimeoutAndDoesNotShareDefaultTransport(t *testing.T) {
	c := NewClient(3 * time.Second)
	if c.Timeout != 3*time.Second {
		t.Fatalf("timeout = %v", c.Timeout)
	}
	tr, ok := c.Transport.(*http.Transport)
	if !ok || tr == http.DefaultTransport {
		t.Fatalf("transport must be a private clone, got %T", c.Transport)
	}
	if tr.MaxIdleConnsPerHost != idlePerHost {
		t.Fatalf("MaxIdleConnsPerHost = %d", tr.MaxIdleConnsPerHost)
	}
}
