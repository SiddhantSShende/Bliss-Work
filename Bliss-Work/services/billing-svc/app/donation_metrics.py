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

# ---- BlissWork-owned Razorpay donations (app/donation_service.py) ------------------------------------------
ORDERS = Counter("billing_donation_orders_total", "Razorpay USD donation orders, by result (created, reused, failed, recovered).", ["result"])
SYNCS = Counter(
    "billing_donation_syncs_total",
    "Donation states re-derived from Razorpay, by trigger (verify, refresh, event, reconcile, cancel, refund) and outcome "
    "(applied, unchanged, refused, anomaly, provider_unavailable, not_found).", ["trigger", "outcome"])
ANOMALIES = Counter(
    "billing_donation_anomalies_total",
    "Provider data that disagreed with the stored donation (amount, currency, order, duplicate capture, missing capture): "
    "a person must look (grep donation_anomaly).", ["kind"])
PROVIDER_EVENTS = Counter(
    "billing_donation_provider_events_total",
    "AEIV-forwarded events handled, by outcome (processed, duplicate, ignored, retry, failed).", ["outcome"])
SIGNATURE_REJECTED = Counter("billing_donation_checkout_signature_rejected_total", "Checkout callbacks whose Razorpay signature did not verify.")
REFUNDS = Counter("billing_donation_refunds_total", "Donation refund requests, by result (requested, processed, pending, failed, ambiguous).", ["result"])
RECONCILED = Counter("billing_donation_reconciled_total", "Donations visited by reconciliation, by outcome.", ["outcome"])
