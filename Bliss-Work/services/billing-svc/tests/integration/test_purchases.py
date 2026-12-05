"""Credit-purchase quote/initiation/retry/confirm + Razorpay webhook
integration tests.

FX is monkeypatched to a fixed rate (never hits the live provider in tests)
so these are deterministic; a separate unit test covers the "no fallback on
provider failure" behaviour of app/fx.py directly.
"""
from __future__ import annotations

import asyncio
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
_TOTAL_CENTS = 108324  # 10 credits @ $1 -> INR 1083.24 -> 108324 paise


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


@pytest.fixture(autouse=True)
def _razorpay_webhook_secret(monkeypatch):
    # Webhook signature verification needs this regardless of whether a
    # test also enables outbound order-creation calls.
    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "test-webhook-secret")
    # The direct webhook receiver is opt-in (the shared merchant account's webhook is AEIV's); these tests exercise it deliberately.
    monkeypatch.setattr("app.config.settings.razorpay_direct_webhook_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_key_secret", "test-key-secret")
    yield


def _enable_razorpay_gateway(monkeypatch) -> None:
    """Opt-in only -- most tests in this file never need outbound order
    creation, and `razorpay_enabled=True` with no mock would otherwise make
    `_try_create_first_order` attempt a REAL network call to Razorpay."""
    monkeypatch.setattr("app.config.settings.razorpay_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_key_id", "rzp_test_key")
    monkeypatch.setattr("app.config.settings.razorpay_purchases_enabled", True)  # the legacy credit-purchase feature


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


def _sign(secret: str, body: bytes) -> str:
    return hmac.new(secret.encode(), body, hashlib.sha256).hexdigest()


