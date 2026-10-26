"""Credit-purchase quote/initiation + Cashfree webhook integration tests.

FX is monkeypatched to a fixed rate (never hits the live provider in tests)
so these are deterministic; a separate unit test covers the "no fallback on
provider failure" behaviour of app/fx.py directly.
"""
from __future__ import annotations

import asyncio
import base64
import hashlib
import hmac
import json
import uuid
from datetime import datetime, timezone
from decimal import Decimal

import httpx
import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
ADMIN = "44444444-4444-4444-4444-444444444444"
MEMBER = "33333333-3333-3333-3333-333333333333"

_FIXED_RATE = Decimal("90")  # 1 USD = 90 INR, for deterministic math
_TOTAL_CENTS = 108324  # 10 credits @ $1 -> INR 1083.24


def _id() -> str:
    return str(uuid.uuid4())


def _as(user_id: str, org: str = ORG, roles: list[str] | None = None) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(
        user_id=user_id, org_id=org, roles=roles or ["org_admin"], username="u"
    )
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


@pytest.fixture(autouse=True)
def _fixed_fx(monkeypatch):
    async def fake_get_usd_rate(db, target_currency):
        rate = _FIXED_RATE if target_currency.upper() == "INR" else Decimal("0.8")
        return float(rate), "test-fixed", datetime.now(timezone.utc)

    monkeypatch.setattr("app.pricing_quote.fx.get_usd_rate", fake_get_usd_rate)
    yield


@pytest.mark.asyncio
async def test_quote_calculation_matches_worked_example(db_app):
    # 10 credits @ $1 = $10 -> INR 900 pre-uplift -> +2% uplift = 918 base ->
    # +18% GST of 918 = 165.24 -> total 1083.24
    async with _as(ADMIN) as c:
        r = await c.post("/api/v1/billing/purchases/quote", json={"credits": 10})
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["baseInr"] == "918.00"
    assert body["gstInr"] == "165.24"
    assert body["totalPayableInr"] == "1083.24"
    assert body["fxRate"] == "90.0"


@pytest.mark.asyncio
async def test_quote_rounding_is_deterministic_across_calls(db_app):
    async with _as(ADMIN) as c:
        r1 = await c.post("/api/v1/billing/purchases/quote", json={"credits": 13})
        r2 = await c.post("/api/v1/billing/purchases/quote", json={"credits": 13})
    assert r1.json()["totalPayableInr"] == r2.json()["totalPayableInr"]


@pytest.mark.asyncio
async def test_first_purchase_minimum_enforced(db_app):
    async with _as(ADMIN) as c:
        r = await c.post("/api/v1/billing/purchases", json={"credits": 5})
    assert r.status_code == 422, r.text

    async with _as(ADMIN) as c:
        r = await c.post("/api/v1/billing/purchases", json={"credits": 10})
    assert r.status_code == 201, r.text


@pytest.mark.asyncio
async def test_purchases_require_org_admin(db_app):
    async with _as(MEMBER, roles=["member"]) as c:
        r = await c.post("/api/v1/billing/purchases", json={"credits": 10})
    assert r.status_code == 403


@pytest.mark.asyncio
async def test_org_isolation_on_purchase_lookup(db_app):
    other_org = _id()
    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases",
            json={"credits": 10},
            headers={"Idempotency-Key": _id()},
        )
    purchase_id = r.json()["id"]

    async with _as(ADMIN, org=other_org) as c:
        r2 = await c.get(f"/api/v1/billing/purchases/{purchase_id}")
    assert r2.status_code == 404


@pytest.mark.asyncio
async def test_idempotency_key_reuse_returns_same_pending_purchase(db_app):
    key = _id()
    async with _as(ADMIN) as c:
        r1 = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )
        r2 = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )
    assert r1.status_code == 201, r1.text
    assert r2.status_code == 201, r2.text
    assert r1.json()["id"] == r2.json()["id"]

    async with _get_engine_conn() as conn:
        rows = (
            await conn.execute(
                text("SELECT count(*) FROM credit_purchases WHERE idempotency_key = :k"), {"k": key}
            )
        ).first()
    assert rows[0] == 1


