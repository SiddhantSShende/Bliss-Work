"""snapshot_rules for a seat purchase (`change_payment` on subscription.updated): shape and the rules that need no stored
BlissWork state beyond the verified subscription's period / plan / renewal date. Pure, no database. The rules that need the
database (the checkout request, reused references, the ledger) are in tests/integration/test_aeiv_seat_purchase.py."""
from __future__ import annotations

import json
from datetime import datetime, timedelta, timezone
from pathlib import Path

import pytest

from app.billing import snapshot_rules as sr

START = datetime(2026, 12, 1, 9, tzinfo=timezone.utc)   # = the golden vector's period_start (END = +30 days = its period_end)
END = START + timedelta(days=30)
RID = "a" * 32
OP = "chg_01HZX3K9N6P7Q8R9S0T1V2W3X4"
ORD = "ord_01HZX3K9N6P7Q8R9S0T1V2W3X5"
VECTORS = json.loads((Path(__file__).parent / "fixtures" / "aeiv_seat_contract_vectors.json").read_text())
iso = lambda d: d.isoformat().replace("+00:00", "Z")  # noqa: E731


def cp(**kw) -> dict:
    d = {"reference": "pay_SEATS1", "status": "captured", "amount_minor": 1770, "currency": "USD",
         "checkout_request_id": RID, "operation_id": OP, "checkout_reference": ORD, "paid_at": "2026-12-10T09:15:00.000Z",
         "previous_quantity": 10, "additional_qty": 5, "new_quantity": 15, "invoice_number": "INV-9",
         "period_start": iso(START), "period_end": iso(END)}
    d.update(kw)
    return {k: v for k, v in d.items() if v is not ...}


def snap(change=..., **kw) -> dict:
    d = {"aeiv_subscription_id": "sub_1", "version": 2, "status": "active", "grants_access": True, "plan_type": "monthly",
         "sku": "BLISS_SEAT_MONTHLY", "quantity": 15, "currency": "USD", "amount_minor": 5310,
         "period_start": iso(START), "period_end": iso(END), "next_billing_date": iso(END),
         "change_payment": cp() if change is ... else change}
    d.update(kw)
    return {k: v for k, v in d.items() if v is not ...}


def check(data, etype="subscription.updated", **kw):
    args = dict(stored_subscription_id="sub_1", stored_verified=True, stored_period_end=END, stored_period_start=START,
                stored_plan_type="monthly", stored_next_billing_date=END)
    args.update(kw)
    return sr.check(etype, data, **args)


def test_a_well_formed_seat_purchase_is_valid_but_grants_no_time():
    v = check(snap())
    assert v.valid, v.reason
    assert v.entitled is False                       # never creates or extends access
    cpe = v.change_payment
    assert (cpe.reference, cpe.amount_minor, cpe.currency, cpe.checkout_request_id) == ("pay_SEATS1", 1770, "USD", RID)
    assert (cpe.additional_qty, cpe.previous_quantity, cpe.new_quantity, cpe.invoice_number) == (5, 10, 15, "INV-9")
    assert (cpe.operation_id, cpe.checkout_reference, cpe.paid_at.isoformat()) == (OP, ORD, "2026-12-10T09:15:00+00:00")
    assert v.period_end == END and v.quantity == 15


def test_a_snapshot_without_change_payment_is_unaffected():
    v = check(snap(change=None, quantity=10, payment=...))
    assert v.valid and v.change_payment is None


@pytest.mark.parametrize("bad,why", [
    (cp(reference="order_123"), "Razorpay payment id"),
    (cp(reference="pay_has space"), "Razorpay payment id"),
    (cp(reference=...), "Razorpay payment id"),
    (cp(status="authorized"), "captured"),
    (cp(status="created"), "captured"),
    (cp(status=...), "captured"),
    (cp(amount_minor=0), "amount_minor"),
    (cp(amount_minor=-5), "amount_minor"),
    (cp(amount_minor="1770"), "amount_minor"),
    (cp(amount_minor=True), "amount_minor"),
    (cp(amount_minor=...), "amount_minor"),
    (cp(currency="usd"), "currency"),
    (cp(currency="US"), "currency"),
    (cp(currency=...), "currency"),
    (cp(checkout_request_id=...), "checkout_request_id"),
    (cp(checkout_request_id="not-a-request-id"), "checkout_request_id"),
    (cp(additional_qty=0), "additional_qty"),
    (cp(additional_qty=-1), "additional_qty"),
    (cp(additional_qty="5"), "additional_qty"),
    (cp(additional_qty=...), "additional_qty"),
    (cp(additional_qty=...) | {"seats_added": 5}, "additional_qty"),            # the old spelling is not an alias
    (cp(new_quantity=...), "new_quantity"),
    (cp(previous_quantity=10, additional_qty=4), "previous_quantity + additional_qty"),
    (cp(previous_quantity=0), "previous_quantity"),
    (cp(previous_quantity=...), "previous_quantity"),                            # required, no longer inferred
    (cp(previous_quantity=None), "previous_quantity"),
    (cp(operation_id=...), "operation_id"),
    (cp(operation_id="pay_SEATS1"), "operation_id"),
    (cp(operation_id="chg_lowercase0000000000000000"), "operation_id"),
    (cp(checkout_reference=...), "checkout_reference"),
    (cp(checkout_reference=OP), "checkout_reference"),
    (cp(paid_at=...), "paid_at"),
    (cp(paid_at="yesterday"), "paid_at"),
    (cp(paid_at="2026-12-10T09:15:00+05:30"), "paid_at"),
    (cp(invoice_number=17), "invoice_number"),
    (cp(period_start=...), "period_start/period_end"),
    (cp(period_end=...), "period_start/period_end"),
    (cp(period_start="yesterday"), "period_start/period_end"),
    (cp(period_start=iso(END), period_end=iso(START)), "increasing pair"),
    (cp(period_end=None), "period_start/period_end"),
    ("pay_SEATS1", "must be an object"),
    ([cp()], "must be an object"),
])
def test_malformed_change_payment_is_an_invalid_snapshot(bad, why):
    v = check(snap(change=bad))
    assert not v.valid and why in v.reason


