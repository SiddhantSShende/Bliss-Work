"""The pure resolver for a subscription AEIV reports deleted (approved lifecycle).

AEIV's deletion is recorded, but BlissWork's stored paid period governs access: no immediate suspension, no changed
grace rules. After the period ends the normal clock applies: 2 days of access, suspension, deletion at day 7."""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

from app.billing.state_machine import Facts, Policy, Status, resolve

NOW = datetime(2026, 12, 4, 12, 0, tzinfo=timezone.utc)
P = Policy()


def paid(**kw):
    base = dict(trial_ends_at=NOW - timedelta(days=30), aeiv_subscription_id="sub_A", aeiv_status="deleted",
                period_end=NOW + timedelta(days=20), verified_payment=True, aeiv_grants_access=False)
    return Facts(**{**base, **kw})


def test_a_deleted_subscription_keeps_its_stored_paid_period():
    r = resolve(paid(), NOW, P)
    assert r.access and r.status == Status.ACTIVE            # not PAST_DUE, not suspended: AEIV deletion is not a payment failure


def test_after_the_period_the_normal_grace_clock_applies_to_a_deleted_subscription():
    end = NOW - timedelta(hours=1)
    f = paid(period_end=end)
    assert resolve(f, NOW, P).status == Status.CANCELLED and resolve(f, NOW, P).access          # grace day 1: access
    assert resolve(f, end + timedelta(days=2) - timedelta(seconds=1), P).access            # last second of day 2
    assert resolve(f, end + timedelta(days=2), P).status == Status.SUSPENDED                      # day 3 starts: suspended
    assert not resolve(f, end + timedelta(days=5), P).access
    r7 = resolve(f, end + timedelta(days=7), P)
    assert r7.status == Status.DELETION_PENDING and r7.delete_at == end + timedelta(days=7)


def test_a_deleted_subscription_never_creates_access_without_verified_payment():
    f = paid(verified_payment=False, trial_ends_at=NOW - timedelta(days=60), period_end=NOW + timedelta(days=300))
    assert not resolve(f, NOW, P).access


def test_a_failing_payment_is_still_past_due_and_a_deleted_one_is_not():
    assert resolve(paid(aeiv_status="past_due"), NOW, P).status == Status.PAST_DUE
    assert resolve(paid(aeiv_status="deleted"), NOW, P).status == Status.ACTIVE
