"""Prometheus metrics for the donation flow (exported on /metrics; alert rules in
infra/observability/prometheus/rules/donations.yml). Labels are never donor- or
donation-specific: ids belong in logs, not in metric series.

Reconciliation itself runs in auth-svc's billing-sync job and is reported there
(`blisswork_billing_sync_donations_*`); these are what billing-svc can see."""
from prometheus_client import Counter

SNAPSHOT_MISMATCH = Counter(
    "billing_donation_snapshot_mismatch_total",
    "AEIV state refused because its amount, organisation, user or order disagreed with what "
    "billing-svc stored, or a refund total would have decreased. Money or a state nobody can explain: "
    "a person must look (grep aeiv_donation_snapshot_mismatch).",
)
SNAPSHOTS = Counter(
    "billing_donation_snapshots_total",
    "AEIV donation snapshots handled, by outcome (applied, unchanged, stale, mismatch, orphaned, invalid) "
    "and trigger (event, pull).",
    ["outcome", "trigger"],
)
RATE_LIMITED = Counter(
    "billing_donation_rate_limited_total",
    "Donation creations refused because the user exceeded DONATION_MAX_PER_HOUR.",
)
IN_PROGRESS_REFUSED = Counter(
    "billing_donation_in_progress_refused_total",
    "Donation creations refused because the user already has an open (pending) donation.",
)
