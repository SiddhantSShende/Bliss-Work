//! Prometheus metrics of the donation flow (`app/donation_metrics.py`). Labels are never donor- or
//! donation-specific: ids belong in logs, not in metric series. Names and help texts are the legacy ones, so the
//! alert rules (`infra/observability/prometheus/rules/donations.yml`) keep working unchanged.
//!
//! The three label-free counters exist at 0 from startup ([`init`]), like `prometheus_client`'s; the labelled
//! `billing_donation_snapshots_total` has no series until its first increment (also like `prometheus_client`).
//! Not ported: `prometheus_client`'s `*_created` timestamp series (no rule reads them).

use metrics::{counter, describe_counter};

pub const SNAPSHOT_MISMATCH: &str = "billing_donation_snapshot_mismatch_total";
pub const SNAPSHOTS: &str = "billing_donation_snapshots_total";
pub const RATE_LIMITED: &str = "billing_donation_rate_limited_total";
pub const IN_PROGRESS_REFUSED: &str = "billing_donation_in_progress_refused_total";

/// Describe the metrics and create the label-free ones at 0. Call after the recorder is installed.
pub fn init() {
    describe_counter!(
        SNAPSHOT_MISMATCH,
        "AEIV state refused because its amount, organisation, user or order disagreed with what billing-svc \
         stored, or a refund total would have decreased. Money or a state nobody can explain: a person must \
         look (grep aeiv_donation_snapshot_mismatch)."
    );
    describe_counter!(
        SNAPSHOTS,
        "AEIV donation snapshots handled, by outcome (applied, unchanged, stale, mismatch, orphaned, invalid) \
         and trigger (event, pull)."
    );
    describe_counter!(
        RATE_LIMITED,
        "Donation creations refused because the user exceeded DONATION_MAX_PER_HOUR."
    );
    describe_counter!(
        IN_PROGRESS_REFUSED,
        "Donation creations refused because the user already has an open (pending) donation."
    );
    for name in [SNAPSHOT_MISMATCH, RATE_LIMITED, IN_PROGRESS_REFUSED] {
        counter!(name).increment(0);
    }
}

pub fn snapshot_mismatch() {
    counter!(SNAPSHOT_MISMATCH).increment(1);
}

pub fn snapshot(outcome: &'static str, trigger: &'static str) {
    counter!(SNAPSHOTS, "outcome" => outcome, "trigger" => trigger).increment(1);
}

pub fn rate_limited() {
    counter!(RATE_LIMITED).increment(1);
}

pub fn in_progress_refused() {
    counter!(IN_PROGRESS_REFUSED).increment(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use metrics_exporter_prometheus::PrometheusBuilder;

    fn render(f: impl FnOnce()) -> String {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, f);
        handle.render()
    }

    #[test]
    fn label_free_counters_start_at_zero_and_the_labelled_one_has_no_series() {
        let text = render(init);
        for name in [SNAPSHOT_MISMATCH, RATE_LIMITED, IN_PROGRESS_REFUSED] {
            assert!(text.contains(&format!("{name} 0")), "{name}: {text}");
        }
        assert!(!text.contains(&format!("{SNAPSHOTS}{{")), "{text}");
    }

    #[test]
    fn increments_use_the_legacy_names_and_labels() {
        let text = render(|| {
            snapshot_mismatch();
            snapshot("applied", "event");
            snapshot("applied", "event");
            snapshot("stale", "pull");
            rate_limited();
            in_progress_refused();
        });
        assert!(text.contains("billing_donation_snapshot_mismatch_total 1"));
        assert!(
            text.contains(
                r#"billing_donation_snapshots_total{outcome="applied",trigger="event"} 2"#
            )
        );
        assert!(
            text.contains(r#"billing_donation_snapshots_total{outcome="stale",trigger="pull"} 1"#)
        );
        assert!(text.contains("billing_donation_rate_limited_total 1"));
        assert!(text.contains("billing_donation_in_progress_refused_total 1"));
    }
}