@pytest.mark.asyncio
async def test_concurrent_same_idempotency_key_returns_one_purchase(db_app):
    """Two (or more) simultaneous initiation calls must not 500 on the unique
    index; all must observe the same purchase id."""
    key = _id()

    async with _as(ADMIN) as c:
        responses = await asyncio.gather(
            *[
                c.post(
                    "/api/v1/billing/purchases",
                    json={"credits": 10},
                    headers={"Idempotency-Key": key},
                )
                for _ in range(5)
            ]
        )

    assert all(r.status_code == 201 for r in responses), [r.text for r in responses]
    ids = {r.json()["id"] for r in responses}
    assert len(ids) == 1

    async with _get_engine_conn() as conn:
        rows = (
            await conn.execute(
                text("SELECT count(*) FROM credit_purchases WHERE idempotency_key = :k"), {"k": key}
            )
        ).first()
    assert rows[0] == 1


def _get_engine_conn():
    from app.db import get_engine

    return get_engine().begin()


def _sign(secret: str, timestamp: str, body: bytes) -> str:
    digest = hmac.new(secret.encode(), timestamp.encode() + body, hashlib.sha256).digest()
    return base64.b64encode(digest).decode()


def _now_ms() -> str:
    return str(int(datetime.now(timezone.utc).timestamp() * 1000))


async def _make_pending_purchase(
    db_app, *, status: str = "pending", org: str = ORG, credits: int = 10
) -> tuple[str, str]:
    from app.db import session

    purchase_id = _id()
    gw_order_id = f"po_{uuid.uuid4().hex[:24]}"
    async with session() as db:
        await db.execute(
            text(
                "INSERT INTO credit_purchases (id, org_id, credits, amount_cents, currency, "
                "payment_provider, status, requested_credits, gateway_order_id, "
                "total_payable_inr_cents) "
                "VALUES (:id, :org, :credits, :amount_cents, 'inr', 'cashfree', :status, "
                ":credits, :gw, :amount_cents)"
            ),
            {
                "id": purchase_id,
                "org": org,
                "credits": credits,
                "amount_cents": _TOTAL_CENTS,
                "status": status,
                "gw": gw_order_id,
            },
        )
        await db.commit()
    return purchase_id, gw_order_id


def _success_body(
    gw_order_id: str,
    *,
    amount: str | None = "1083.24",
    currency: str = "INR",
    payment_id: str | None = None,
) -> bytes:
    payment: dict = {
        "cf_payment_id": payment_id or f"pay_{uuid.uuid4().hex[:12]}",
        "payment_status": "SUCCESS",
    }
    if amount is not None:
        payment["payment_amount"] = amount
        payment["payment_currency"] = currency
    order: dict = {"order_id": gw_order_id}
    if amount is not None:
        order["order_amount"] = amount
        order["order_currency"] = currency
    return json.dumps(
        {"type": "PAYMENT_SUCCESS_WEBHOOK", "data": {"order": order, "payment": payment}}
    ).encode()


def _attempt_body(gw_order_id: str, event_type: str) -> bytes:
    return json.dumps(
        {
            "type": event_type,
            "data": {
                "order": {"order_id": gw_order_id},
                "payment": {"cf_payment_id": f"pay_{uuid.uuid4().hex[:12]}", "payment_status": "FAILED"},
            },
        }
    ).encode()


async def _post_webhook(body: bytes, secret: str = "test-secret") -> httpx.Response:
    from app.main import app

    ts = _now_ms()
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        return await c.post(
            "/webhooks/cashfree",
            content=body,
            headers={
                "x-webhook-timestamp": ts,
                "x-webhook-signature": _sign(secret, ts, body),
                "content-type": "application/json",
            },
        )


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


