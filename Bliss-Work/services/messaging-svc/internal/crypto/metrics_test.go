package crypto

import (
	"context"
	"testing"

	dto "github.com/prometheus/client_model/go"

	"github.com/prometheus/client_golang/prometheus/testutil"
)

// hitCount/missCount read the current counter values. Tests compare DELTAS
// (before/after), not absolutes — these are package-level metrics shared by
// every test in this binary, so an absolute assertion would be flaky.
func hitCount(t *testing.T) float64 {
	t.Helper()
	return testutil.ToFloat64(dekCacheHitsTotal)
}

func missCount(t *testing.T) float64 {
	t.Helper()
	return testutil.ToFloat64(dekCacheMissesTotal)
}

// histogramSampleCount reads the sample count for one outcome label of
// dekCacheLookupDuration. testutil.CollectAndCount counts registered metric
// FAMILIES/series, not observations, so it can't tell "a new sample was
// recorded" from "the label already existed" — this reads the real
// _count field instead.
func histogramSampleCount(t *testing.T, outcome string) uint64 {
	t.Helper()
	var m dto.Metric
	if err := dekCacheLookupDuration.WithLabelValues(outcome).(interface{ Write(*dto.Metric) error }).Write(&m); err != nil {
		t.Fatalf("writing histogram metric: %v", err)
	}
	return m.GetHistogram().GetSampleCount()
}

func TestCacheMiss_IncrementsMissCounterAndRecordsDuration(t *testing.T) {
	ctx := context.Background()
	c := newTestCryptor(t)
	db := newFakeDB()
	c.SetKeyCommitter(db.committer())

	missesBefore := missCount(t)
	hitsBefore := hitCount(t)
	histBefore := histogramSampleCount(t, "miss")

	// First call for a brand-new org: no cached entry exists yet -> a miss
	// (createFirstDEK, via currentDEK).
	if _, _, err := c.currentDEK(ctx, db, "org-metrics-miss"); err != nil {
		t.Fatalf("currentDEK: %v", err)
	}

	if got := missCount(t); got != missesBefore+1 {
		t.Fatalf("miss counter: want %v, got %v", missesBefore+1, got)
	}
	if got := hitCount(t); got != hitsBefore {
		t.Fatalf("hit counter must NOT move on a miss: want %v, got %v", hitsBefore, got)
	}
	if got := histogramSampleCount(t, "miss"); got != histBefore+1 {
		t.Fatalf("lookup duration histogram (outcome=miss): want %d samples, got %d", histBefore+1, got)
	}
}

func TestCacheHit_IncrementsHitCounterNotMiss(t *testing.T) {
	ctx := context.Background()
	c := newTestCryptor(t)
	db := newFakeDB()
	c.SetKeyCommitter(db.committer())

	// Warm the cache first (a miss), then call again (must be a hit).
	if _, _, err := c.currentDEK(ctx, db, "org-metrics-hit"); err != nil {
		t.Fatalf("currentDEK (warm-up): %v", err)
	}

	hitsBefore := hitCount(t)
	missesBefore := missCount(t)

	if _, _, err := c.currentDEK(ctx, db, "org-metrics-hit"); err != nil {
		t.Fatalf("currentDEK (should hit): %v", err)
	}

	if got := hitCount(t); got != hitsBefore+1 {
		t.Fatalf("hit counter: want %v, got %v", hitsBefore+1, got)
	}
	if got := missCount(t); got != missesBefore {
		t.Fatalf("miss counter must NOT move on a hit: want %v, got %v", missesBefore, got)
	}
}

func TestDekForVersion_HitAndMissBothRecorded(t *testing.T) {
	ctx := context.Background()
	c := newTestCryptor(t)
	db := newFakeDB()
	c.SetKeyCommitter(db.committer())

	// Create the org's key via currentDEK first (also exercises dekForVersion
	// indirectly? No — currentDEK populates c.byVer itself via store(), so
	// call dekForVersion directly for both a miss (different process-local
	// cache, forced by purging) and a hit.
	_, version, err := c.currentDEK(ctx, db, "org-metrics-byver")
	if err != nil {
		t.Fatalf("currentDEK: %v", err)
	}
	c.PurgeOrgDEKs("org-metrics-byver") // forces the next dekForVersion call to miss

	missesBefore := missCount(t)
	if _, err := c.dekForVersion(ctx, db, "org-metrics-byver", version); err != nil {
		t.Fatalf("dekForVersion (miss): %v", err)
	}
	if got := missCount(t); got != missesBefore+1 {
		t.Fatalf("dekForVersion miss: want %v, got %v", missesBefore+1, got)
	}

	hitsBefore := hitCount(t)
	if _, err := c.dekForVersion(ctx, db, "org-metrics-byver", version); err != nil {
		t.Fatalf("dekForVersion (hit): %v", err)
	}
	if got := hitCount(t); got != hitsBefore+1 {
		t.Fatalf("dekForVersion hit: want %v, got %v", hitsBefore+1, got)
	}
}