async def _make_pending_purchase(
    db_app, *, status: str = "pending", org: str = ORG, credits: int = 10, attempt_status: str = "pending"
) -> tuple[str, str]:
    from app.db import session

    purchase_id = _id()
    gw_order_id = f"order_{uuid.uuid4().hex[:18]}"
    attempt_id = _id()
    async with session() as db:
        await db.execute(
            text(
                "INSERT INTO credit_purchases (id, org_id, credits, amount_cents, currency, "
                "payment_provider, status, requested_credits, gateway_order_id, "
                "total_payable_inr_cents) "
                "VALUES (:id, :org, :credits, :amount_cents, 'inr', 'razorpay', :status, "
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
        await db.execute(
            text(
                "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, status) "
                "VALUES (:aid, :pid, :oid, :astatus)"
            ),
            {"aid": attempt_id, "pid": purchase_id, "oid": gw_order_id, "astatus": attempt_status},
        )
        await db.commit()
    return purchase_id, gw_order_id


def _captured_webhook_body(gw_order_id: str, *, amount: int | None = 108324, currency: str = "INR", payment_id: str | None = None) -> bytes:
    entity = {"id": payment_id or f"pay_{uuid.uuid4().hex[:12]}", "order_id": gw_order_id, "status": "captured"}
    if amount is not None:
        entity["amount"] = amount
        entity["currency"] = currency
    return json.dumps({"event": "payment.captured", "payload": {"payment": {"entity": entity}}}).encode()


def _failed_webhook_body(gw_order_id: str) -> bytes:
    entity = {"id": f"pay_{uuid.uuid4().hex[:12]}", "order_id": gw_order_id, "status": "failed"}
    return json.dumps({"event": "payment.failed", "payload": {"payment": {"entity": entity}}}).encode()


async def _post_webhook(body: bytes, secret: str = "test-webhook-secret") -> httpx.Response:
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        return await c.post(
            "/webhooks/razorpay",
            content=body,
            headers={"x-razorpay-signature": _sign(secret, body), "content-type": "application/json"},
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


@pytest.mark.asyncio
async def test_invalid_webhook_signature_rejected(db_app):
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    body = _captured_webhook_body(gw_order_id)

    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.post(
            "/webhooks/razorpay",
            content=body,
            headers={"x-razorpay-signature": "not-the-right-signature", "content-type": "application/json"},
        )
    assert r.status_code == 401
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_unknown_order_id_does_not_grant_credits(db_app):
    """A webhook for an order id this service never created must no-op,
    never 500, never grant."""
    body = _captured_webhook_body(f"order_{uuid.uuid4().hex[:18]}")
    r = await _post_webhook(body)
    assert r.status_code == 200
    assert r.json()["status"] == "ignored"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_duplicate_webhook_is_noop_and_grants_credits_once(db_app):
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    body = _captured_webhook_body(gw_order_id)

    r1 = await _post_webhook(body)
    r2 = await _post_webhook(body)
    assert r1.status_code == 200 and r1.json()["status"] == "completed"
    assert r2.status_code == 200 and r2.json()["status"] == "noop"

    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10  # granted exactly once
    assert await _attempt_status(gw_order_id) == "captured"


@pytest.mark.asyncio
async def test_failed_payment_attempt_then_success_grants_credits_once(db_app):
    """payment.failed is a retryable attempt, not a terminal purchase outcome."""
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    failed = await _post_webhook(_failed_webhook_body(gw_order_id))
    assert failed.status_code == 200
    assert failed.json()["status"] == "attempt_failed"
    assert failed.json()["purchaseStatus"] == "pending"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _attempt_status(gw_order_id) == "failed"
    assert await _balance() == 0

    success = await _post_webhook(_captured_webhook_body(gw_order_id))
    assert success.json()["status"] == "completed"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10

    duplicate = await _post_webhook(_captured_webhook_body(gw_order_id))
    assert duplicate.json()["status"] == "noop"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_out_of_order_failed_after_success_does_not_regress(db_app):
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    await _post_webhook(_captured_webhook_body(gw_order_id))
    r = await _post_webhook(_failed_webhook_body(gw_order_id))
    assert r.json()["status"] == "noop"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_paid_amount_mismatch_does_not_grant_then_correct_amount_does(db_app):
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    r = await _post_webhook(_captured_webhook_body(gw_order_id, amount=108323))
    assert r.status_code == 200
    assert r.json()["status"] == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0

    ok = await _post_webhook(_captured_webhook_body(gw_order_id, amount=108324))
    assert ok.json()["status"] == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_paid_currency_mismatch_does_not_grant(db_app):
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    r = await _post_webhook(_captured_webhook_body(gw_order_id, currency="USD"))
    assert r.json()["status"] == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_success_without_amount_is_not_credited(db_app):
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    r = await _post_webhook(_captured_webhook_body(gw_order_id, amount=None))
    assert r.json()["status"] == "amount_mismatch"
    assert await _purchase_status(purchase_id) == "pending"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_late_capture_on_superseded_order_still_settles(db_app):
    """The core F1-analogue for Razorpay: order A superseded by retry-created
    order B, then A's capture arrives late. It must still resolve to the
    purchase and settle it (credit_purchase_attempts, not the purchase's
    current gateway_order_id, is what makes this possible)."""
    purchase_id, order_a = await _make_pending_purchase(db_app)

    from app.db import session

    order_b = f"order_{uuid.uuid4().hex[:18]}"
    attempt_b = _id()
    async with session() as db:
        await db.execute(
            text("UPDATE credit_purchase_attempts SET status = 'superseded', superseded_at = now() WHERE gateway_order_id = :oid"),
            {"oid": order_a},
        )
        await db.execute(
            text(
                "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, status) "
                "VALUES (:aid, :pid, :oid, 'pending')"
            ),
            {"aid": attempt_b, "pid": purchase_id, "oid": order_b},
        )
        await db.execute(
            text("UPDATE credit_purchases SET gateway_order_id = :oid WHERE id = :id"),
            {"oid": order_b, "id": purchase_id},
        )
        await db.commit()

    # order A's (superseded) capture arrives late.
    r = await _post_webhook(_captured_webhook_body(order_a))
    assert r.status_code == 200
    assert r.json()["status"] == "completed"
    assert await _purchase_status(purchase_id) == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_double_capture_emits_distinct_structured_log_event(db_app, monkeypatch):
    """Two different orders for one purchase both capturing is a REAL double
    charge -- credits must still be granted at most once, AND it must emit a
    genuinely distinct purchase_double_capture_detected structured error,
    verified directly against the logging call (not a balance side-effect,
    and not a best-effort caplog guess that may never actually capture
    structlog output in this image)."""
    from app import purchase_attempts
    from unittest.mock import MagicMock

    fake_log = MagicMock()
    monkeypatch.setattr(purchase_attempts, "log", fake_log)

    purchase_id, order_a = await _make_pending_purchase(db_app)

    from app.db import session

    order_b = f"order_{uuid.uuid4().hex[:18]}"
    attempt_b = _id()
    async with session() as db:
        await db.execute(
            text("UPDATE credit_purchase_attempts SET status = 'superseded', superseded_at = now() WHERE gateway_order_id = :oid"),
            {"oid": order_a},
        )
        await db.execute(
            text(
                "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, status) "
                "VALUES (:aid, :pid, :oid, 'pending')"
            ),
            {"aid": attempt_b, "pid": purchase_id, "oid": order_b},
        )
        await db.execute(
            text("UPDATE credit_purchases SET gateway_order_id = :oid WHERE id = :id"),
            {"oid": order_b, "id": purchase_id},
        )
        await db.commit()

    first = await _post_webhook(_captured_webhook_body(order_b))
    assert first.json()["status"] == "completed"
    assert await _balance() == 10
    fake_log.error.assert_not_called()  # the FIRST real capture is not a "double" anything

    second = await _post_webhook(_captured_webhook_body(order_a))
    assert second.json()["status"] == "noop"
    assert await _balance() == 10  # never granted twice

    fake_log.error.assert_called_once()
    event, kwargs = fake_log.error.call_args[0][0], fake_log.error.call_args[1]
    assert event == "purchase_double_capture_detected"
    assert kwargs["purchase_id"] == purchase_id
    assert kwargs["settled_order_id"] == order_b
    assert kwargs["duplicate_order_id"] == order_a
    # No secrets, signatures, or raw payment payloads in the event.
    assert set(kwargs.keys()) == {"purchase_id", "settled_order_id", "duplicate_order_id"}


async def test_ordinary_duplicate_webhook_never_triggers_double_capture_log(db_app, monkeypatch):
    """The exact same order delivering `payment.captured` twice (a normal
    at-least-once webhook redelivery) must NOT be misclassified as a double
    capture -- it's the same money, same order, reported twice."""
    from app import purchase_attempts
    from unittest.mock import MagicMock

    fake_log = MagicMock()
    monkeypatch.setattr(purchase_attempts, "log", fake_log)

    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    body = _captured_webhook_body(gw_order_id)

    r1 = await _post_webhook(body)
    r2 = await _post_webhook(body)
    assert r1.json()["status"] == "completed"
    assert r2.json()["status"] == "noop"
    assert await _balance() == 10
    fake_log.error.assert_not_called()


@pytest.mark.asyncio
async def test_purchase_initiation_creates_first_order_via_razorpay(db_app, monkeypatch):
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    calls: list[dict] = []

    async def fake_create_order(**kwargs):
        calls.append(kwargs)
        return {"id": "order_fake1"}

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    key = _id()
    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )

    assert r.status_code == 201, r.text
    assert r.json()["gatewayOrderId"] == "order_fake1"
    assert r.json()["razorpayKeyId"] == "rzp_test_key"
    assert len(calls) == 1
    assert calls[0]["amount_paise"] == _TOTAL_CENTS


@pytest.mark.asyncio
async def test_retry_after_failed_gateway_call_creates_first_order_on_replay(db_app, monkeypatch):
    """A pending row with no order yet (earlier gateway failure/disabled
    gateway) must be recoverable by replaying the same idempotency key --
    this is still the FIRST order, not a retry-after-failed-attempt."""
    from app import razorpay

    monkeypatch.setattr("app.config.settings.razorpay_enabled", False)
    key = _id()
    async with _as(ADMIN) as c:
        first = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )
    assert first.status_code == 201
    assert first.json()["gatewayOrderId"] is None

    async def fake_create_order(**kwargs):
        return {"id": "order_fake2"}

    _enable_razorpay_gateway(monkeypatch)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        second = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}
        )

    assert second.status_code == 201, second.text
    assert second.json()["id"] == first.json()["id"]
    assert second.json()["gatewayOrderId"] == "order_fake2"