@pytest.mark.asyncio
async def test_invalid_webhook_signature_rejected(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    body = _success_body(gw_order_id)

    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.post(
            "/webhooks/cashfree",
            content=body,
            headers={
                "x-webhook-timestamp": _now_ms(),
                "x-webhook-signature": "not-the-right-signature",
                "content-type": "application/json",
            },
        )
    assert r.status_code == 401
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_duplicate_webhook_is_noop_and_grants_credits_once(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    body = _success_body(gw_order_id)

    r1 = await _post_webhook(body)
    r2 = await _post_webhook(body)
    assert r1.status_code == 200 and r1.json()["status"] == "completed"
    assert r2.status_code == 200 and r2.json()["status"] == "noop"

    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10  # granted exactly once


@pytest.mark.asyncio
async def test_failed_payment_attempt_then_success_grants_credits_once(db_app, monkeypatch):
    """PAYMENT_FAILED is a retryable attempt, not a terminal order outcome."""
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    failed = await _post_webhook(_attempt_body(gw_order_id, "PAYMENT_FAILED_WEBHOOK"))
    assert failed.status_code == 200
    assert failed.json()["status"] == "attempt_failed"
    assert failed.json()["purchaseStatus"] == "pending"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0

    success = await _post_webhook(_success_body(gw_order_id))
    assert success.json()["status"] == "completed"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10

    duplicate = await _post_webhook(_success_body(gw_order_id))
    assert duplicate.json()["status"] == "noop"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_user_dropped_then_success_grants_credits_once(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    dropped = await _post_webhook(_attempt_body(gw_order_id, "PAYMENT_USER_DROPPED_WEBHOOK"))
    assert dropped.json()["status"] == "attempt_failed"
    assert await _purchase_status(purchase_id) == "pending"

    success = await _post_webhook(_success_body(gw_order_id))
    assert success.json()["status"] == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_out_of_order_failed_after_success_does_not_regress(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    await _post_webhook(_success_body(gw_order_id))
    r = await _post_webhook(_attempt_body(gw_order_id, "PAYMENT_FAILED_WEBHOOK"))
    assert r.json()["status"] == "noop"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_legacy_failed_purchase_can_still_complete_on_success(db_app, monkeypatch):
    """Rows marked failed by the old buggy handler must be recoverable."""
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app, status="failed")

    r = await _post_webhook(_success_body(gw_order_id))
    assert r.json()["status"] == "completed"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_paid_amount_mismatch_does_not_grant_then_correct_amount_does(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    r = await _post_webhook(_success_body(gw_order_id, amount="1083.23"))
    assert r.status_code == 200
    assert r.json()["status"] == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0

    ok = await _post_webhook(_success_body(gw_order_id, amount="1083.24"))
    assert ok.json()["status"] == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_paid_currency_mismatch_does_not_grant(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    r = await _post_webhook(_success_body(gw_order_id, currency="USD"))
    assert r.json()["status"] == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_success_without_amount_is_not_credited(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "test-secret")
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    r = await _post_webhook(_success_body(gw_order_id, amount=None))
    assert r.json()["status"] == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_purchase_initiation_uses_gateway_idempotency_key(db_app, monkeypatch):
    from app import cashfree

    calls: list[dict] = []

    async def fake_create_order(**kwargs):
        calls.append(kwargs)
        return {"payment_session_id": "sess_1", "cf_order_id": "cf_1"}

    monkeypatch.setattr("app.config.settings.cashfree_enabled", True)
    monkeypatch.setattr("app.config.settings.cashfree_client_id", "client")
    monkeypatch.setattr("app.config.settings.cashfree_client_secret", "secret")
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "webhook")
    monkeypatch.setattr(cashfree, "create_order", fake_create_order)

    key = _id()
    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )

    assert r.status_code == 201, r.text
    assert r.json()["paymentSessionId"] == "sess_1"
    assert len(calls) == 1
    assert calls[0]["idempotency_key"] == cashfree.normalize_idempotency_key(ORG, key)


@pytest.mark.asyncio
async def test_retry_after_failed_gateway_call_reuses_order(db_app, monkeypatch):
    """A pending row with no payment session (earlier gateway failure) must
    be recoverable by retrying with the same idempotency key."""
    from app import cashfree

    key = _id()
    async with _as(ADMIN) as c:
        first = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )
    assert first.status_code == 201
    assert first.json()["paymentSessionId"] is None
    gateway_order_id = first.json()["gatewayOrderId"]

    calls: list[dict] = []

    async def fake_create_order(**kwargs):
        calls.append(kwargs)
        return {"payment_session_id": "sess_retry", "cf_order_id": "cf_retry"}

    monkeypatch.setattr("app.config.settings.cashfree_enabled", True)
    monkeypatch.setattr("app.config.settings.cashfree_client_id", "client")
    monkeypatch.setattr("app.config.settings.cashfree_client_secret", "secret")
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "webhook")
    monkeypatch.setattr(cashfree, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        second = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )

    assert second.status_code == 201, second.text
    assert second.json()["id"] == first.json()["id"]
    assert second.json()["paymentSessionId"] == "sess_retry"
    assert calls[0]["order_id"] == gateway_order_id
