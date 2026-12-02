"""AEIV-forwarded events (already signature-verified by auth-svc) applied by billing-svc: an event is a HINT that
triggers an independent Razorpay read. Duplicate/replayed deliveries, unknown orders, hostile hints, Razorpay being
down, and the background re-application of stored events. Event payloads here are BlissWork-authored SYNTHETIC
envelopes (field names unverified against AEIV -- see app/donation_contract.py); the receiver is name-agnostic."""
from __future__ import annotations

import httpx
import pytest
from sqlalchemy import text

from . import rzp_fake
from .test_donation_payments import B, MEMBER, ORG, _as, _checkout, _new, _paid_donation, _q, _status, _verify, _x

pytestmark = pytest.mark.integration

TOKEN = "test-internal-token"
H = {"X-Internal-Token": TOKEN}
URL = "/internal/v1/billing/donations/events"


@pytest.fixture
def rz(monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "internal_token", TOKEN)
    return rzp_fake.install(monkeypatch)


async def post(body, headers=H):
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        return await c.post(URL, json=body, headers=headers)


def ev(eid, data, etype="payment.captured"):
    return {"eventId": eid, "eventType": etype, "data": data}


@pytest.mark.asyncio
async def test_the_route_requires_the_internal_token(db_app, rz):
    assert (await post(ev("e1", {}), headers={})).status_code == 401
    assert (await post(ev("e1", {}), headers={"X-Internal-Token": "wrong"})).status_code == 401
    assert (await _q("SELECT count(*) AS n FROM support_donation_provider_events"))[0].n == 0


@pytest.mark.asyncio
async def test_a_payment_event_settles_a_donation_the_browser_never_confirmed(db_app, rz):
    async with _as() as c:
        did = await _new(c, "10")
        co = await _checkout(c, did)
        pid = rz.pay(co["orderId"])          # the donor paid, then closed the tab: no verify call ever happens
        r = await post(ev("evt_1", {"payment": {"entity": {"id": pid, "order_id": co["orderId"], "notes": {"donation_id": did}}}}))
        assert r.status_code == 200 and r.json()["outcome"] == "processed" and r.json()["donationId"] == did
        assert (await c.get(f"{B}/donations/{did}")).json()["status"] == "completed"
    row = (await _q("SELECT status, donation_id, razorpay_order_id, razorpay_payment_id, attempts FROM support_donation_provider_events"))[0]
    assert row.status == "processed" and str(row.donation_id) == did and row.razorpay_order_id == co["orderId"]
    t = (await _q("SELECT trigger, event_id FROM support_donation_transitions WHERE to_status = 'completed'"))[0]
    assert (t.trigger, t.event_id) == ("event", "evt_1")