@pytest.mark.asyncio
async def test_retry_refused_when_current_attempt_not_confirmed_failed(db_app, monkeypatch):
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "authorized"}]  # not failed -- Razorpay would reject a retry too

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert r.status_code == 409


@pytest.mark.asyncio
async def test_retry_refused_on_browser_dismissal_with_zero_attempts(db_app, monkeypatch):
    """A browser-side dismiss/cancel is NOT authoritative evidence of
    failure -- with zero real payment attempts against the order, retry
    must be refused (the existing order/checkout is still perfectly usable)."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return []  # nothing was ever attempted server-side

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert r.status_code == 409


@pytest.mark.asyncio
async def test_retry_creates_new_order_after_confirmed_failure(db_app, monkeypatch):
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "failed"}]

    async def fake_create_order(**kwargs):
        return {"id": "order_retry1"}

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert r.status_code == 200, r.text
    assert r.json()["gatewayOrderId"] == "order_retry1"
    assert await _attempt_status(gw_order_id) == "superseded"
    assert await _attempt_status("order_retry1") == "pending"


@pytest.mark.asyncio
async def test_concurrent_retries_create_only_one_new_order(db_app, monkeypatch):
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "failed"}]

    calls = 0

    async def fake_create_order(**kwargs):
        nonlocal calls
        calls += 1
        await asyncio.sleep(0.05)
        return {"id": f"order_retry_{calls}"}

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        responses = await asyncio.gather(
            c.post(f"/api/v1/billing/purchases/{purchase_id}/retry"),
            c.post(f"/api/v1/billing/purchases/{purchase_id}/retry"),
        )

    statuses = sorted(r.status_code for r in responses)
    assert statuses == [200, 409], [r.text for r in responses]
    assert calls == 1


@pytest.mark.asyncio
async def test_confirm_endpoint_never_grants_on_signature_alone(db_app, monkeypatch):
    """Checkout confirmation must independently verify a CAPTURED payment
    from Razorpay before settling -- a valid signature alone must not
    grant credits."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    payment_id = "pay_confirm1"
    signature = razorpay.verify_checkout_signature  # noqa: F841 (documents intent below)
    sig = __import__("hmac").new(b"test-key-secret", f"{gw_order_id}|{payment_id}".encode(), __import__("hashlib").sha256).hexdigest()

    async def fake_get_payment(pid):
        return {"id": payment_id, "order_id": gw_order_id, "status": "authorized", "amount": _TOTAL_CENTS, "currency": "INR"}

    monkeypatch.setattr(razorpay, "get_payment", fake_get_payment)

    async with _as(ADMIN) as c:
        r = await c.post(
            f"/api/v1/billing/purchases/{purchase_id}/confirm",
            json={"razorpayOrderId": gw_order_id, "razorpayPaymentId": payment_id, "razorpaySignature": sig},
        )
    assert r.status_code == 200
    assert r.json()["status"] == "pending"  # NOT completed -- not captured yet
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_confirm_endpoint_settles_on_verified_captured_payment(db_app, monkeypatch):
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    payment_id = "pay_confirm2"
    sig = __import__("hmac").new(b"test-key-secret", f"{gw_order_id}|{payment_id}".encode(), __import__("hashlib").sha256).hexdigest()

    async def fake_get_payment(pid):
        return {"id": payment_id, "order_id": gw_order_id, "status": "captured", "amount": _TOTAL_CENTS, "currency": "INR"}

    monkeypatch.setattr(razorpay, "get_payment", fake_get_payment)

    async with _as(ADMIN) as c:
        r = await c.post(
            f"/api/v1/billing/purchases/{purchase_id}/confirm",
            json={"razorpayOrderId": gw_order_id, "razorpayPaymentId": payment_id, "razorpaySignature": sig},
        )
    assert r.status_code == 200, r.text
    assert r.json()["status"] == "completed"
    assert await _balance() == 10


