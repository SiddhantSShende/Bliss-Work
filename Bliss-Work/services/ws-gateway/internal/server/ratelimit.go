package server

import (
	"sync"
	"time"
)

// tokenBucket is a plain token bucket: it refills at `rate` tokens per second up
// to `burst`, and each admitted event takes one. Not safe for concurrent use —
// a connection's buckets are owned by its read loop alone. The clock is passed
// in so tests can drive time deterministically.
type tokenBucket struct {
	rate, burst, tokens float64
	last                time.Time
}

func newTokenBucket(ratePerSec float64, burst int, now time.Time) tokenBucket {
	return tokenBucket{rate: ratePerSec, burst: float64(burst), tokens: float64(burst), last: now}
}

func (b *tokenBucket) allow(now time.Time) bool {
	if elapsed := now.Sub(b.last).Seconds(); elapsed > 0 {
		b.tokens = min(b.burst, b.tokens+elapsed*b.rate)
		b.last = now
	}
	if b.tokens < 1 {
		return false
	}
	b.tokens--
	return true
}

// userBudget limits an action per USER across all of that user's connections.
//
// A per-connection limit alone is bypassed by opening more connections; the
// hello burst (a presence snapshot of the whole org, a replay, possibly a
// hydrate call) is exactly the work worth guarding that way. The number of
// connections a user can hold is already capped (WS_MAX_CONNS_PER_USER); this
// caps what they can do by cycling them.
//
// Memory is bounded: when full, buckets idle for longer than `idle` are dropped,
// and if that does not make room everything is — the same hard-bound trade the
// signalling caches make (see internal/ttlcache). Losing a bucket only means a
// user briefly gets a fresh budget.
type userBudget struct {
	rate  float64
	burst int
	idle  time.Duration
	max   int

	mu      sync.Mutex
	buckets map[string]*userBucket
}

type userBucket struct {
	tokenBucket
	seen time.Time
}

func newUserBudget(ratePerSec float64, burst int, idle time.Duration, max int) *userBudget {
	return &userBudget{rate: ratePerSec, burst: burst, idle: idle, max: max, buckets: make(map[string]*userBucket)}
}

func (u *userBudget) allow(user string, now time.Time) bool {
	u.mu.Lock()
	defer u.mu.Unlock()
	b, ok := u.buckets[user]
	if !ok {
		if len(u.buckets) >= u.max {
			for k, v := range u.buckets {
				if now.Sub(v.seen) > u.idle {
					delete(u.buckets, k)
				}
			}
			if len(u.buckets) >= u.max {
				u.buckets = make(map[string]*userBucket)
			}
		}
		b = &userBucket{tokenBucket: newTokenBucket(u.rate, u.burst, now)}
		u.buckets[user] = b
	}
	b.seen = now
	return b.allow(now)
}
