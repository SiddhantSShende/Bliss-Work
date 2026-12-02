"""Donation reconciliation: recovers missed events from Razorpay, bounded, idempotent, and strictly limited to
BlissWork-owned (razorpay_usd) donations -- never credit purchases or the legacy pending rows."""
from __future__ import annotations

import uuid

import pytest
from sqlalchemy import text

from . import rzp_fake
from .test_donation_payments import B, MEMBER, ORG, _as, _checkout, _new, _paid_donation, _q, _status, _x

pytestmark = pytest.mark.integration


@pytest.fixture
def rz(monkeypatch):
    return rzp_fake.install(monkeypatch)


async def _age(minutes=30):
    await _x("UPDATE support_donations SET created_at = now() - make_interval(mins => :m), last_reconciled_at = NULL", m=minutes)


@pytest.mark.asyncio
async def test_a_missed_event_is_recovered_once_and_a_second_run_changes_nothing(db_app, rz):
    from app import donation_service

    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        rz.pay(co["orderId"])              # captured at Razorpay; nobody told us
    await _age()
    first = await donation_service.reconcile_donations()
    second = await donation_service.reconcile_donations()
    assert first["applied"] == 1 and await _status(did) == "completed"
    assert second["applied"] == 0
    assert (await _q("SELECT count(*) AS n FROM support_donation_transitions WHERE to_status = 'completed'"))[0].n == 1


@pytest.mark.asyncio
async def test_recent_donations_are_left_alone_the_donor_may_still_be_paying(db_app, rz):
    from app import donation_service

    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        rz.pay(co["orderId"])
    assert (await donation_service.reconcile_donations())["checked"] == 0 and await _status(did) == "processing"


@pytest.mark.asyncio
async def test_missed_refund_is_reconciled(db_app, rz):
    from app import donation_service

    async with _as() as c:
        did, order, pid = await _paid_donation(c, rz, "10")
    rid = "rfnd_MISSED0000001"
    rz.refunds[rid] = {"id": rid, "payment_id": pid, "amount": 1000, "status": "processed", "notes": []}
    rz.payments[pid].update(status="refunded", amount_refunded=1000)
    await _x("UPDATE support_donations SET last_reconciled_at = NULL")
    await donation_service.reconcile_donations()
    assert (await _q("SELECT status, amount_refunded_minor FROM support_donations"))[0] == ("refunded", 1000)


@pytest.mark.asyncio
async def test_abandoned_donations_are_cancelled_and_nothing_else_is_touched(db_app, rz, monkeypatch):
    from app import donation_service

    legacy = str(uuid.uuid4())
    await _x("INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, idempotency_key, receipt, "
             "payment_provider) VALUES (CAST(:i AS uuid), CAST(:o AS uuid), CAST(:u AS uuid), 1, 9000, 90, 'pending', 'leg', 'rc-leg', 'razorpay')",
             i=legacy, o=ORG, u=MEMBER)
    await _x("INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, idempotency_key, receipt, "
             "payment_provider, gateway_order_id) VALUES (CAST(:i AS uuid), CAST(:o AS uuid), CAST(:u AS uuid), 5, 45000, 90, 'pending', 'leg2', 'rc-leg2', "
             "'razorpay', 'order_LEGACYORDER01')", i=str(uuid.uuid4()), o=ORG, u=MEMBER)
    async with _as() as c:
        did = await _new(c)
    await _x("UPDATE support_donations SET created_at = now() - interval '3 days'")
    stats = await donation_service.reconcile_donations()
    assert stats["abandoned"] == 1 and await _status(did) == "cancelled"
    rows = {r.payment_provider: r.status for r in await _q("SELECT payment_provider, status FROM support_donations WHERE id <> CAST(:d AS uuid)", d=did)}
    assert rows == {"razorpay": "pending"}, "legacy pending donations must stay pending without provider evidence"
    assert rz.calls == [], "the legacy rows have no BlissWork order: Razorpay must never be asked about them"


@pytest.mark.asyncio
async def test_credit_purchases_are_never_selected(db_app, rz):
    from app import donation_service

    pid = str(uuid.uuid4())
    await _x("INSERT INTO credit_purchases (id, org_id, credits, amount_cents, currency, payment_provider, status, requested_credits, "
             "gateway_order_id, total_payable_inr_cents, created_at) VALUES (CAST(:i AS uuid), CAST(:o AS uuid), 10, 91800, 'inr', 'razorpay', "
             "'pending', 10, 'order_CREDITBUY00001', 91800, now() - interval '2 hours')", i=pid, o=str(uuid.uuid4()))
    stats = await donation_service.reconcile_donations()
    assert stats == {"abandoned": 0, "checked": 0, "applied": 0, "anomalies": 0, "unavailable": 0, "failed": 0, "refunds_resolved": 0}
    assert rz.calls == []
    assert (await _q("SELECT status FROM credit_purchases WHERE id = CAST(:i AS uuid)", i=pid))[0].status == "pending"


@pytest.mark.asyncio
async def test_batches_are_bounded_and_an_outage_stops_the_run(db_app, rz, monkeypatch):
    from app import donation_service
    from app.config import settings

    monkeypatch.setattr(settings, "donation_reconcile_batch", 3)
    monkeypatch.setattr(settings, "donation_max_per_hour", 100)
    async with _as() as c:
        for n in range(5):
            did = await _new(c, "5", key=f"b{n}")
            await _checkout(c, did)
            await _x("UPDATE support_donations SET status = 'cancelled' WHERE id = CAST(:i AS uuid)", i=did)  # allow the next donation
    await _x("UPDATE support_donations SET status = 'processing'")
    await _age()
    rz.unavailable = True
    stats = await donation_service.reconcile_donations()
    assert stats["checked"] <= 3 and stats["unavailable"] == stats["checked"] == 3
    rz.unavailable = False
    # The three that hit the outage were marked as visited, so the next run moves on to the two never-checked ones
    # instead of hammering the same donations again.
    stats2 = await donation_service.reconcile_donations()
    assert stats2["checked"] == 2 and stats2["unavailable"] == 0


@pytest.mark.asyncio
async def test_dry_run_changes_nothing(db_app, rz):
    from app import donation_service

    async with _as() as c:
        did = await _new(c)
        co = await _checkout(c, did)
        rz.pay(co["orderId"])
    await _age()
    stats = await donation_service.reconcile_donations(dry_run=True)
    assert stats["checked"] == 1 and await _status(did) == "processing"