@pytest.mark.asyncio
async def test_confirm_endpoint_rejects_tampered_signature(db_app):
    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    async with _as(ADMIN) as c:
        r = await c.post(
            f"/api/v1/billing/purchases/{purchase_id}/confirm",
            json={"razorpayOrderId": gw_order_id, "razorpayPaymentId": "pay_x", "razorpaySignature": "tampered"},
        )
    assert r.status_code == 401
    assert await _balance() == 0


async def _ambiguous_attempt_for(purchase_id: str):
    from app.db import session

    async with session() as db:
        row = (
            await db.execute(
                text(
                    "SELECT * FROM credit_purchase_attempts WHERE purchase_id = :pid "
                    "AND gateway_order_id IS NULL ORDER BY created_at DESC LIMIT 1"
                ),
                {"pid": purchase_id},
            )
        ).first()
    return row


@pytest.mark.asyncio
async def test_ambiguous_timeout_then_recovery_lookup_also_errors_persists_receipt(db_app, monkeypatch):
    """P0 regression: create_order times out, AND the recovery lookup
    itself errors. The receipt must be durably persisted (not discarded),
    no order/credits exist, and the purchase stays cleanly pending."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)

    async def fake_create_order(**kwargs):
        raise httpx.ReadTimeout("boom")

    async def fake_find_order_by_receipt(receipt):
        raise httpx.ConnectError("also broken")

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt)

    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": _id()}
        )
    assert r.status_code == 201, r.text
    assert r.json()["gatewayOrderId"] is None

    attempt = await _ambiguous_attempt_for(r.json()["id"])
    assert attempt is not None
    assert attempt.pending_receipt  # durably persisted, not discarded
    assert attempt.gateway_order_id is None
    assert attempt.status == "pending"
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_ambiguous_timeout_then_recovery_lookup_returns_none(db_app, monkeypatch):
    """create_order times out, recovery lookup runs cleanly but finds
    nothing (order genuinely never reached Razorpay, or not yet visible) --
    must be treated as unresolved, not as proof of failure, and no credits
    or second order appear."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)

    async def fake_create_order(**kwargs):
        raise httpx.ReadTimeout("boom")

    calls: list[str] = []

    async def fake_find_order_by_receipt(receipt):
        calls.append(receipt)
        return None

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt)

    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": _id()}
        )
    assert r.json()["gatewayOrderId"] is None
    assert len(calls) == 1
    attempt = await _ambiguous_attempt_for(r.json()["id"])
    assert attempt.pending_receipt == calls[0]
    assert await _balance() == 0