@pytest.mark.asyncio
async def test_an_event_that_claims_success_cannot_settle_what_razorpay_does_not_show_paid(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        r = await post(ev("evt_lie", {"status": "captured", "order_id": co["orderId"], "payment_id": "pay_FORGED00000001"}))
        assert r.json()["outcome"] in ("processed", "ignored")
        assert await _status(did) == "processing"
        # even a REAL payment id, but for a different amount, settles nothing
        pid = rz.pay(co["orderId"], amount=100)
        await post(ev("evt_lie2", {"order_id": co["orderId"], "payment_id": pid}))
        assert await _status(did) == "processing"


@pytest.mark.asyncio
async def test_a_duplicate_or_replayed_event_is_a_no_op(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        rz.pay(co["orderId"])
        first = await post(ev("evt_dup", {"order_id": co["orderId"]}))
        calls = len(rz.calls)
        again = await post(ev("evt_dup", {"order_id": co["orderId"]}))
    assert first.json()["outcome"] == "processed" and again.json() == {"outcome": "duplicate"}
    assert len(rz.calls) == calls, "a duplicate must not even ask Razorpay"
    assert (await _q("SELECT count(*) AS n FROM support_donation_transitions WHERE to_status = 'completed'"))[0].n == 1
    assert (await _q("SELECT count(*) AS n FROM support_donation_provider_events"))[0].n == 1


@pytest.mark.asyncio
async def test_events_for_orders_that_are_not_ours_are_ignored_but_kept(db_app, rz):
    rz.orders["order_CREDITPURCHASE1"] = {"id": "order_CREDITPURCHASE1", "amount": 99900, "currency": "INR", "receipt": "r", "notes": {}, "status": "paid"}
    pid = rz.pay("order_CREDITPURCHASE1")
    r = await post(ev("evt_foreign", {"payment": {"id": pid, "order_id": "order_CREDITPURCHASE1"}}))
    assert r.json() == {"outcome": "ignored"}
    row = (await _q("SELECT status, outcome FROM support_donation_provider_events"))[0]
    assert (row.status, row.outcome) == ("ignored", "not_a_donation")
    nothing = await post(ev("evt_empty", {"hello": "world"}, etype="something.else"))
    assert nothing.json() == {"outcome": "ignored"}
    assert (await _q("SELECT count(*) AS n FROM support_donation_provider_events"))[0].n == 2


@pytest.mark.asyncio
async def test_a_payment_id_alone_is_resolved_through_razorpay_to_our_order(db_app, rz):
    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        pid = rz.pay(co["orderId"])
        r = await post(ev("evt_payonly", {"id": pid}))
    assert r.json()["outcome"] == "processed" and await _status(did) == "completed"


@pytest.mark.asyncio
async def test_refund_and_dispute_events_apply_after_independent_verification(db_app, rz):
    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "10")
    rid = "rfnd_EVENT000000001"
    rz.refunds[rid] = {"id": rid, "payment_id": pid, "amount": 400, "status": "processed", "notes": []}
    rz.payments[pid]["amount_refunded"] = 400
    r = await post(ev("evt_rf", {"refund": {"entity": {"id": rid}}}, etype="refund.processed"))
    assert r.json()["outcome"] == "processed"
    assert (await _q("SELECT status, amount_refunded_minor FROM support_donations"))[0] == ("partially_refunded", 400)
    dsp = rz.dispute(pid, "open")
    r = await post(ev("evt_dp", {"dispute": {"entity": {"id": dsp, "payment_id": pid}}}, etype="payment.dispute.created"))
    assert r.json()["outcome"] == "processed"
    assert (await _q("SELECT status, dispute_status FROM support_donations"))[0] == ("disputed", "open")
    rz.disputes[dsp]["status"] = "won"
    r = await post(ev("evt_dw", {"dispute": {"entity": {"id": dsp}}}, etype="payment.dispute.won"))
    assert r.json()["outcome"] == "processed"
    assert (await _q("SELECT status, dispute_status FROM support_donations"))[0] == ("partially_refunded", "won")


@pytest.mark.asyncio
async def test_razorpay_down_keeps_the_event_for_retry_then_the_sweep_applies_it(db_app, rz):
    from app import donation_events

    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        rz.pay(co["orderId"])
        rz.unavailable = True
        r = await post(ev("evt_retry", {"order_id": co["orderId"]}))
        assert r.status_code == 200 or r.status_code == 503
        # order is known in our DB, so the donation resolves without Razorpay; sync itself needs Razorpay -> 503
        assert r.status_code == 503
        row = (await _q("SELECT status, attempts, last_error FROM support_donation_provider_events"))[0]
        assert row.status == "retry" and row.attempts == 1 and "provider_unavailable" in row.last_error
        assert await _status(did) == "processing"
        rz.unavailable = False
        await _x("UPDATE support_donation_provider_events SET received_at = now() - interval '10 minutes'")
        stats = await donation_events.reprocess_open_events()
        assert stats["found"] == 1 and stats["processed"] == 1
        assert await _status(did) == "completed"
        # auth-svc's own retry of the same event afterwards is a duplicate
        assert (await post(ev("evt_retry", {"order_id": co["orderId"]}))).json() == {"outcome": "duplicate"}


@pytest.mark.asyncio
async def test_hostile_payloads_cost_a_bounded_number_of_razorpay_calls_and_change_nothing(db_app, rz):
    deep = cur = {}
    for _ in range(50):
        cur["x"] = {}
        cur = cur["x"]
    flood = {"ids": [f"pay_FLOOD{n:010d}" for n in range(500)], "deep": deep}
    async with _as() as c:
        did = await _new(c)
        await _checkout(c, did)
        r = await post(ev("evt_flood", flood))
    assert r.status_code == 200 and r.json()["outcome"] == "ignored"
    assert len([k for k in rz.calls if k[0] == "get_payment"]) <= 6
    assert await _status(did) == "processing"


@pytest.mark.asyncio
async def test_malformed_bodies_are_rejected_without_storing(db_app, rz):
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        assert (await c.post(URL, json={"eventType": "x"}, headers=H)).status_code == 422
        assert (await c.post(URL, content=b"not json", headers={**H, "content-type": "application/json"})).status_code == 422
        assert (await c.post(URL, json={"eventId": "", "data": {}}, headers=H)).status_code == 422
    assert (await _q("SELECT count(*) AS n FROM support_donation_provider_events"))[0].n == 0
