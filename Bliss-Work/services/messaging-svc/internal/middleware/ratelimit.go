// ratelimit.go: token-bucket rate limiter for messaging-svc.
//
// Design notes:
//   - Per-IP bucket (RealIP middleware must run first) caps anonymous abuse.
//   - Per-user bucket (parsed from JWT after auth middleware) caps signed-in
//     abuse; one of the two will dominate depending on traffic shape.
//   - The bucket store is sharded with LRU eviction so a sustained attack
//     can't OOM us by minting unique keys.
//   - Buckets live in Redis when REDIS_URL is set, so the limit is one budget
//     across the fleet rather than one per pod, and fall back to the in-process
//     shards here whenever Redis cannot answer. See ratelimit_shared.go.
//
// This file used to argue for in-process buckets ONLY, on the grounds that a
// limiter which never sees Redis has no way to turn a Redis outage into a 500.
// The reasoning was sound and the conclusion was not: per-pod buckets mean a
// caller's real allowance is the configured one multiplied by the replica count,
// so the limit stopped meaning anything at exactly the scale it was written for.
// The availability argument is preserved instead of discarded — every Redis
// failure degrades to these buckets rather than failing the request, so the
// worst case is the behaviour this file used to have on purpose.
//
// Client-IP trust logic lives in ratelimit_clientip.go; the HTTP-facing
// middlewares and the 429 response body live in ratelimit_http.go.
package middleware

import (
	"context"
	"sync"
	"time"

	"golang.org/x/time/rate"
)

// Bucket parameters. Reads are cheaper than writes; the token budget reflects
// that — a user can list-inbox 10x per second but only send messages ~2/sec.
type Limits struct {
	IPPerMinute      int
	UserReadsPerMin  int
	UserWritesPerMin int
}

// DefaultLimits is what the prod stack uses. Tweak via Limiter{Limits:...}.
var DefaultLimits = Limits{
	IPPerMinute:      300,
	UserReadsPerMin:  600,
	UserWritesPerMin: 120,
}

// keyShard caps total bucket count per shard. With 64 shards and 1024 entries
// each, we hold ~64k buckets — bounded memory under attack.
const (
	numShards     = 64
	maxPerShard   = 1024
	bucketTTL     = 5 * time.Minute
	sweepInterval = 1 * time.Minute
)

type bucket struct {
	lim       *rate.Limiter
	touchedAt time.Time
}

type shard struct {
	mu sync.Mutex
	m  map[string]*bucket
}

// Limiter holds the bucket store and per-call rate-allowance lookup. One
// instance shared across the whole router.
type Limiter struct {
	Limits Limits
	shards [numShards]shard

	// shared is the fleet-wide bucket store. Nil means single-pod behaviour:
	// the in-process shards below are the whole limiter, exactly as before.
	// See ratelimit_shared.go for why it can only ever ADD accuracy and never
	// take away availability.
	shared *SharedStore
}

// NewLimiter constructs a Limiter with the given Limits (use DefaultLimits if
// you're not testing) and kicks off the periodic eviction goroutine.
func NewLimiter(l Limits) *Limiter {
	out := &Limiter{Limits: l}
	for i := range out.shards {
		out.shards[i].m = make(map[string]*bucket, 64)
	}
	go out.sweepLoop()
	return out
}

// WithShared makes the limiter fleet-wide, drawing every caller's tokens from
// one bucket in Redis instead of one per pod. A nil store leaves it per-pod.
func (l *Limiter) WithShared(s *SharedStore) *Limiter {
	l.shared = s
	return l
}

// Shared reports whether fleet-wide limiting is active, for a startup log. The
// difference is invisible from outside until someone counts requests, so it is
// worth saying out loud which one is running.
func (l *Limiter) Shared() bool { return l != nil && l.shared != nil }

func (l *Limiter) shardFor(key string) *shard {
	var h uint32 = 2166136261
	for i := 0; i < len(key); i++ {
		h ^= uint32(key[i])
		h *= 16777619
	}
	return &l.shards[h%numShards]
}