@pytest.mark.asyncio
async def test_subsequent_replay_reuses_same_receipt_not_a_new_one(db_app, monkeypatch):
    """A later idempotency-key replay, while the first attempt is still
    ambiguous, must retry with the SAME persisted receipt -- never mint a
    second one (which would risk a genuinely duplicate order)."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    receipts_seen: list[str] = []

    async def fake_create_order_times_out(**kwargs):
        receipts_seen.append(kwargs["receipt"])
        raise httpx.ReadTimeout("boom")

    async def fake_find_order_by_receipt_none(receipt):
        return None

    monkeypatch.setattr(razorpay, "create_order", fake_create_order_times_out)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt_none)

    key = _id()
    async with _as(ADMIN) as c:
        first = await c.post("/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key})
        second = await c.post("/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key})

    assert first.json()["id"] == second.json()["id"]
    assert len(receipts_seen) == 2
    assert receipts_seen[0] == receipts_seen[1]  # same receipt reused, not a fresh one

    # Only ONE ambiguous attempt row exists -- not two.
    from app.db import session

    async with session() as db:
        count = (
            await db.execute(
                text("SELECT count(*) FROM credit_purchase_attempts WHERE purchase_id = :pid"),
                {"pid": first.json()["id"]},
            )
        ).first()
    assert count[0] == 1


@pytest.mark.asyncio
async def test_recovery_later_discovers_order_and_persists_mapping(db_app, monkeypatch):
    """The receipt was persisted on an earlier ambiguous attempt; a later
    call (e.g. an idempotency-key replay, or reconciliation) discovers the
    order and backfills the mapping -- never creating a second order. This
    exercises the duplicate-receipt-rejection recovery path specifically:
    Razorpay itself confirms the earlier remote creation succeeded."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)

    async def fake_create_order_times_out(**kwargs):
        raise httpx.ReadTimeout("boom")

    async def fake_find_order_by_receipt_none(receipt):
        return None

    monkeypatch.setattr(razorpay, "create_order", fake_create_order_times_out)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt_none)

    key = _id()
    async with _as(ADMIN) as c:
        first = await c.post("/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key})
    purchase_id = first.json()["id"]
    attempt = await _ambiguous_attempt_for(purchase_id)
    receipt = attempt.pending_receipt

    # The remote order did in fact get created on the first (ambiguous)
    # attempt -- Razorpay now rejects a second create_order call with the
    # same receipt, which is itself the recovery signal.
    async def fake_create_order_duplicate(**kwargs):
        assert kwargs["receipt"] == receipt  # the SAME receipt was reused
        raise razorpay.RazorpayApiError(400, '{"error":{"description":"receipt already exists","field":"receipt"}}')

    async def fake_find_order_by_receipt_found(r):
        assert r == receipt
        return {"id": "order_recovered_1"}

    monkeypatch.setattr(razorpay, "create_order", fake_create_order_duplicate)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt_found)

    async with _as(ADMIN) as c:
        second = await c.post("/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key})

    assert second.json()["gatewayOrderId"] == "order_recovered_1"
    # Only one attempt/order ever exists for this purchase.
    from app.db import session

    async with session() as db:
        count = (
            await db.execute(
                text("SELECT count(*) FROM credit_purchase_attempts WHERE purchase_id = :pid"),
                {"pid": purchase_id},
            )
        ).first()
    assert count[0] == 1


@pytest.mark.asyncio
async def test_concurrent_first_order_requests_create_only_one_order(db_app, monkeypatch):
    """P1 regression: concurrent requests for the SAME idempotency key must
    not both call create_order for the same purchase's first attempt."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    calls = 0

    async def fake_create_order(**kwargs):
        nonlocal calls
        calls += 1
        await asyncio.sleep(0.05)
        return {"id": f"order_first_{calls}"}

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    key = _id()
    async with _as(ADMIN) as c:
        responses = await asyncio.gather(
            c.post("/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}),
            c.post("/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": key}),
        )

    assert all(r.status_code == 201 for r in responses), [r.text for r in responses]
    ids = {r.json()["id"] for r in responses}
    assert len(ids) == 1
    assert calls == 1


@pytest.mark.asyncio
async def test_connect_error_on_retry_is_treated_as_definite_not_ambiguous(db_app, monkeypatch):
    """A pre-request connection failure (never reached Razorpay) must be
    distinguished from an ambiguous timeout -- no recovery lookup is
    needed, and the next attempt with the same receipt creates the order
    for real."""
    from app import razorpay

    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "failed"}]

    lookup_calls = 0

    async def fake_find_order_by_receipt(receipt):
        nonlocal lookup_calls
        lookup_calls += 1
        return None

    connect_error_raised = {"count": 0}

    async def fake_create_order(**kwargs):
        connect_error_raised["count"] += 1
        if connect_error_raised["count"] == 1:
            raise httpx.ConnectError("never reached razorpay")
        return {"id": "order_after_connect_error"}

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        first = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert first.status_code == 503
    assert lookup_calls == 0  # a definite connect failure skips the recovery lookup entirely

    async with _as(ADMIN) as c:
        second = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert second.status_code == 200, second.text
    assert second.json()["gatewayOrderId"] == "order_after_connect_error"


@pytest.mark.asyncio
async def test_non_timeout_http_error_on_retry_is_handled_safely(db_app, monkeypatch):
    """A generic (non-timeout) httpx.HTTPError during retry's create_order
    call must produce a safe response, not an unhandled 500, and must still
    attempt recovery since it's ambiguous (not a definite connect failure)."""
    from app import razorpay

    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "failed"}]

    async def fake_create_order(**kwargs):
        raise httpx.RemoteProtocolError("server disconnected")

    lookup_calls = 0

    async def fake_find_order_by_receipt(receipt):
        nonlocal lookup_calls
        lookup_calls += 1
        return None

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert r.status_code == 503  # safe response, not a 500
    assert lookup_calls == 1  # ambiguous -- recovery WAS attempted


