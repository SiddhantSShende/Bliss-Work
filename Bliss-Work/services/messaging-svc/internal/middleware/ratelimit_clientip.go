package middleware

import (
	"net"
	"net/http"
	"os"
	"strconv"
	"strings"
)

// clientIP identifies the caller for rate-limiting purposes.
//
// It reads the LAST entry of X-Forwarded-For, not the first. That distinction is
// the whole point: XFF is a list a client can pre-populate, and each proxy
// APPENDS the peer it actually saw. So the leftmost entry is whatever the client
// claimed, and only the rightmost was observed by our own edge.
//
// chi's middleware.RealIP used to do this job and took the leftmost value, which
// made this limiter trivially bypassable — send a different X-Forwarded-For on
// every request and every request lands in a fresh bucket, defeating a control
// whose entire job is stopping anonymous floods before JWT verification. That is
// the vulnerability behind RealIP's deprecation (GHSA-3fxj-6jh8-hvhx).
//
// TRUST MODEL: TRUSTED_PROXY_HOPS proxies sit in front of this service, and
// only the entry THEY observed may be believed.
//
// ── Why this is configurable now ─────────────────────────────────────────────
// This used to hardcode "skip exactly one entry from the right", with a comment
// saying that if a second trusted proxy were ever added, someone must come back
// and change the number. That is a latent failure with no error and no knob: a
// topology change — a load balancer in front of Caddy, an ingress that
// OVERWRITES rather than appends, a direct internal caller — silently turns the
// outermost anti-flood defence off, and nothing reports it.
//
// A load test made the shape concrete against a directly-reachable service:
// 500 requests from one source with no header → 212 rate-limited; 500 identical
// requests with a varying X-Forwarded-For → 0 rate-limited. Through Caddy this
// is safe, because Caddy APPENDS the address it observed, so the rightmost
// entry is Caddy's observation rather than the client's claim. Reachable
// directly, the client's claim is the only entry and it wins.
//
// The four Python services already take this as `TRUSTED_PROXY_HOPS` (see
// auth-svc/app/net.py), and the asymmetry was the actual defect: the same
// question answered two different ways in one platform, one of them with a
// number that cannot be changed without a code edit. This is deliberately the
// SAME semantics — count in from the right, fall back to the peer — so the two
// halves cannot drift.
//
// Setting it too HIGH is the dangerous direction: it starts believing entries a
// client supplied. Too low narrows the bucket to a proxy, which throttles
// everyone together — bad, but not a bypass.

// trustedProxyHops is how many proxies append to X-Forwarded-For before us.
// Read once at startup; TRUSTED_PROXY_HOPS=0 disables header parsing entirely
// and keys on the direct peer, which is correct for a service exposed with no
// proxy at all.
var trustedProxyHops = func() int {
	v := strings.TrimSpace(os.Getenv("TRUSTED_PROXY_HOPS"))
	if v == "" {
		return 1 // the Caddy edge — the deployed topology
	}
	n, err := strconv.Atoi(v)
	if err != nil || n < 0 {
		return 1
	}
	return n
}()

// SetTrustedProxyHops overrides the hop count. FOR TESTS ONLY — production
// reads the environment once at startup, because a limiter whose trust model
// can change at runtime is a limiter whose trust model can be changed.
func SetTrustedProxyHops(n int) { trustedProxyHops = n }

// ClientIP is clientIP for callers outside this package. Same trust model.
func ClientIP(r *http.Request) string { return clientIP(r) }

func clientIP(r *http.Request) string {
	if trustedProxyHops > 0 {
		if xff := r.Header.Get("X-Forwarded-For"); xff != "" {
			// Index from the RIGHT: entries are appended by each proxy, so the
			// leftmost is whatever the client claimed and only the rightmost
			// hops were actually observed by infrastructure we run.
			parts := make([]string, 0, 4)
			for _, p := range strings.Split(xff, ",") {
				if p = strings.TrimSpace(p); p != "" {
					parts = append(parts, p)
				}
			}
			// Fewer entries than hops means the request did not traverse the
			// topology we expect. Falling back to the peer is the fail-SAFE
			// direction: it narrows the bucket rather than widening it to
			// something the caller chose.
			if len(parts) >= trustedProxyHops {
				if ip := parts[len(parts)-trustedProxyHops]; ip != "" {
					return ip
				}
			}
		}
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	return host
}
