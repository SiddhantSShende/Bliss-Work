"""Reconciliation poller integration tests: stale pending/failed purchases
checked against a mocked Cashfree Get Order response, including races with
the webhook path (app/purchase_settlement.py is shared between both)."""
from __future__ import annotations

import uuid
from datetime import datetime, timedelta, timezone

import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
ADMIN = "44444444-4444-4444-4444-444444444444"
_TOTAL_CENTS = 108324


def _id() -> str:
    return str(uuid.uuid4())


async def _make_stale_purchase(
    age_minutes: int = 30, *, status: str = "pending", failed_reason: str | None = None
) -> tuple[str, str]:
    from app.db import session

    purchase_id = _id()
    gw_order_id = f"po_{uuid.uuid4().hex[:24]}"
    created_at = datetime.now(timezone.utc) - timedelta(minutes=age_minutes)
    async with session() as db:
        await db.execute(
            text(
                "INSERT INTO credit_purchases (id, org_id, credits, amount_cents, currency, "
                "payment_provider, status, requested_credits, gateway_order_id, created_at, "
                "total_payable_inr_cents, failed_reason) "
                "VALUES (:id, :org, 10, :amount_cents, 'inr', 'cashfree', :status, 10, :gw, "
                ":created_at, :amount_cents, :failed_reason)"
            ),
            {
                "id": purchase_id,
                "org": ORG,
                "gw": gw_order_id,
                "status": status,
                "created_at": created_at,
                "amount_cents": _TOTAL_CENTS,
                "failed_reason": failed_reason,
            },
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


async def _balance(org_id: str = ORG) -> int:
    from app.db import session

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT balance FROM billing_accounts WHERE org_id = :org"), {"org": org_id}
            )
        ).first()
    return int(row.balance) if row else 0


