package crypto

// metrics.go: Phase 5.6 observability for the DEK cache — see
// docs/PERFORMANCE_REMEDIATION_STATUS.md (Appendix A, "/auth/me" sections) for
// why this exists (no cache hit/miss telemetry existed anywhere, which
// blocked ruling a cache-expiry thundering herd in or out).
//
// Deliberately NO org/user/version label on any of these: org_id is an
// unbounded, ever-growing label value, and version is per-org state that
// would multiply with it. "outcome" is the only label, bounded to exactly
// {hit, miss}. Prometheus's own job/instance labels already distinguish
// which service process a sample came from, so there is no separate
// "service" label either.
//
// currentDEK/dekForVersion are the only two functions instrumented — the
// same two a cache-miss can ever originate from (they are this file's
// equivalent of auth-svc's crypto.py _current_dek/_dek_for_version). Encrypt/
// Decrypt/DecryptCached/PeekVersion/WarmVersions are not touched; they either
// call into these two or never touch the cache's DB-reading path at all.
import (
	"time"

	"github.com/prometheus/client_golang/prometheus"
)

var (
	dekCacheHitsTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "dek_cache_hits_total",
		Help: "DEK cache lookups resolved from the in-process cache, with no org_keys read or KEK unwrap.",
	})
	dekCacheMissesTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "dek_cache_misses_total",
		Help: "DEK cache lookups that required an org_keys read and a KEK unwrap.",
	})
	dekCacheLookupDuration = prometheus.NewHistogramVec(
		prometheus.HistogramOpts{
			Name: "dek_cache_lookup_duration_seconds",
			Help: "Time spent resolving one DEK (currentDEK or dekForVersion), from entry to a usable key. " +
				"outcome=hit: dict lookup only. outcome=miss: includes the org_keys read and KEK unwrap.",
			// DefBuckets tops out at 10s, which is already generous for a
			// single Postgres read; narrower low-end buckets matter more
			// here since a hit is expected to be microseconds.
			Buckets: []float64{.0001, .00025, .0005, .001, .0025, .005, .01, .025, .05, .1, .25, .5, 1, 2.5, 5, 10},
		},
		[]string{"outcome"},
	)
)

func init() {
	prometheus.MustRegister(dekCacheHitsTotal, dekCacheMissesTotal, dekCacheLookupDuration)
}

// recordCacheLookup records one currentDEK/dekForVersion call. hit is true
// iff the DEK was already in-process-cached (no org_keys read, no Unwrap).
// Called unconditionally — including on the error path — so lookup-duration
// still reflects a failed miss (e.g. "no DEK for org/version") rather than
// silently excluding it.
func recordCacheLookup(hit bool, start time.Time) {
	outcome := "miss"
	counter := dekCacheMissesTotal
	if hit {
		outcome = "hit"
		counter = dekCacheHitsTotal
	}
	counter.Inc()
	dekCacheLookupDuration.WithLabelValues(outcome).Observe(time.Since(start).Seconds())
}

// A dek_cache_entries gauge (byVer's size) was considered and deliberately
// NOT added: a GaugeFunc closes over one specific *Cryptor, but New() is
// called many times across this package's own tests in the same test
// binary (crypto_test.go, crypto_interop_vectors_test.go) — registering a
// gauge inside New() would either panic on the second instance (duplicate
// metric name) or, behind a sync.Once, silently only ever expose the FIRST
// instance's count. Production only ever constructs one Cryptor (Build() is
// called once at startup — see its own doc comment), so this is a
// test-safety concern, not a production one; it is left for a future change
// that wires the gauge explicitly from cmd/server/main.go, the same place
// messaging_db_pool_* gauges are already wired against the one production
// pgxpool instance, rather than from inside this shared constructor.
