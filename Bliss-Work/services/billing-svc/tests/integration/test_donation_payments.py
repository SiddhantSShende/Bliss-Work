"""BlissWork-owned donation payment lifecycle against a stateful Razorpay stand-in (rzp_fake.py): checkout,
verification, failure, cancellation, receipt, refunds, disputes, isolation. Postgres is real; Razorpay is not,
and the code under test must decide everything from what the stand-in REPORTS (never from the browser)."""
from __future__ import annotations

import asyncio
import json

import httpx
import pytest
from sqlalchemy import text

from . import rzp_fake

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
OTHER_ORG = "22222222-2222-2222-2222-222222222222"
MEMBER = "33333333-3333-3333-3333-333333333333"
OTHER_MEMBER = "44444444-4444-4444-4444-444444444444"
OPERATOR = "55555555-5555-5555-5555-555555555555"
B = "/api/v1/billing"


@pytest.fixture
def rz(monkeypatch):
    return rzp_fake.install(monkeypatch)


def _as(user=MEMBER, org=ORG, roles=None):
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(user_id=user, org_id=org, roles=roles or ["member"], username="Pat")
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


async def _q(sql, **p):
    from app.db import get_engine

    async with get_engine().connect() as conn:
        return (await conn.execute(text(sql), p)).all()


async def _x(sql, **p):
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(text(sql), p)


async def _new(client, amount="5.00", key="k1") -> str:
    r = await client.post(f"{B}/donations", json={"amountUsd": amount}, headers={"Idempotency-Key": key})
    assert r.status_code == 201, r.text
    return r.json()["id"]


async def _checkout(client, did) -> dict:
    r = await client.post(f"{B}/donations/{did}/checkout")
    assert r.status_code == 200, r.text
    return r.json()


async def _verify(client, did, order, pay, sig=None):
    return await client.post(f"{B}/donations/{did}/verify", json={
        "razorpayOrderId": order, "razorpayPaymentId": pay, "razorpaySignature": sig or "0" * 64})


async def _status(did) -> str:
    return (await _q("SELECT status FROM support_donations WHERE id = CAST(:i AS uuid)", i=did))[0].status


async def _paid_donation(client, rz, amount="5.00", key="k1"):
    did = await _new(client, amount, key)
    co = await _checkout(client, did)
    pid = rz.pay(co["orderId"])
    r = await _verify(client, did, co["orderId"], pid, rz.sign(co["orderId"], pid))
    assert r.json()["status"] == "completed", r.text
    return did, co["orderId"], pid


# ---- checkout --------------------------------------------------------------------------------------------

@pytest.mark.asyncio
@pytest.mark.parametrize("amount,minor", [("1", 100), ("5", 500), ("10", 1000), ("25", 2500), ("12.34", 1234), ("1.01", 101)])
async def test_checkout_creates_a_usd_order_for_exactly_the_recorded_amount_in_cents(db_app, rz, amount, minor):
    async with _as() as c:
        did = await _new(c, amount)
        co = await _checkout(c, did)
    order = rz.orders[co["orderId"]]
    assert order["amount"] == minor and order["currency"] == "USD"
    assert order["notes"]["source"] == "blisswork" and order["notes"]["donation_id"] == did
    assert co == {"donationId": did, "orderId": co["orderId"], "keyId": "rzp_test_unit", "amountMinor": minor, "currency": "USD",
                  "name": "BlissWork", "description": "Donation to BlissWork", "prefill": {"name": "Pat"}, "status": "processing"}
    assert rzp_fake.KEY_SECRET not in json.dumps(co)
    assert await _status(did) == "processing"


