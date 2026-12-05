"""Reconciliation poller integration tests: stale pending purchases checked
against a mocked Razorpay "list payments for order" response, including
races with the webhook path (app/purchase_settlement.py is shared between
both), and the credit_purchase_attempts resolution this migration added."""
from __future__ import annotations

import uuid
from datetime import datetime, timedelta, timezone

import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
_TOTAL_CENTS = 108324


def _id() -> str:
    return str(uuid.uuid4())


async def _make_stale_purchase(
    age_minutes: int = 30, *, status: str = "pending", attempt_status: str = "pending"
) -> tuple[str, str]:
    from app.db import session

    purchase_id = _id()
    gw_order_id = f"order_{uuid.uuid4().hex[:18]}"
    attempt_id = _id()
    created_at = datetime.now(timezone.utc) - timedelta(minutes=age_minutes)
    async with session() as db:
        await db.execute(
            text(
                "INSERT INTO credit_purchases (id, org_id, credits, amount_cents, currency, "
                "payment_provider, status, requested_credits, gateway_order_id, created_at, "
                "total_payable_inr_cents) "
                "VALUES (:id, :org, 10, :amount_cents, 'inr', 'razorpay', :status, 10, :gw, "
                ":created_at, :amount_cents)"
            ),
            {
                "id": purchase_id,
                "org": ORG,
                "gw": gw_order_id,
                "status": status,
                "created_at": created_at,
                "amount_cents": _TOTAL_CENTS,
            },
        )
        # Backdate the attempt too -- reconciliation's grace period is
        # measured from the ATTEMPT's created_at, not the purchase's.
        await db.execute(
            text(
                "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, status, created_at) "
                "VALUES (:aid, :pid, :oid, :astatus, :created_at)"
            ),
            {"aid": attempt_id, "pid": purchase_id, "oid": gw_order_id, "astatus": attempt_status, "created_at": created_at},
        )
        await db.commit()
    return purchase_id, gw_order_id


async def _make_stale_pending_purchase(age_minutes: int = 30) -> tuple[str, str]:
    return await _make_stale_purchase(age_minutes, status="pending")


async def _purchase_status(purchase_id: str) -> str:
    from app.db import session

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT status FROM credit_purchases WHERE id = :id"), {"id": purchase_id}
            )
        ).first()
    return row.status


async def _attempt_status(gw_order_id: str) -> str:
    from app.db import session

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT status FROM credit_purchase_attempts WHERE gateway_order_id = :oid"),
                {"oid": gw_order_id},
            )
        ).first()
    return row.status


async def _balance(org_id: str = ORG) -> int:
    from app.db import session

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT balance FROM billing_accounts WHERE org_id = :org"), {"org": org_id}
            )
        ).first()
    return int(row.balance) if row else 0


def _enable_razorpay(monkeypatch):
    monkeypatch.setattr("app.config.settings.razorpay_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_key_id", "test-key")
    monkeypatch.setattr("app.config.settings.razorpay_key_secret", "test-secret")
    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "test-secret")
    monkeypatch.setattr("app.config.settings.razorpay_direct_webhook_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_purchases_enabled", True)


def _captured_payment(amount=_TOTAL_CENTS, currency="INR", payment_id="pay_1"):
    return {"id": payment_id, "status": "captured", "amount": amount, "currency": currency}


def _failed_payment(payment_id="pay_1"):
    return {"id": payment_id, "status": "failed"}


@pytest.mark.asyncio
async def test_noop_when_razorpay_disabled(db_app, monkeypatch):
    from app.db import session
    from app.reconciliation import reconcile_stale_purchases

    monkeypatch.setattr("app.config.settings.razorpay_enabled", False)
    purchase_id, _ = await _make_stale_pending_purchase()

    results = await reconcile_stale_purchases(session)
    assert results == []
    assert await _purchase_status(purchase_id) == "pending"