// TestInstrumentationDoesNotAlterReturnedDEK proves the metrics wrapper is
// transparent: the same org/version always resolves to byte-identical DEKs
// whether the call was a hit or a miss, and whether or not the metrics
// package's init() has already registered its collectors (it always has, by
// the time any test runs, but the assertion is about VALUE equality, not
// about registration order).
func TestInstrumentationDoesNotAlterReturnedDEK(t *testing.T) {
	ctx := context.Background()
	c := newTestCryptor(t)
	db := newFakeDB()
	c.SetKeyCommitter(db.committer())

	dekMiss, version, err := c.currentDEK(ctx, db, "org-metrics-identity")
	if err != nil {
		t.Fatalf("currentDEK (miss): %v", err)
	}
	dekHit, versionHit, err := c.currentDEK(ctx, db, "org-metrics-identity")
	if err != nil {
		t.Fatalf("currentDEK (hit): %v", err)
	}
	if version != versionHit {
		t.Fatalf("version changed between miss and hit: %d vs %d", version, versionHit)
	}
	if string(dekMiss) != string(dekHit) {
		t.Fatalf("DEK bytes differ between miss and hit path — instrumentation must not alter the returned key")
	}
}

// TestFailClosedBehaviorPreservedUnderInstrumentation re-runs one of
// crypto_test.go's own fail-closed assertions, confirming the metrics
// wrapper does not swallow or alter the error, and still records a
// (failed) miss observation rather than silently skipping it.
func TestFailClosedBehaviorPreservedUnderInstrumentation(t *testing.T) {
	ctx := context.Background()
	c := newTestCryptor(t)
	db := newFakeDB()

	missesBefore := missCount(t)
	_, err := c.dekForVersion(ctx, db, "org-never-existed", 1)
	if err == nil {
		t.Fatal("expected a fail-closed error for a version that was never written")
	}
	if got := missCount(t); got != missesBefore+1 {
		t.Fatalf("a failed lookup must still count as a miss: want %v, got %v", missesBefore+1, got)
	}
}

// TestRotateAndInvalidateStillWorkUnderInstrumentation is a focused
// regression check that RotateDEK/InvalidateCurrentDEK/PurgeOrgDEKs —
// none of which this phase modified — are unaffected by the new metrics
// calls in currentDEK/dekForVersion.
func TestRotateAndInvalidateStillWorkUnderInstrumentation(t *testing.T) {
	ctx := context.Background()
	c := newTestCryptor(t)
	db := newFakeDB()
	c.SetKeyCommitter(db.committer())

	dekV1, v1, err := c.currentDEK(ctx, db, "org-rotate-metrics")
	if err != nil {
		t.Fatalf("currentDEK: %v", err)
	}

	oldV, newV, err := c.RotateDEK(ctx, db, "org-rotate-metrics")
	if err != nil {
		t.Fatalf("RotateDEK: %v", err)
	}
	if oldV != v1 || newV != v1+1 {
		t.Fatalf("unexpected rotation versions: old=%d new=%d (expected old=%d new=%d)", oldV, newV, v1, v1+1)
	}
	c.InvalidateCurrentDEK("org-rotate-metrics")

	dekV2, v2, err := c.currentDEK(ctx, db, "org-rotate-metrics")
	if err != nil {
		t.Fatalf("currentDEK after rotation: %v", err)
	}
	if v2 != newV {
		t.Fatalf("current DEK version after rotation+invalidate: want %d, got %d", newV, v2)
	}
	if string(dekV1) == string(dekV2) {
		t.Fatal("rotation should produce a different DEK, not reuse the old one")
	}

	// The old version must still resolve (lazy rotation: old ciphertext
	// stays readable) and must differ in no way from before instrumentation.
	oldDEK, err := c.dekForVersion(ctx, db, "org-rotate-metrics", v1)
	if err != nil {
		t.Fatalf("dekForVersion for the retired version: %v", err)
	}
	if string(oldDEK) != string(dekV1) {
		t.Fatal("retired-version DEK changed after rotation — should be byte-identical to before")
	}
}