@pytest.mark.asyncio
async def test_retry_authorized_when_all_payments_refunded(db_app, monkeypatch):
    """A payment that captured then was refunded means THIS order can never
    capture again (Razorpay: an order stays 'paid' forever once a payment
    on it is captured, refunded or not) -- a brand-new order is required
    and must be authorized, exactly like an ordinary failure."""
    from app import razorpay

    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "refunded"}]

    async def fake_create_order(**kwargs):
        return {"id": "order_after_refund"}

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert r.status_code == 200, r.text
    assert r.json()["gatewayOrderId"] == "order_after_refund"


@pytest.mark.asyncio
async def test_retry_refused_when_refunded_mixed_with_authorized(db_app, monkeypatch):
    """A `refunded` entry alongside a still-`authorized` one must NOT
    authorize a retry -- the attempt might still succeed via the
    authorized payment, so no new order may be created."""
    from app import razorpay

    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "refunded"}, {"status": "authorized"}]

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert r.status_code == 409


@pytest.mark.asyncio
async def test_reconciliation_resolves_ambiguous_order_creation(db_app, monkeypatch):
    """The durable, retryable half of the P0 fix: reconciliation finds an
    ambiguous attempt (no gateway_order_id yet) old enough to recheck, and
    backfills it once Razorpay confirms the order exists -- WITHOUT ever
    calling create_order again."""
    from app import razorpay, reconciliation
    from app.db import session

    _enable_razorpay_gateway(monkeypatch)

    async def fake_create_order(**kwargs):
        raise httpx.ReadTimeout("boom")

    async def fake_find_order_by_receipt_none(receipt):
        return None

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt_none)

    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": _id()}
        )
    purchase_id = r.json()["id"]
    assert r.json()["gatewayOrderId"] is None

    # Backdate the ambiguous attempt past the grace period so reconciliation
    # will actually look at it.
    async with session() as db:
        await db.execute(
            text("UPDATE credit_purchase_attempts SET created_at = now() - interval '10 minutes' WHERE purchase_id = :pid"),
            {"pid": purchase_id},
        )
        await db.commit()

    async def fake_find_order_by_receipt_found(receipt):
        return {"id": "order_reconciled_1"}

    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt_found)

    results = await reconciliation.resolve_ambiguous_order_creations(session)
    assert any(res.action == "order_recovered" and res.gateway_order_id == "order_reconciled_1" for res in results)

    async with session() as db:
        row = (await db.execute(text("SELECT gateway_order_id FROM credit_purchases WHERE id = :id"), {"id": purchase_id})).first()
    assert row.gateway_order_id == "order_reconciled_1"