@pytest.mark.asyncio
async def test_stale_pending_captured_at_razorpay_grants_credits_once(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        assert order_id == gw_order_id
        return [_captured_payment()]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert len(results) == 1
    assert results[0].action == "completed"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _attempt_status(gw_order_id) == "captured"
    assert await _balance(ORG) == 10

    # Running again must not double-grant (row is now final and no longer
    # in the stale-pending scan at all).
    results2 = await reconciliation.reconcile_stale_purchases(session)
    assert results2 == []
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_late_capture_on_superseded_attempt_is_discovered(db_app, monkeypatch):
    """A superseded (retried-past) attempt must still be reconciled -- the
    whole reason credit_purchase_attempts exists."""
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, order_a = await _make_stale_pending_purchase()

    order_b = f"order_{uuid.uuid4().hex[:18]}"
    created_at = datetime.now(timezone.utc) - timedelta(minutes=10)
    async with session() as db:
        await db.execute(
            text("UPDATE credit_purchase_attempts SET status = 'superseded', superseded_at = now() WHERE gateway_order_id = :oid"),
            {"oid": order_a},
        )
        await db.execute(
            text(
                "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, status, created_at) "
                "VALUES (:aid, :pid, :oid, 'pending', :created_at)"
            ),
            {"aid": _id(), "pid": purchase_id, "oid": order_b, "created_at": created_at},
        )
        await db.execute(
            text("UPDATE credit_purchases SET gateway_order_id = :oid WHERE id = :id"),
            {"oid": order_b, "id": purchase_id},
        )
        await db.commit()

    # Order A (superseded) is the one that actually captured; order B never
    # got a payment attempt.
    async def fake_list_payments(order_id):
        if order_id == order_a:
            return [_captured_payment()]
        return []

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert any(r.action == "completed" for r in results), results
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_two_captured_attempts_grant_once_and_flag_double_capture(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, order_a = await _make_stale_pending_purchase()

    order_b = f"order_{uuid.uuid4().hex[:18]}"
    created_at = datetime.now(timezone.utc) - timedelta(minutes=10)
    async with session() as db:
        await db.execute(
            text("UPDATE credit_purchase_attempts SET status = 'superseded', superseded_at = now() WHERE gateway_order_id = :oid"),
            {"oid": order_a},
        )
        await db.execute(
            text(
                "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, status, created_at) "
                "VALUES (:aid, :pid, :oid, 'pending', :created_at)"
            ),
            {"aid": _id(), "pid": purchase_id, "oid": order_b, "created_at": created_at},
        )
        await db.execute(
            text("UPDATE credit_purchases SET gateway_order_id = :oid WHERE id = :id"),
            {"oid": order_b, "id": purchase_id},
        )
        await db.commit()

    from app import purchase_attempts
    from unittest.mock import MagicMock

    fake_log = MagicMock()
    monkeypatch.setattr(purchase_attempts, "log", fake_log)

    # BOTH orders genuinely captured -- a real double charge.
    async def fake_list_payments(order_id):
        return [_captured_payment(payment_id=f"pay_{order_id}")]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    actions = {r.action for r in results}
    assert "completed" in actions
    assert "double_capture" in actions
    assert await _balance(ORG) == 10  # never granted twice

    fake_log.error.assert_called_once()
    event, kwargs = fake_log.error.call_args[0][0], fake_log.error.call_args[1]
    assert event == "purchase_double_capture_detected"
    assert kwargs["purchase_id"] == purchase_id
    assert {kwargs["settled_order_id"], kwargs["duplicate_order_id"]} == {order_a, order_b}


@pytest.mark.asyncio
async def test_failed_attempt_is_marked_failed_not_purchase(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [_failed_payment()]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "attempt_failed"
    assert await _purchase_status(purchase_id) == "pending"  # NOT terminal
    assert await _attempt_status(gw_order_id) == "failed"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_reconciliation_amount_mismatch_does_not_grant(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [_captured_payment(amount=_TOTAL_CENTS - 1)]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_reconciliation_currency_mismatch_does_not_grant(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [_captured_payment(currency="USD")]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_authorized_but_not_captured_is_left_pending_not_failed(db_app, monkeypatch):
    """Ambiguous state -- elapsed time alone must never flip this to failed."""
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [{"id": "pay_1", "status": "authorized"}]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert len(results) == 1
    assert results[0].action == "left_pending"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _attempt_status(gw_order_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_zero_attempts_at_razorpay_is_left_pending_not_failed(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return []

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "left_pending"
    assert await _purchase_status(purchase_id) == "pending"


@pytest.mark.asyncio
async def test_attempt_within_grace_period_is_skipped(db_app, monkeypatch):
    """An attempt created less than the grace period ago is not even
    rechecked yet -- the purchase itself is old enough to be "stale", but a
    just-created retry attempt on it isn't ambiguous-for-long enough to
    bother Razorpay about."""
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_purchase(age_minutes=30)
    # Overwrite the attempt's created_at to "just now" (younger than the
    # grace period) while the PURCHASE stays old enough to be scanned.
    async with session() as db:
        await db.execute(
            text("UPDATE credit_purchase_attempts SET created_at = now() WHERE gateway_order_id = :oid"),
            {"oid": gw_order_id},
        )
        await db.commit()

    async def fake_list_payments(order_id):  # pragma: no cover - must not be called
        raise AssertionError("attempt within grace period must not be rechecked")

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results == [reconciliation.ReconciliationResult(purchase_id, "", "left_pending")]


@pytest.mark.asyncio
async def test_razorpay_api_error_leaves_row_alone_and_does_not_crash(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, _ = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        raise TimeoutError("boom")

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(reconciliation, "_LIST_PAYMENTS_RETRY_BACKOFF_SECONDS", 0.0)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert len(results) == 1
    assert results[0].action == "api_error"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_webhook_completes_then_reconciliation_runs_no_double_grant(db_app, monkeypatch):
    import hashlib
    import hmac
    import json

    import httpx

    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    entity = {"id": "pay_1", "order_id": gw_order_id, "status": "captured", "amount": _TOTAL_CENTS, "currency": "INR"}
    body = json.dumps({"event": "payment.captured", "payload": {"payment": {"entity": entity}}}).encode()
    sig = hmac.new(b"test-secret", body, hashlib.sha256).hexdigest()

    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.post(
            "/webhooks/razorpay", content=body, headers={"x-razorpay-signature": sig, "content-type": "application/json"}
        )
    assert r.json()["status"] == "completed"
    assert await _balance(ORG) == 10

    async def fake_list_payments(order_id):
        return [_captured_payment(payment_id="pay_recon")]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    # The row is already final so it won't even be picked up by the stale scan.
    results = await reconciliation.reconcile_stale_purchases(session)
    assert results == []
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_reconciliation_runs_first_then_duplicate_webhook_no_double_grant(db_app, monkeypatch):
    import hashlib
    import hmac
    import json

    import httpx

    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [_captured_payment(payment_id="pay_recon2")]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "completed"
    assert await _balance(ORG) == 10

    entity = {"id": "pay_recon2", "order_id": gw_order_id, "status": "captured", "amount": _TOTAL_CENTS, "currency": "INR"}
    body = json.dumps({"event": "payment.captured", "payload": {"payment": {"entity": entity}}}).encode()
    sig = hmac.new(b"test-secret", body, hashlib.sha256).hexdigest()

    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.post(
            "/webhooks/razorpay", content=body, headers={"x-razorpay-signature": sig, "content-type": "application/json"}
        )
    assert r.json()["status"] == "noop"
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_dry_run_makes_no_writes(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [_captured_payment(payment_id="pay_dry")]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session, dry_run=True)
    assert results[0].action == "would_complete"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_refunded_only_attempt_is_marked_failed_not_left_ambiguous(db_app, monkeypatch):
    """A payment that captured then got refunded means this specific order
    is permanently done (Razorpay never allows another attempt on it) --
    reconciliation must mark the attempt terminal (enabling a future
    retry), not leave it stuck as merely ambiguous."""
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [{"id": "pay_1", "status": "refunded"}]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "attempt_failed"
    assert await _purchase_status(purchase_id) == "pending"  # not terminal at the purchase level
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_refunded_mixed_with_authorized_stays_ambiguous(db_app, monkeypatch):
    """A refunded entry alongside a still-authorized one must NOT be
    treated as terminal -- the authorized payment might still capture."""
    from app.db import session
    from app import reconciliation

    _enable_razorpay(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_list_payments(order_id):
        return [{"id": "pay_1", "status": "refunded"}, {"id": "pay_2", "status": "authorized"}]

    monkeypatch.setattr(reconciliation.razorpay, "list_order_payments", fake_list_payments)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "left_pending"
    assert await _purchase_status(purchase_id) == "pending"
