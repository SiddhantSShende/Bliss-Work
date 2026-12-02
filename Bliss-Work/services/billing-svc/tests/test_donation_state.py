"""Pure donation state machine: transitions and the provider -> state derivation (no DB, no network)."""
from __future__ import annotations

import pytest

ds = pytest.importorskip("app.donation_state", reason="billing-svc deps not installed")
P = ds.PaymentView


def pay(status="captured", amount=500, cur="USD", pid="pay_A1", order="order_A1", created=1, **kw):
    return P(id=pid, status=status, amount=amount, currency=cur, order_id=order, created_at=created, **kw)


def derive(payments, refunds=(), disputes=(), amount=500, refunded=0):
    return ds.derive_target(amount_minor=amount, currency="USD", payments=list(payments), refunds=list(refunds),
                            disputes=list(disputes), current_refunded_minor=refunded)


def test_every_documented_transition_is_allowed_and_nothing_else():
    ok = [("pending", "processing"), ("processing", "completed"), ("processing", "failed"), ("pending", "cancelled"),
          ("completed", "partially_refunded"), ("completed", "refunded"), ("completed", "disputed")]
    for a, b in ok:
        assert ds.can_transition(a, b), (a, b)
    for bad in [("refunded", "completed"), ("refunded", "processing"), ("completed", "pending"), ("completed", "failed"),
                ("completed", "cancelled"), ("partially_refunded", "completed"), ("processing", "pending")]:
        assert not ds.can_transition(*bad), bad
    assert ds.ALLOWED[ds.REFUNDED] == frozenset()
    assert set(ds.ALLOWED) == ds.ALL_STATUSES


def test_captured_exact_amount_is_completed():
    t = derive([pay()])
    assert (t.status, t.payment_id, t.refunded_minor, t.anomaly) == ("completed", "pay_A1", 0, None)


@pytest.mark.parametrize("amount,cur", [(499, "USD"), (501, "USD"), (500, "INR"), (50000, "INR")])
def test_captured_with_a_different_amount_or_currency_never_settles(amount, cur):
    t = derive([pay(amount=amount, cur=cur)])
    assert t.status is None and t.anomaly.startswith("captured_amount_mismatch")


def test_authorised_only_is_processing_and_never_completed():
    assert derive([pay(status="authorized")]).status == "processing"


def test_only_failed_attempts_is_failed_with_a_short_reason():
    t = derive([pay(status="failed", error_code="BAD", error_description="x" * 500)])
    assert t.status == "failed" and len(t.failure_reason) == 200


def test_a_retry_in_flight_beats_an_earlier_failure():
    assert derive([pay(status="failed", pid="pay_1", created=1), pay(status="created", pid="pay_2", created=2)]).status == "processing"


def test_no_payments_decides_nothing():
    assert derive([]).status is None


def test_refund_status_matters_only_processed_counts():
    pending = ds.RefundView("rfnd_1", "pay_A1", 500, "pending")
    assert derive([pay()], [pending]).status == "completed"
    done = ds.RefundView("rfnd_1", "pay_A1", 200, "processed")
    t = derive([pay()], [done])
    assert (t.status, t.refunded_minor) == ("partially_refunded", 200)
    full = ds.RefundView("rfnd_2", "pay_A1", 500, "processed")
    assert derive([pay(status="refunded")], [full]).status == "refunded"
    assert derive([pay(status="refunded")], []).status == "refunded", "Razorpay itself says fully refunded"


def test_a_refund_total_never_decreases_and_is_flagged():
    t = derive([pay()], [], refunded=300)
    assert t.refunded_minor == 300 and t.anomaly == "refund_total_decreased"


def test_duplicate_capture_picks_the_oldest_and_flags():
    t = derive([pay(pid="pay_2", created=2), pay(pid="pay_1", created=1)])
    assert t.payment_id == "pay_1" and t.anomaly == "duplicate_capture:2"


def test_dispute_states():
    d = lambda s: ds.DisputeView("disp_1", "pay_A1", ds.summarise_dispute_status(s), s)
    assert derive([pay()], disputes=[d("open")]).status == "disputed"
    assert derive([pay()], disputes=[d("under_review")]).status == "disputed"
    t = derive([pay()], disputes=[d("won")])
    assert (t.status, t.dispute_status) == ("completed", "won")
    t = derive([pay()], disputes=[d("lost")])
    assert (t.status, t.refunded_minor, t.dispute_status) == ("refunded", 500, "lost")
    assert ds.summarise_dispute_status("something_new") == "open", "unknown words are treated as needing a person"
    assert derive([pay()], disputes=[ds.DisputeView("disp_9", "pay_OTHER", "open")]).status == "completed"


def test_disputed_with_prior_partial_refund_returns_to_partially_refunded_when_won():
    r = ds.RefundView("rfnd_1", "pay_A1", 100, "processed")
    d = ds.DisputeView("disp_1", "pay_A1", "won")
    assert derive([pay()], [r], [d]).status == "partially_refunded"