def _enable_cashfree(monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_enabled", True)
    monkeypatch.setattr("app.config.settings.cashfree_client_id", "test-client")
    monkeypatch.setattr("app.config.settings.cashfree_client_secret", "test-secret")
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")


def _paid_order(order_id: str, *, amount="1083.24", currency="INR", cf_order_id="cf_123"):
    return {
        "order_id": order_id,
        "order_status": "PAID",
        "order_amount": amount,
        "order_currency": currency,
        "cf_order_id": cf_order_id,
    }


@pytest.mark.asyncio
async def test_noop_when_cashfree_disabled(db_app, monkeypatch):
    from app.db import session
    from app.reconciliation import reconcile_stale_purchases

    monkeypatch.setattr("app.config.settings.cashfree_enabled", False)
    purchase_id, _ = await _make_stale_pending_purchase()

    results = await reconcile_stale_purchases(session)
    assert results == []
    assert await _purchase_status(purchase_id) == "pending"


@pytest.mark.asyncio
async def test_stale_pending_paid_at_cashfree_grants_credits_once(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        assert order_id == gw_order_id
        return _paid_order(order_id)

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert len(results) == 1
    assert results[0].action == "completed"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance(ORG) == 10

    # Running again must not double-grant (row is now final).
    results2 = await reconciliation.reconcile_stale_purchases(session)
    assert results2 == []
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_legacy_failed_purchase_is_recovered_when_paid(db_app, monkeypatch):
    """Payment-attempt failures used to mark rows `failed`; reconciliation
    must recover them if Cashfree says the order was actually paid."""
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_purchase(
        status="failed", failed_reason="PAYMENT_FAILED_WEBHOOK"
    )

    async def fake_get_order(order_id):
        return _paid_order(order_id, cf_order_id="cf_recovered")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "completed"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance(ORG) == 10

    # A second run must not grant again (no longer in pending/failed set).
    assert await reconciliation.reconcile_stale_purchases(session) == []
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_order_terminal_failure_is_not_rescanned_forever(db_app, monkeypatch):
    """Rows failed by a genuine order-terminal status (failed_reason
    'order:...') must not clog the reconciliation queue ahead of pending
    purchases."""
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, _ = await _make_stale_purchase(
        status="failed", failed_reason="order:TERMINATED"
    )

    async def fake_get_order(order_id):  # pragma: no cover - must not be called
        raise AssertionError("terminal failed rows must not be polled")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    assert await reconciliation.reconcile_stale_purchases(session) == []
    assert await _purchase_status(purchase_id) == "failed"


@pytest.mark.asyncio
async def test_stale_pending_failed_at_cashfree_transitions_terminal_zero_credits(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        return {"order_status": "EXPIRED", "cf_order_id": "cf_456"}

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert len(results) == 1
    assert results[0].action in ("failed", "expired")
    assert await _purchase_status(purchase_id) in ("failed", "expired")
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_completed_purchase_is_never_downgraded(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation
    from app.purchase_settlement import settle_purchase_order_failure

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    # Complete it first (as the webhook would).
    async def paid(order_id):
        return _paid_order(order_id)

    monkeypatch.setattr(reconciliation.cashfree, "get_order", paid)
    assert (await reconciliation.reconcile_stale_purchases(session))[0].action == "completed"
    assert await _balance(ORG) == 10

    # A late EXPIRED observation must not regress it.
    async def expired(order_id):
        return {"order_status": "EXPIRED", "cf_order_id": "cf_late"}

    monkeypatch.setattr(reconciliation.cashfree, "get_order", expired)
    assert await reconciliation.reconcile_stale_purchases(session) == []
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance(ORG) == 10

    # And the state machine itself refuses to fail a completed row.
    async with session() as db:
        row = (
            await db.execute(
                text("SELECT * FROM credit_purchases WHERE id = :id FOR UPDATE"), {"id": purchase_id}
            )
        ).first()
        outcome = await settle_purchase_order_failure(
            db, row, order_status="EXPIRED", payment_reference="cf_late", source="test"
        )
        await db.commit()
    assert outcome.action == "noop_already_terminal"
    assert await _purchase_status(purchase_id) == "completed"


@pytest.mark.asyncio
async def test_reconciliation_amount_mismatch_does_not_grant(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        return _paid_order(order_id, amount="1083.23")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_reconciliation_currency_mismatch_does_not_grant(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        return _paid_order(order_id, currency="USD")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_still_pending_at_cashfree_left_alone(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, _ = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        return {"order_status": "ACTIVE"}

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert len(results) == 1
    assert results[0].action == "left_pending"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_cashfree_api_error_leaves_row_alone_and_does_not_crash(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, _ = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        raise TimeoutError("boom")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)
    monkeypatch.setattr(reconciliation, "_GET_ORDER_RETRY_BACKOFF_SECONDS", 0.0)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert len(results) == 1
    assert results[0].action == "api_error"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0


@pytest.mark.asyncio
async def test_webhook_completes_then_reconciliation_runs_no_double_grant(db_app, monkeypatch):
    import base64
    import hashlib
    import hmac
    import json

    import httpx

    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    body = json.dumps(
        {
            "type": "PAYMENT_SUCCESS_WEBHOOK",
            "data": {
                "order": {"order_id": gw_order_id},
                "payment": {
                    "cf_payment_id": "pay_1",
                    "payment_status": "SUCCESS",
                    "payment_amount": 1083.24,
                    "payment_currency": "INR",
                },
            },
        }
    ).encode()
    ts = str(int(datetime.now(timezone.utc).timestamp() * 1000))
    sig = base64.b64encode(
        hmac.new(b"test-secret", ts.encode() + body, hashlib.sha256).digest()
    ).decode()

    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.post(
            "/webhooks/cashfree",
            content=body,
            headers={"x-webhook-timestamp": ts, "x-webhook-signature": sig, "content-type": "application/json"},
        )
    assert r.json()["status"] == "completed"
    assert await _balance(ORG) == 10

    async def fake_get_order(order_id):
        return _paid_order(order_id, cf_order_id="cf_789")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    # The row is already final so it won't even be picked up.
    results = await reconciliation.reconcile_stale_purchases(session)
    assert results == []
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_reconciliation_runs_first_then_duplicate_webhook_no_double_grant(db_app, monkeypatch):
    import base64
    import hashlib
    import hmac
    import json

    import httpx

    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        return _paid_order(order_id, cf_order_id="cf_999")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session)
    assert results[0].action == "completed"
    assert await _balance(ORG) == 10

    body = json.dumps(
        {
            "type": "PAYMENT_SUCCESS_WEBHOOK",
            "data": {
                "order": {"order_id": gw_order_id},
                "payment": {
                    "cf_payment_id": "pay_2",
                    "payment_status": "SUCCESS",
                    "payment_amount": 1083.24,
                    "payment_currency": "INR",
                },
            },
        }
    ).encode()
    ts = str(int(datetime.now(timezone.utc).timestamp() * 1000))
    sig = base64.b64encode(
        hmac.new(b"test-secret", ts.encode() + body, hashlib.sha256).digest()
    ).decode()

    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.post(
            "/webhooks/cashfree",
            content=body,
            headers={"x-webhook-timestamp": ts, "x-webhook-signature": sig, "content-type": "application/json"},
        )
    assert r.json()["status"] == "noop"
    assert await _balance(ORG) == 10


@pytest.mark.asyncio
async def test_dry_run_makes_no_writes(db_app, monkeypatch):
    from app.db import session
    from app import reconciliation

    _enable_cashfree(monkeypatch)
    purchase_id, gw_order_id = await _make_stale_pending_purchase()

    async def fake_get_order(order_id):
        return _paid_order(order_id, cf_order_id="cf_dry")

    monkeypatch.setattr(reconciliation.cashfree, "get_order", fake_get_order)

    results = await reconciliation.reconcile_stale_purchases(session, dry_run=True)
    assert results[0].action == "would_complete"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance(ORG) == 0
