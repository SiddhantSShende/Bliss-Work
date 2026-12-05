"""snapshot_rules: when may an AEIV snapshot create or extend BlissWork access? Pure, no database."""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

import pytest

from app.billing import snapshot_rules as sr

NOW = datetime(2026, 12, 4, tzinfo=timezone.utc)
iso = lambda d: d.isoformat().replace("+00:00", "Z")  # noqa: E731


def snap(**kw) -> dict:
    d = {"aeiv_subscription_id": "sub_1", "version": 1, "status": "active", "grants_access": True, "plan_type": "monthly",
         "sku": "BLISS_SEAT_MONTHLY", "quantity": 10, "currency": "USD", "amount_minor": 3540,
         "period_start": iso(NOW), "period_end": iso(NOW + timedelta(days=30)),
         "payment": {"reference": "pay_1", "amount_minor": 3540, "currency": "USD"}}
    d.update(kw)
    return {k: v for k, v in d.items() if v is not ...}


def check(data, etype="subscription.activated", **kw):
    args = dict(stored_subscription_id=None, stored_verified=False, stored_period_end=None)
    args.update(kw)
    return sr.check(etype, data, **args)


def test_a_paid_active_snapshot_with_evidence_is_entitled():
    v = check(snap())
    assert v.valid and v.entitled and v.evidence.reference == "pay_1" and v.quantity == 10 and v.plan_type == "monthly"
    assert v.amount_minor == 3540 and v.currency == "USD"


@pytest.mark.parametrize("status", sorted(sr.UNPAID_STATUSES))
def test_unpaid_pending_failed_incomplete_never_entitle_even_with_a_future_period_and_a_reference(status):
    v = check(snap(status=status, grants_access=False))
    assert v.valid and not v.entitled
    # ...and AEIV claiming access for such a status is a contradiction, refused outright
    c = check(snap(status=status, grants_access=True))
    assert not c.valid and "contradictory" in c.reason


def test_grants_access_alone_is_not_enough():
    assert not check(snap(payment=...)).entitled                       # no payment evidence
    assert not check(snap(payment={"reference": "  "})).valid           # a blank reference is malformed, not evidence
    assert not check(snap(grants_access=False)).entitled                # AEIV does not attest access
    assert not check(snap(status="past_due")).entitled                  # a failing renewal never creates access
    assert not check(snap(status="expired")).entitled


def test_the_operator_may_opt_out_of_the_evidence_requirement():
    assert check(snap(payment=...), require_evidence=False).entitled


def test_a_cancelled_subscription_with_evidence_keeps_the_time_it_paid_for():
    assert check(snap(status="cancelled")).entitled


@pytest.mark.parametrize("bad", [
    {"status": "weird"}, {"status": ...}, {"grants_access": "yes"}, {"grants_access": ...}, {"plan_type": "trial"},
    {"plan_type": "weekly"}, {"quantity": 0}, {"quantity": -3}, {"quantity": 10_001}, {"quantity": "10"},
    {"quantity": True}, {"quantity": 2.5}, {"quantity": ...}, {"version": 0}, {"version": "1"},
    {"period_start": "yesterday"}, {"period_end": ...},
    {"period_end": iso(NOW - timedelta(days=1))},                       # ends before it starts
    {"period_end": iso(NOW + timedelta(days=3))},                       # 3 days is not a month
    {"period_end": iso(NOW + timedelta(days=400))},                     # nor is 400 days
    {"sku": "BLISS_SEAT_ANNUAL"},                                       # SKU says annual, plan says monthly
    {"sku": "SOMETHING_ELSE"}, {"currency": "usd"}, {"currency": "DOLLARS"}, {"amount_minor": -1}, {"amount_minor": "35"},
    {"payment": "pay_1"}, {"payment": {"amount_minor": 1}},
    {"payment": {"reference": "pay_1", "currency": "EUR"}},             # payment currency != subscription currency
    {"payment": {"reference": "pay_1", "amount_minor": 1}},             # payment amount != subscription amount
    {"aeiv_subscription_id": ""}, {"aeiv_subscription_id": ...}, {"aeiv_subscription_id": 7},
])
def test_an_inconsistent_snapshot_is_refused_and_says_why(bad):
    v = check(snap(**bad))
    assert not v.valid and v.reason and not v.entitled


def test_annual_needs_an_annual_length_period():
    ok = snap(plan_type="annual", sku="BLISS_SEAT_ANNUAL", period_end=iso(NOW + timedelta(days=365)))
    assert check(ok).entitled
    assert not check(snap(plan_type="annual", sku="BLISS_SEAT_ANNUAL")).valid     # a 30-day annual period


def test_a_deleted_event_only_needs_its_identity_and_never_entitles():
    v = check({"aeiv_subscription_id": "sub_1", "version": 3}, "subscription.deleted")
    assert v.valid and not v.entitled and v.status == "deleted"
    assert not check({"version": 3}, "subscription.deleted").valid


# ── a subscription whose payment is already verified ────────────────────────────────────────────────────

def verified(data, **kw):
    return check(data, "subscription.updated", stored_subscription_id="sub_1", stored_verified=True,
                 stored_period_end=NOW + timedelta(days=30), stored_period_start=NOW, **kw)


def test_state_changes_of_a_verified_subscription_apply_without_new_evidence():
    for st in ("past_due", "halted", "cancelled", "expired"):
        v = verified(snap(status=st, payment=..., period_end=iso(NOW + timedelta(days=30))))
        assert v.valid and not v.entitled


def test_a_verified_subscription_cannot_be_given_more_time_without_fresh_evidence():
    later = iso(NOW + timedelta(days=60))
    assert not verified(snap(payment=..., period_start=iso(NOW + timedelta(days=30)), period_end=later)).valid
    assert not verified(snap(status="past_due", period_start=iso(NOW + timedelta(days=30)), period_end=later)).valid
    renewed = verified(snap(period_start=iso(NOW + timedelta(days=30)), period_end=later,
                            payment={"reference": "pay_2", "amount_minor": 3540, "currency": "USD"}))
    assert renewed.valid and renewed.entitled and renewed.evidence.reference == "pay_2"


def test_a_different_subscription_id_must_be_verified_afresh():
    v = check(snap(aeiv_subscription_id="sub_2", payment=...), "subscription.updated",
              stored_subscription_id="sub_1", stored_verified=True, stored_period_end=NOW + timedelta(days=30))
    assert v.valid and not v.entitled


def test_parse_dt_accepts_z_and_naive_and_rejects_garbage():
    assert sr.parse_dt("2026-12-04T00:00:00Z") == NOW and sr.parse_dt("2026-12-04T00:00:00") == NOW
    assert sr.parse_dt("") is None and sr.parse_dt(None) is None and sr.parse_dt("nope") is None and sr.parse_dt(5) is None