def test_the_change_payment_must_name_the_period_of_the_snapshot_it_rides_on():
    later = START + timedelta(days=30)
    # a late / deferred emission that attaches the NEXT period to the purchase is refused, whichever of the two moved
    assert "different billing period" in check(snap(change=cp(period_start=iso(later), period_end=iso(later + timedelta(days=30))))).reason
    assert "different billing period" in check(snap(change=cp(period_end=iso(END + timedelta(days=1))))).reason
    assert check(snap()).valid


def test_the_snapshot_quantity_must_be_the_confirmed_total():
    v = check(snap(quantity=16))
    assert not v.valid and "new_quantity differs" in v.reason


def test_the_payment_currency_must_be_the_subscription_currency():
    assert "currency differs" in check(snap(change=cp(currency="EUR"))).reason
    assert "currency differs" in check(snap(currency=...)).reason      # a snapshot with no currency cannot vouch for it


@pytest.mark.parametrize("etype", ["subscription.activated", "subscription.renewed", "subscription.cancelled", "subscription.reactivated"])
def test_change_payment_is_only_valid_on_subscription_updated(etype):
    v = check(snap(), etype=etype)
    assert not v.valid and "only valid on subscription.updated" in v.reason


def test_payment_and_change_payment_never_arrive_together():
    v = check(snap(payment={"reference": "pay_OTHER", "amount_minor": 5310, "currency": "USD"}))
    assert not v.valid and "never both" in v.reason


def test_a_seat_purchase_needs_a_subscription_whose_payment_is_already_verified():
    assert "no verified payment" in check(snap(), stored_verified=False).reason
    assert "no verified payment" in check(snap(), stored_subscription_id=None).reason
    assert "no verified payment" in check(snap(), stored_subscription_id="sub_OTHER").reason


@pytest.mark.parametrize("kw", [{"status": "past_due", "grants_access": False}, {"status": "cancelled"}, {"grants_access": False},
                                {"status": "pending", "grants_access": False}])
def test_a_seat_purchase_needs_an_active_access_granting_snapshot(kw):
    assert not check(snap(**kw)).valid


def test_a_seat_purchase_cannot_move_the_paid_period():
    later = START + timedelta(days=30)
    v = check(snap(period_start=iso(later), period_end=iso(later + timedelta(days=30)), next_billing_date=iso(later + timedelta(days=30))))
    assert not v.valid and "cannot move the paid period" in v.reason


def test_a_seat_purchase_cannot_change_the_plan():
    v = check(snap(plan_type="annual", sku="BLISS_SEAT_ANNUAL", period_end=iso(START + timedelta(days=365)),
                   next_billing_date=iso(START + timedelta(days=365))))
    assert not v.valid and "cannot change the plan" in v.reason


def test_a_seat_purchase_cannot_change_the_stored_plan_label():
    v = check(snap(), stored_plan_type="annual")
    assert not v.valid and "cannot change the plan" in v.reason


@pytest.mark.parametrize("nb", [iso(END + timedelta(days=1)), None])
def test_a_seat_purchase_cannot_move_the_renewal_date(nb):
    v = check(snap(next_billing_date=nb))
    assert not v.valid and "renewal date" in v.reason


def test_a_bare_quantity_increase_carries_no_evidence():
    v = check(snap(change=None))
    assert v.valid and v.change_payment is None and v.quantity == 15      # the receiver, not this layer, refuses it


def test_a_missing_invoice_number_is_allowed_and_extra_fields_are_ignored():
    v = check(snap(change=cp(invoice_number=None, receipt_url="https://x", tax_minor=12)))
    assert v.valid and v.change_payment.invoice_number is None


# ── the shared golden vectors (tests/fixtures/aeiv_seat_contract_vectors.json) ─────────────────────────────

def test_the_golden_change_payment_is_valid_and_its_key_sets_are_exactly_the_contract():
    golden = VECTORS["change_payment"]
    assert set(golden["valid"]) == set(golden["required_keys"]) | set(golden["optional_keys"])
    v = check(snap(change=golden["valid"], quantity=13, amount_minor=4602))
    assert v.valid, v.reason
    cpe = v.change_payment
    assert (cpe.previous_quantity, cpe.additional_qty, cpe.new_quantity) == (10, 3, 13)


@pytest.mark.parametrize("key", VECTORS["change_payment"]["required_keys"])
def test_every_required_golden_field_is_really_required(key):
    bad = {k: v for k, v in VECTORS["change_payment"]["valid"].items() if k != key}
    assert not check(snap(change=bad, quantity=13)).valid