// Allow records one event against the in-process bucket keyed at `key`. perMin
// is the steady-state rate; the burst is set to the rate so a quiet caller can
// emit ~one minute of traffic at once.
//
// This is the per-pod path. Prefer AllowCtx, which consults the shared bucket
// first when one is configured and falls back to here when it cannot.
func (l *Limiter) Allow(key string, perMin int) bool {
	s := l.shardFor(key)
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now()
	b, ok := s.m[key]
	if !ok {
		if len(s.m) >= maxPerShard {
			evictOne(s.m, now)
		}
		b = &bucket{lim: rate.NewLimiter(rate.Every(time.Minute/time.Duration(perMin)), perMin)}
		s.m[key] = b
	}
	b.touchedAt = now
	return b.lim.Allow()
}

// AllowCtx is Allow, consulting the fleet-wide bucket first.
//
// The fallback is the whole safety argument. Redis unreachable, slow, erroring
// or simply not configured all land in the same place: the in-process bucket
// that was the entire limiter before this existed. There is no path here that
// turns a Redis problem into a refused request.
//
// Note what is NOT done: the in-process bucket is not also debited on the shared
// path. Charging both would mean a single pod's local budget silently capping a
// caller below the fleet-wide limit they were granted, which is the per-pod bug
// this replaces wearing a different hat.
func (l *Limiter) AllowCtx(ctx context.Context, key string, perMin int) bool {
	if allowed, ok := l.shared.allow(ctx, key, perMin); ok {
		return allowed
	}
	return l.Allow(key, perMin)
}

// evictSample is how many entries a full shard inspects to pick a victim.
//
// ── Why sampling rather than "drop the oldest" ───────────────────────────────
// This used to scan the WHOLE shard — all 1,024 entries — under the shard mutex,
// on every request that minted a new key once the shard was full. That is an
// amplifier pointed at the exact traffic the limiter exists to stop: an
// IP-rotating flood mints a new key per request BY CONSTRUCTION, so each request
// paid a full map walk while holding a lock every other request on that shard
// was waiting for. The control got more expensive precisely as the attack got
// worse.
//
// Sampling a few entries and evicting the oldest of those is the standard trade
// (it is what Redis does for its own LRU): O(1) instead of O(shard), and the
// victim is only approximately the oldest — which costs nothing here, because
// the map is a bounded cache of token buckets and evicting a slightly-newer one
// just means that caller starts with a full bucket. The eviction is not a
// security boundary; the shared Redis bucket is.
//
// 8 samples make it very likely the victim is in the older part of the shard,
// and Go's map iteration order is randomised per range, so the sample is
// genuinely spread rather than always hitting the same slots.
const evictSample = 8

// evictOne removes approximately the least-recently-used entry.
//
// Prefers anything already past bucketTTL: those are dead regardless, so
// dropping one costs nothing at all and leaves the live entries alone.
func evictOne(m map[string]*bucket, now time.Time) {
	var victim string
	var victimAt time.Time
	seen := 0
	for k, v := range m {
		if now.Sub(v.touchedAt) > bucketTTL {
			delete(m, k) // already expired — the free win
			return
		}
		if victim == "" || v.touchedAt.Before(victimAt) {
			victim, victimAt = k, v.touchedAt
		}
		if seen++; seen >= evictSample {
			break
		}
	}
	if victim != "" {
		delete(m, victim)
	}
}

func (l *Limiter) sweepLoop() {
	t := time.NewTicker(sweepInterval)
	defer t.Stop()
	for now := range t.C {
		l.sweep(now)
	}
}

func (l *Limiter) sweep(now time.Time) {
	for i := range l.shards {
		s := &l.shards[i]
		s.mu.Lock()
		for k, v := range s.m {
			if now.Sub(v.touchedAt) > bucketTTL {
				delete(s.m, k)
			}
		}
		s.mu.Unlock()
	}
}
