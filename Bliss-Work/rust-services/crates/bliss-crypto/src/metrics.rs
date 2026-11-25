//! DEK-cache metrics, same names and single `outcome` label as the Python and Go
//! services (`dek_cache_hits_total`, `dek_cache_misses_total`,
//! `dek_cache_lookup_duration_seconds{outcome}`). No org/user/version label: org ids
//! are unbounded. They go through the `metrics` facade; histogram buckets belong to
//! the exporter (bliss-observability) and must be configured as
//! `.0001 .00025 .0005 .001 .0025 .005 .01 .025 .05 .1 .25 .5 1 2.5 5 10` seconds.

use std::time::Instant;

pub const HITS: &str = "dek_cache_hits_total";
pub const MISSES: &str = "dek_cache_misses_total";
pub const DURATION: &str = "dek_cache_lookup_duration_seconds";
pub const DURATION_BUCKETS: [f64; 16] = [
    0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5,
    5.0, 10.0,
];

/// Register help text with the installed recorder (call once at startup).
pub fn describe() {
    metrics::describe_counter!(
        HITS,
        "DEK cache lookups resolved from the in-process cache, with no org_keys read or KEK unwrap."
    );
    metrics::describe_counter!(
        MISSES,
        "DEK cache lookups that required an org_keys read and a KEK unwrap."
    );
    metrics::describe_histogram!(
        DURATION,
        metrics::Unit::Seconds,
        "Time spent resolving one DEK, from entry to a usable key. outcome=hit: map lookup only. outcome=miss: includes the org_keys read and KEK unwrap."
    );
}

pub(crate) fn record_lookup(hit: bool, start: Instant) {
    let outcome = if hit { "hit" } else { "miss" };
    metrics::counter!(if hit { HITS } else { MISSES }).increment(1);
    metrics::histogram!(DURATION, "outcome" => outcome).record(start.elapsed().as_secs_f64());
}

/// Records a MISS when dropped - including when a `?` returns early - so the duration
/// of a failed miss is not silently excluded (the Python `finally`).
pub(crate) struct MissGuard(pub Instant);

impl Drop for MissGuard {
    fn drop(&mut self) {
        record_lookup(false, self.0);
    }
}