async def _checked_out_connections() -> int:
    from app.db import get_engine

    pool = get_engine().pool
    return pool.checkedout()


@pytest.mark.asyncio
async def test_first_order_creation_holds_no_ordinary_session_during_gateway_call(db_app, monkeypatch):
    """Resource-lifecycle regression: at most ONE pooled connection (the
    dedicated advisory-lock connection) may be checked out while
    razorpay.create_order is actually running -- an ordinary SQLAlchemy
    session must already be closed by then."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    observed: list[int] = []

    async def fake_create_order(**kwargs):
        observed.append(await _checked_out_connections())
        return {"id": "order_lifecycle_1"}

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": _id()}
        )
    assert r.status_code == 201, r.text
    assert observed == [1]  # exactly the advisory-lock connection -- no ordinary session held


@pytest.mark.asyncio
async def test_first_order_creation_holds_no_ordinary_session_during_recovery_lookup(db_app, monkeypatch):
    """Same guarantee for the recovery lookup (find_order_by_receipt),
    which runs after an ambiguous create_order failure."""
    from app import razorpay

    _enable_razorpay_gateway(monkeypatch)
    observed: list[int] = []

    async def fake_create_order(**kwargs):
        raise httpx.ReadTimeout("boom")

    async def fake_find_order_by_receipt(receipt):
        observed.append(await _checked_out_connections())
        return {"id": "order_lifecycle_2"}

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)
    monkeypatch.setattr(razorpay, "find_order_by_receipt", fake_find_order_by_receipt)

    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": _id()}
        )
    assert r.status_code == 201, r.text
    assert r.json()["gatewayOrderId"] == "order_lifecycle_2"
    assert observed == [1]  # advisory-lock connection only, no ordinary session


@pytest.mark.asyncio
async def test_retry_holds_no_ordinary_session_during_gateway_call(db_app, monkeypatch):
    """Same resource-lifecycle guarantee for the explicit /retry endpoint."""
    from app import razorpay

    purchase_id, gw_order_id = await _make_pending_purchase(db_app)
    observed: list[int] = []

    async def fake_list_payments(order_id):
        return [{"status": "failed"}]

    async def fake_create_order(**kwargs):
        observed.append(await _checked_out_connections())
        return {"id": "order_lifecycle_retry"}

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")
    assert r.status_code == 200, r.text
    assert observed == [1]


@pytest.mark.asyncio
async def test_order_result_persisted_with_fresh_session_after_gateway_call(db_app, monkeypatch):
    """The resolved order id must be visible under a NEW session opened
    after the gateway call returns, not the (already-closed) one used to
    persist the pending attempt beforehand."""
    from app import razorpay
    from app.db import session as session_factory

    _enable_razorpay_gateway(monkeypatch)
    opened_sessions: list[object] = []
    real_session = session_factory

    async def fake_create_order(**kwargs):
        # No session should be open right now -- opening and immediately
        # closing one here must not interfere with the caller's own
        # phase-3 session afterward.
        return {"id": "order_fresh_session"}

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": _id()}
        )
    assert r.json()["gatewayOrderId"] == "order_fresh_session"

    # Independently re-read via a brand-new session to confirm durability.
    async with real_session() as db:
        row = (
            await db.execute(text("SELECT gateway_order_id FROM credit_purchases WHERE id = :id"), {"id": r.json()["id"]})
        ).first()
    assert row.gateway_order_id == "order_fresh_session"


@pytest.mark.asyncio
async def test_state_change_during_gateway_call_is_safely_rechecked(db_app, monkeypatch):
    """If the purchase gets settled (via webhook, on a DIFFERENT/superseded
    attempt) while a retry's create_order call is still in flight,
    credit_purchases.gateway_order_id must NOT be overwritten once the new
    order resolves -- the purchase is already done."""
    from app import razorpay
    from app.db import session as session_factory

    purchase_id, gw_order_id = await _make_pending_purchase(db_app)

    async def fake_list_payments(order_id):
        return [{"status": "failed"}]

    async def fake_create_order(**kwargs):
        # Simulate a webhook settling the purchase via a DIFFERENT order
        # while this (the retry's) HTTP call is "in flight".
        async with session_factory() as db:
            await db.execute(text("UPDATE credit_purchases SET status = 'completed' WHERE id = :id"), {"id": purchase_id})
            await db.commit()
        return {"id": "order_too_late"}

    monkeypatch.setattr(razorpay, "list_order_payments", fake_list_payments)
    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    async with _as(ADMIN) as c:
        r = await c.post(f"/api/v1/billing/purchases/{purchase_id}/retry")

    # The retry's own order was still recorded in the attempts table...
    assert await _attempt_status("order_too_late") == "pending"
    # ...but credit_purchases itself was never clobbered back to "pending"
    # semantics, and its gateway_order_id was never overwritten with the
    # too-late order.
    async with session_factory() as db:
        row = (await db.execute(text("SELECT status, gateway_order_id FROM credit_purchases WHERE id = :id"), {"id": purchase_id})).first()
    assert row.status == "completed"
    assert row.gateway_order_id != "order_too_late"


@pytest.mark.asyncio
async def test_unlock_failure_does_not_raise_and_releases_connection(db_app):
    """P2 regression: _release_order_lock must not raise even when its
    dedicated connection is already dead (e.g. dropped mid-request) -- this
    must never override a caller's real result with an unhandled 500."""
    from app import purchase_order_orchestration as orchestration_module

    pid = _id()
    claim = await orchestration_module._claim_order_lock(pid)
    assert claim is not None
    await claim.close()  # simulate the connection dying underneath it

    # Must not raise.
    await orchestration_module._release_order_lock(claim, pid)

    # The advisory lock itself must not be leaked: a fresh claim for the
    # SAME purchase id must succeed (Postgres released it when the backend
    # connection that held it closed).
    second_claim = await orchestration_module._claim_order_lock(pid)
    assert second_claim is not None
    await orchestration_module._release_order_lock(second_claim, pid)


@pytest.mark.asyncio
async def test_unlock_failure_does_not_mask_successful_result(db_app, monkeypatch):
    """A broken unlock connection must not affect a request's own outcome
    -- the lock's internal failure is logged and swallowed, never
    propagated as the endpoint's response."""
    from app import razorpay
    from app import purchase_order_orchestration as orchestration_module

    _enable_razorpay_gateway(monkeypatch)

    async def fake_create_order(**kwargs):
        return {"id": "order_survives_unlock_failure"}

    monkeypatch.setattr(razorpay, "create_order", fake_create_order)

    real_release = orchestration_module._release_order_lock

    async def flaky_release(conn, purchase_id):
        await conn.close()  # connection already gone by the time we try to unlock
        await real_release(conn, purchase_id)  # must swallow the resulting error

    monkeypatch.setattr(orchestration_module, "_release_order_lock", flaky_release)

    async with _as(ADMIN) as c:
        r = await c.post(
            "/api/v1/billing/purchases", json={"credits": 10}, headers={"Idempotency-Key": _id()}
        )
    assert r.status_code == 201, r.text
    assert r.json()["gatewayOrderId"] == "order_survives_unlock_failure"
