"""Pure rules of the approved lifecycle: BlissWork-calculated expiry and what counts as payment evidence."""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

import pytest

from app.billing import snapshot_rules as sr

U = lambda *a: datetime(*a, tzinfo=timezone.utc)  # noqa: E731


@pytest.mark.parametrize("start,plan,expected", [
    (U(2026, 6, 1, 12), "monthly", U(2026, 7, 1, 12)),
    (U(2026, 1, 31, 9), "monthly", U(2026, 2, 28, 9)),          # clamped to the last day of a shorter month
    (U(2028, 1, 31, 9), "monthly", U(2028, 2, 29, 9)),          # leap year
    (U(2026, 12, 15, 0), "monthly", U(2027, 1, 15, 0)),          # year rollover
    (U(2026, 6, 1, 12), "annual", U(2027, 6, 1, 12)),
    (U(2028, 2, 29, 12), "annual", U(2029, 2, 28, 12)),          # leap day + one year
])
def test_the_expiry_is_start_plus_one_calendar_month_or_year(start, plan, expected):
    assert sr.add_interval(start, plan) == expected


def snap(**kw):
    s0 = U(2026, 6, 1, 12)
    d = {"organization_ref": "o", "aeiv_customer_id": "c", "aeiv_subscription_id": "sub_A", "status": "active", "grants_access": True,
         "plan_type": "monthly", "sku": "BLISS_SEAT_MONTHLY", "currency": "USD", "amount_minor": 3540, "quantity": 10,
         "period_start": s0.isoformat(), "period_end": (s0 + timedelta(days=30)).isoformat(), "version": 1,
         "payment": {"reference": "pay_Nf3JYh8TQwK2LzA", "amount_minor": 3540, "currency": "USD"}}
    return d | kw


def check(data, **kw):
    return sr.check("subscription.activated", data, stored_subscription_id=None, stored_verified=False, stored_period_end=None, **kw)


def test_blissworks_own_calculation_is_what_is_stored_not_aeivs_period_end():
    v = check(snap())                                            # AEIV says 30 days; the calendar month is 30 days from 1 June
    assert v.valid and v.entitled and v.period_end == U(2026, 7, 1, 12)
    v = check(snap(period_end=U(2026, 7, 3, 12).isoformat()))   # AEIV off by 2 days: within tolerance, BlissWork still stores ITS date
    assert v.valid and v.period_end == U(2026, 7, 1, 12)


def test_an_aeiv_period_that_disagrees_with_the_calculated_expiry_is_refused():
    v = check(snap(period_end=U(2026, 7, 6, 12).isoformat()))   # 35 days: inside the old range, 5 days from the calculation
    assert not v.valid and "disagrees" in v.reason


@pytest.mark.parametrize("ref", ["order_Nf3JYh8TQwK2LzA", "cs_test_a1b2", "checkout_session_1", "inv_12345", "sub_A", "evt_01J8Z3",
                                 "cust_abc", "rfnd_abc", "pay", "pay_", "PAY_abc", "pay abc", "pay_a-b", "pay_sub_A_1", "pay_a_b", "pay_X_1", "pay_abc_", " ", "", "x" * 300, "pay_" + "a" * 61])
def test_anything_that_is_not_a_razorpay_payment_id_is_not_payment_evidence(ref):
    v = check(snap(payment={"reference": ref, "amount_minor": 3540, "currency": "USD"}))
    assert not v.valid and v.entitled is False


@pytest.mark.parametrize("ref", ["pay_Nf3JYh8TQwK2LzA", "pay_29QQoUBi66xm2f", "pay_X1", "pay_subA1"])
def test_a_razorpay_payment_id_is_accepted(ref):
    v = check(snap(payment={"reference": ref, "amount_minor": 3540, "currency": "USD"}))
    assert v.valid and v.entitled and v.evidence.reference == ref


def test_the_reference_shape_is_configurable_for_when_aeiv_documents_its_own():
    v = check(snap(payment={"reference": "AEIV-PAY-0001", "amount_minor": 3540, "currency": "USD"}), reference_pattern=r"^AEIV-PAY-\d{4}$")
    assert v.valid and v.entitled
