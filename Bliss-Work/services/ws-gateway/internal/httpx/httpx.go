// Package httpx builds HTTP clients for ws-gateway's calls to other services.
//
// An http.Client with a nil Transport uses http.DefaultTransport, whose
// MaxIdleConnsPerHost is 2. Every call to the SAME host beyond the second
// concurrent one then closes its connection when it finishes, so bursts (8-way
// parallel ack flushes, hydrate calls during a reconnect storm) pay a fresh TCP
// handshake on every request instead of reusing a pooled connection.
package httpx

import (
	"net/http"
	"time"
)

const (
	// idlePerHost is the number of idle keep-alive connections retained per upstream
	// host. 32 matches internal/push's client, the other busy internal caller.
	idlePerHost = 32
	idleTimeout = 90 * time.Second
)

// NewClient returns a client with the given per-request timeout and a private
// transport (cloned from the default, so proxy/dial/TLS settings are unchanged)
// that keeps up to idlePerHost idle connections per host.
func NewClient(timeout time.Duration) *http.Client {
	tr := http.DefaultTransport.(*http.Transport).Clone()
	tr.MaxIdleConnsPerHost = idlePerHost
	tr.IdleConnTimeout = idleTimeout
	return &http.Client{Transport: tr, Timeout: timeout}
}