@pytest.mark.asyncio
async def test_checkout_twice_reuses_the_one_order(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        a, b = await _checkout(c, did), await _checkout(c, did)
    assert a["orderId"] == b["orderId"] and rz.called("create_order") == 1


@pytest.mark.asyncio
async def test_concurrent_checkouts_create_one_order(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        rs = await asyncio.gather(*[c.post(f"{B}/donations/{did}/checkout") for _ in range(6)])
    assert {r.status_code for r in rs} == {200} and len({r.json()["orderId"] for r in rs}) == 1
    assert rz.called("create_order") == 1 and len(rz.orders) == 1


@pytest.mark.asyncio
async def test_an_ambiguous_order_creation_is_recovered_by_receipt_never_duplicated(db_app, rz):
    rz.create_order_times_out_after_creating = True
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
    assert len(rz.orders) == 1 and co["orderId"] in rz.orders


@pytest.mark.asyncio
async def test_checkout_while_razorpay_is_down_is_a_clean_503_and_the_donation_stays_pending(db_app, rz):
    rz.unavailable = True
    async with _as() as c:
        did = await _new(c)
        r = await c.post(f"{B}/donations/{did}/checkout")
    assert r.status_code == 503 and r.json()["error"]["code"] == "DONATION_PROVIDER_UNAVAILABLE"
    assert await _status(did) == "pending" and not rz.orders


@pytest.mark.asyncio
async def test_checkout_is_refused_when_not_configured_and_never_calls_razorpay(db_app, rz, monkeypatch):
    from app.config import settings

    async with _as() as c:
        did = await _new(c)
        monkeypatch.setattr(settings, "razorpay_key_secret", "")
        r = await c.post(f"{B}/donations/{did}/checkout")
    assert r.status_code == 503 and r.json()["error"]["code"] == "DONATIONS_NOT_CONFIGURED" and not rz.calls


@pytest.mark.asyncio
async def test_a_tampered_order_response_is_never_used(db_app, rz):
    orig = rz.create_order

    async def wrong_amount(**kw):
        o = await orig(**kw)
        rz.orders[o["id"]]["amount"] = 1
        o["amount"] = 1
        return o

    from app import razorpay

    razorpay.create_order = wrong_amount
    async with _as() as c:
        did = await _new(c)
        r = await c.post(f"{B}/donations/{did}/checkout")
    assert r.status_code == 502 and r.json()["error"]["code"] == "DONATION_ORDER_INVALID"
    assert await _status(did) == "pending"


@pytest.mark.asyncio
async def test_other_users_and_organisations_cannot_touch_a_donation(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
    for user, org in ((OTHER_MEMBER, ORG), (MEMBER, OTHER_ORG)):
        async with _as(user, org) as c:
            for method, path, body in (("post", "checkout", None), ("post", "cancel", None), ("post", "refresh", None),
                                       ("get", "receipt", None),
                                       ("post", "verify", {"razorpayOrderId": co["orderId"], "razorpayPaymentId": "pay_ABCDEFGH12",
                                                           "razorpaySignature": "a" * 64})):
                r = await (c.post(f"{B}/donations/{did}/{path}", json=body) if method == "post" and body
                           else getattr(c, method)(f"{B}/donations/{did}/{path}"))
                assert r.status_code == 404, (path, r.status_code)
    assert await _status(did) == "processing"


# ---- verification ----------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_a_captured_payment_of_exactly_the_amount_settles_once_with_an_audit_trail(db_app, rz):
    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz)
        again = await _verify(c, did, order, pid, rz.sign(order, pid))   # duplicate callback
        body = again.json()
    assert body["status"] == "completed" and body["transactionReference"] == pid and body["receiptAvailable"] is True
    rows = await _q("SELECT from_status, to_status, trigger FROM support_donation_transitions WHERE donation_id = CAST(:i AS uuid) ORDER BY id", i=did)
    assert [(r.from_status, r.to_status) for r in rows if r.to_status == "completed"] == [("processing", "completed")]
    assert (await _q("SELECT gateway_payment_id, payment_reference, completed_at IS NOT NULL AS done FROM support_donations"))[0].done


@pytest.mark.asyncio
async def test_an_invalid_checkout_signature_settles_nothing(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        pid = rz.pay(co["orderId"])
        bad = await _verify(c, did, co["orderId"], pid, rz.sign(co["orderId"], pid, secret="someone-elses-secret"))
        malformed = await c.post(f"{B}/donations/{did}/verify", json={"razorpayOrderId": "x", "razorpayPaymentId": "y"})
    assert bad.status_code == 400 and bad.json()["error"]["code"] == "INVALID_PAYMENT_SIGNATURE"
    assert malformed.status_code == 422
    # Razorpay DID capture it, but the browser callback was forged: only a signed callback / event / reconciliation
    # may trigger the independent check. Nothing was settled by the bad callback.
    assert await _status(did) == "processing"


@pytest.mark.asyncio
async def test_a_signature_for_a_different_order_is_rejected(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        # A payment that belongs to ANOTHER order on the same Razorpay account (e.g. a credit purchase).
        rz.orders["order_OTHER00000000Ab"] = {"id": "order_OTHER00000000Ab", "amount": 500, "currency": "USD", "receipt": "x", "notes": {}, "status": "created"}
        pid = rz.pay("order_OTHER00000000Ab")
        r = await _verify(c, did, "order_OTHER00000000Ab", pid, rz.sign("order_OTHER00000000Ab", pid))
    assert r.status_code == 400 and await _status(did) == "processing"


@pytest.mark.asyncio
async def test_a_valid_signature_without_a_captured_payment_does_not_settle(db_app, rz):
    """A genuine callback whose payment Razorpay only authorised (not captured) must NOT show success."""
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        pid = rz.pay(co["orderId"], status="authorized")
        r = await _verify(c, did, co["orderId"], pid, rz.sign(co["orderId"], pid))
    assert r.status_code == 200 and r.json()["status"] == "processing" and r.json()["receiptAvailable"] is False
    assert r.json()["transactionReference"] is None


@pytest.mark.asyncio
async def test_a_captured_payment_with_the_wrong_amount_or_currency_never_settles_and_is_flagged(db_app, rz):
    from app.donation_metrics import ANOMALIES

    before = ANOMALIES.labels("captured_amount_mismatch")._value.get()
    async with _as() as c:
        did = await _new(c, "25")
        co = await _checkout(c, did)
        pid = rz.pay(co["orderId"], amount=100)       # paid $1 against a $25 order
        r = await _verify(c, did, co["orderId"], pid, rz.sign(co["orderId"], pid))
    assert r.json()["status"] == "processing"
    row = (await _q("SELECT anomaly, gateway_payment_id FROM support_donations"))[0]
    assert row.anomaly.startswith("captured_amount_mismatch") and row.gateway_payment_id is None
    assert ANOMALIES.labels("captured_amount_mismatch")._value.get() == before + 1


@pytest.mark.asyncio
async def test_verification_with_razorpay_down_keeps_processing_and_reconciliation_settles_it_later(db_app, rz):
    from app import donation_service

    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        pid = rz.pay(co["orderId"])
        rz.unavailable = True
        r = await _verify(c, did, co["orderId"], pid, rz.sign(co["orderId"], pid))
        assert r.status_code == 200 and r.json()["status"] == "processing"
        rz.unavailable = False
        await _x("UPDATE support_donations SET created_at = now() - interval '1 hour'")
        stats = await donation_service.reconcile_donations()
        assert stats["applied"] == 1
        assert (await c.get(f"{B}/donations/{did}")).json()["status"] == "completed"


@pytest.mark.asyncio
async def test_a_failed_attempt_is_failed_with_a_reason_and_a_later_capture_still_settles(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        rz.pay(co["orderId"], status="failed", error=("BAD_REQUEST_ERROR", "Payment declined by bank"))
        failed = (await c.post(f"{B}/donations/{did}/refresh")).json()
        assert failed["status"] == "failed" and failed["failureReason"] == "Payment declined by bank"
        retry = await _checkout(c, did)               # same order reused for the retry
        assert retry["orderId"] == co["orderId"] and retry["status"] == "processing"
        pid = rz.pay(co["orderId"])
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        done = (await c.post(f"{B}/donations/{did}/refresh")).json()
    assert done["status"] == "completed" and done["transactionReference"] == pid and done["failureReason"] is None


# ---- cancellation ---------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_dismissing_checkout_cancels_only_when_razorpay_holds_no_payment(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        await _checkout(c, did)
        r = await c.post(f"{B}/donations/{did}/cancel")
    assert r.json()["status"] == "cancelled"
    # cancelled is final for the donor: they start a new donation rather than reviving this one
    async with _as() as c:
        again = await c.post(f"{B}/donations/{did}/checkout")
    assert again.status_code == 409 and again.json()["error"]["code"] == "DONATION_NOT_PAYABLE"


@pytest.mark.asyncio
async def test_cancel_never_hides_a_payment_that_actually_happened(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        rz.pay(co["orderId"])
        r = await c.post(f"{B}/donations/{did}/cancel")
    assert r.json()["status"] == "completed"


@pytest.mark.asyncio
async def test_cancel_with_razorpay_down_leaves_the_donation_for_reconciliation(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        await _checkout(c, did)
        rz.unavailable = True
        r = await c.post(f"{B}/donations/{did}/cancel")
    assert r.json()["status"] == "processing"


@pytest.mark.asyncio
async def test_cancel_is_throttled_so_a_loop_cannot_drain_the_shared_razorpay_quota(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        await _checkout(c, did)
        await _x("UPDATE support_donations SET last_synced_at = now()")
        r = await c.post(f"{B}/donations/{did}/cancel")
    assert rz.called("list_order_payments") == 0 and r.json()["status"] == "processing"


# ---- receipts ---------------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_receipt_only_after_confirmation(db_app, rz):
    async with _as() as c:
        did = await _new(c, "25")
        assert (await c.get(f"{B}/donations/{did}/receipt")).status_code == 409
        co = await _checkout(c, did)
        assert (await c.get(f"{B}/donations/{did}/receipt")).json()["error"]["code"] == "RECEIPT_NOT_AVAILABLE"
        pid = rz.pay(co["orderId"])
        await _verify(c, did, co["orderId"], pid, rz.sign(co["orderId"], pid))
        rc = (await c.get(f"{B}/donations/{did}/receipt")).json()
    assert rc["amountMinor"] == 2500 and rc["currency"] == "USD" and rc["transactionReference"] == pid
    assert rc["receiptNumber"].startswith("BW-") and rc["status"] == "completed" and rc["issuer"] == "BlissWork"


# ---- refunds ---------------------------------------------------------------------------------------------

async def _operator():
    await _x("INSERT INTO platform_operators (user_id) VALUES (CAST(:u AS uuid)) ON CONFLICT DO NOTHING", u=OPERATOR)


@pytest.mark.asyncio
async def test_refund_requires_a_platform_operator(db_app, rz):
    async with _as() as c:
        did, *_ = await _paid_donation(c, rz)
        r = await c.post(f"{B}/admin/donations/{did}/refund", json={"reason": "x", "idempotencyKey": "k"})
    assert r.status_code == 403 and rz.called("create_refund") == 0


@pytest.mark.asyncio
async def test_a_refund_request_is_not_a_refund_until_razorpay_says_processed(db_app, rz):
    await _operator()
    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "25")
    async with _as(OPERATOR) as op:
        r = await op.post(f"{B}/admin/donations/{did}/refund", json={"amountMinor": 1000, "reason": "donor asked", "idempotencyKey": "r1"})
        assert r.status_code == 200 and r.json()["status"] == "pending" and r.json()["amountMinor"] == 1000
        assert (await _q("SELECT status, amount_refunded_minor FROM support_donations"))[0] == ("completed", 0)
        dup = await op.post(f"{B}/admin/donations/{did}/refund", json={"amountMinor": 1000, "reason": "donor asked", "idempotencyKey": "r1"})
        assert dup.json()["duplicate"] is True and rz.called("create_refund") == 1
    rid = next(iter(rz.refunds))
    rz.process_refund(rid)
    async with _as() as c:
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        d = (await c.post(f"{B}/donations/{did}/refresh")).json()
    assert d["status"] == "partially_refunded" and d["amountRefundedMinor"] == 1000
    ref = (await _q("SELECT status, razorpay_refund_id, razorpay_payment_id FROM support_donation_refunds"))[0]
    assert ref == ("processed", rid, pid)


@pytest.mark.asyncio
async def test_refund_amount_is_validated_and_cannot_exceed_what_remains(db_app, rz):
    await _operator()
    async with _as() as c:
        did, *_ = await _paid_donation(c, rz, "10")
    async with _as(OPERATOR) as op:
        too_much = await op.post(f"{B}/admin/donations/{did}/refund", json={"amountMinor": 1001, "reason": "x", "idempotencyKey": "a"})
        zero = await op.post(f"{B}/admin/donations/{did}/refund", json={"amountMinor": 0, "reason": "x", "idempotencyKey": "b"})
        first = await op.post(f"{B}/admin/donations/{did}/refund", json={"amountMinor": 600, "reason": "x", "idempotencyKey": "c"})
        second = await op.post(f"{B}/admin/donations/{did}/refund", json={"amountMinor": 500, "reason": "x", "idempotencyKey": "d"})
    assert too_much.status_code == 422 and too_much.json()["error"]["code"] == "REFUND_AMOUNT_INVALID"
    assert zero.status_code == 422 and first.status_code == 200
    assert second.status_code == 422, "an in-flight refund counts against what remains"
    assert rz.called("create_refund") == 1


@pytest.mark.asyncio
async def test_full_refund_makes_the_donation_refunded_and_a_refunded_donation_never_reverts(db_app, rz):
    await _operator()
    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "5")
    async with _as(OPERATOR) as op:
        r = await op.post(f"{B}/admin/donations/{did}/refund", json={"reason": "full", "idempotencyKey": "f"})
    rz.process_refund(r.json()["refundId"])
    async with _as() as c:
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        assert (await c.post(f"{B}/donations/{did}/refresh")).json()["status"] == "refunded"
        # A stale/duplicate callback or a provider that (wrongly) shows `captured` again can never revert it.
        rz.payments[pid]["status"] = "captured"
        rz.payments[pid]["amount_refunded"] = 0
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        again = (await c.post(f"{B}/donations/{did}/refresh")).json()
    assert again["status"] == "refunded" and again["amountRefundedMinor"] == 500


@pytest.mark.asyncio
async def test_a_refund_made_in_the_razorpay_dashboard_is_recorded(db_app, rz):
    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "10")
        rz.refunds["rfnd_DASHBOARD00001"] = {"id": "rfnd_DASHBOARD00001", "payment_id": pid, "amount": 250, "status": "processed", "notes": []}
        rz.payments[pid]["amount_refunded"] = 250
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        d = (await c.post(f"{B}/donations/{did}/refresh")).json()
    assert d["status"] == "partially_refunded" and d["amountRefundedMinor"] == 250
    assert (await _q("SELECT source FROM support_donation_refunds"))[0].source == "provider"


@pytest.mark.asyncio
async def test_a_refund_with_an_unknown_outcome_is_matched_by_its_key_afterwards(db_app, rz):
    from app import donation_service

    await _operator()
    async with _as() as c:
        did, *_ = await _paid_donation(c, rz, "5")
    rz.refund_times_out_after_creating = True
    async with _as(OPERATOR) as op:
        r = await op.post(f"{B}/admin/donations/{did}/refund", json={"reason": "x", "idempotencyKey": "amb"})
    assert r.status_code == 503
    await _x("UPDATE support_donation_refunds SET created_at = now() - interval '10 minutes'")
    assert await donation_service.resolve_ambiguous_refunds() == 1
    ref = (await _q("SELECT status, razorpay_refund_id FROM support_donation_refunds"))[0]
    assert ref.razorpay_refund_id in rz.refunds and ref.status == "pending"


# ---- disputes --------------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_dispute_lifecycle_open_won_and_lost(db_app, rz):
    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "10")
        dsp = rz.dispute(pid, "open")
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        # the dispute is discovered through a stored hint (see test_donation_provider_events) or reconciliation:
        from app import donation_service

        await donation_service.sync_donation(did, trigger="event", extra_disputes=[
            donation_service._dispute_view(rz.disputes[dsp])])
        d = (await c.get(f"{B}/donations/{did}")).json()
        assert d["status"] == "disputed" and d["disputeStatus"] == "open"
        rz.disputes[dsp]["status"] = "won"
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        won = (await c.post(f"{B}/donations/{did}/refresh")).json()
        assert won["status"] == "completed" and won["disputeStatus"] == "won"
    assert (await _q("SELECT status FROM support_donation_disputes"))[0].status == "won"


@pytest.mark.asyncio
async def test_a_lost_dispute_returns_the_funds(db_app, rz):
    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "10")
        dsp = rz.dispute(pid, "open")
        from app import donation_service

        await donation_service.sync_donation(did, trigger="event", extra_disputes=[donation_service._dispute_view(rz.disputes[dsp])])
        rz.disputes[dsp]["status"] = "lost"
        await _x("UPDATE support_donations SET last_synced_at = now() - interval '1 minute'")
        lost = (await c.post(f"{B}/donations/{did}/refresh")).json()
    assert lost["status"] == "refunded" and lost["disputeStatus"] == "lost" and lost["amountRefundedMinor"] == 1000


@pytest.mark.asyncio
async def test_a_dispute_applied_while_a_slow_sync_is_in_flight_is_not_undone(db_app, rz):
    """Reconcile reads Razorpay WITHOUT holding the row lock. If a dispute event is applied during that window, the
    stale sync must not move `disputed` back to `completed`: the database's dispute is merged in under the lock."""
    from app import donation_service

    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "10")
    dsp = rz.dispute(pid, "open")
    view = donation_service._dispute_view(rz.disputes[dsp])
    original = rz.list_order_payments
    fired = []

    async def slow(order_id, *, api_only=False):
        items = await original(order_id, api_only=api_only)       # the stale read: no dispute known yet
        if not fired:
            fired.append(1)
            await donation_service.sync_donation(did, trigger="event", extra_disputes=[view])   # the event lands meanwhile
        return items

    from app import razorpay

    razorpay.list_order_payments = slow
    await donation_service.sync_donation(did, trigger="reconcile")
    row = (await _q("SELECT status, dispute_status FROM support_donations"))[0]
    assert (row.status, row.dispute_status) == ("disputed", "open")
