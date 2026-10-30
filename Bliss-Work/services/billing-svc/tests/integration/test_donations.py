from __future__ import annotations

import asyncio
from datetime import datetime, timezone
from decimal import Decimal

import httpx
import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
MEMBER = "33333333-3333-3333-3333-333333333333"


def _as(user_id: str = MEMBER, roles: list[str] | None = None) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(
        user_id=user_id,
        org_id=ORG,
        roles=roles or ["member"],
        username="member",
    )
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


@pytest.fixture(autouse=True)
def _gateway_settings(monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "razorpay_enabled", True)
    monkeypatch.setattr(settings, "razorpay_key_id", "rzp_test_key")
    monkeypatch.setattr(settings, "razorpay_key_secret", "test-key-secret")
    monkeypatch.setattr(settings, "razorpay_webhook_secret", "test-webhook-secret")

    async def fixed_fx(db, target_currency):
        return 90.0, "test-fixed", datetime.now(timezone.utc)

    monkeypatch.setattr("app.routes.donations.pricing_quote.fx.get_usd_rate", fixed_fx)


@pytest.mark.asyncio
@pytest.mark.parametrize("amount", [0, -1, 0.99, 1.001, 1_000_000.01])
async def test_donation_rejects_invalid_or_unsupported_amounts(db_app, amount):
    async with _as() as client:
        response = await client.post("/api/v1/billing/donations", json={"amountUsd": amount})
    assert response.status_code == 422


@pytest.mark.asyncio
async def test_member_can_donate_with_shared_gateway_without_receiving_credits(db_app, monkeypatch):
    created_orders = []

    async def create_order(*, amount_paise, receipt, notes=None):
        created_orders.append((amount_paise, receipt, notes))
        return {"id": "order_donation_1", "amount": amount_paise, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)

    async with _as() as client:
        response = await client.post(
            "/api/v1/billing/donations",
            json={"amountUsd": "5.00"},
            headers={"Idempotency-Key": "member-donation-5"},
        )

    assert response.status_code == 201, response.text
    result = response.json()
    assert result["amountUsd"] == "5.00"
    assert result["amountInrPaise"] == 45_000
    assert result["gatewayOrderId"] == "order_donation_1"
    assert result["razorpayKeyId"] == "rzp_test_key"
    assert len(created_orders) == 1
    assert created_orders[0][0] == 45_000
    assert created_orders[0][2] == {"donation_id": result["id"]}

    from app.db import get_engine

    async with get_engine().connect() as conn:
        donations = (await conn.execute(text("SELECT count(*) FROM support_donations"))).scalar_one()
        purchases = (await conn.execute(text("SELECT count(*) FROM credit_purchases"))).scalar_one()
    assert donations == 1
    assert purchases == 0


@pytest.mark.asyncio
async def test_donation_idempotency_reuses_same_order(db_app, monkeypatch):
    calls = 0

    async def create_order(*, amount_paise, receipt, notes=None):
        nonlocal calls
        calls += 1
        return {"id": "order_donation_same", "amount": amount_paise, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    headers = {"Idempotency-Key": "same-donation"}
    async with _as() as client:
        first = await client.post("/api/v1/billing/donations", json={"amountUsd": 10}, headers=headers)
        second = await client.post("/api/v1/billing/donations", json={"amountUsd": 10}, headers=headers)

    assert first.status_code == second.status_code == 201
    assert first.json()["id"] == second.json()["id"]
    assert calls == 1


@pytest.mark.asyncio
async def test_gateway_failure_is_reported_and_same_donation_can_be_retried(db_app, monkeypatch):
    calls = 0

    async def create_order(*, amount_paise, receipt, notes=None):
        nonlocal calls
        calls += 1
        if calls == 1:
            from app.razorpay import RazorpayApiError

            raise RazorpayApiError(502, "gateway unavailable")
        return {"id": "order_after_retry", "amount": amount_paise, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    headers = {"Idempotency-Key": "retry-donation"}
    async with _as() as client:
        failed = await client.post("/api/v1/billing/donations", json={"amountUsd": 1}, headers=headers)
        retried = await client.post("/api/v1/billing/donations", json={"amountUsd": 1}, headers=headers)

    assert failed.status_code == 502
    assert retried.status_code == 201, retried.text
    assert retried.json()["gatewayOrderId"] == "order_after_retry"
    assert calls == 2


@pytest.mark.asyncio
async def test_donation_confirmation_requires_matching_captured_payment(db_app, monkeypatch):
    async def create_order(*, amount_paise, receipt, notes=None):
        return {"id": "order_donation_confirm", "amount": amount_paise, "currency": "INR"}

    async def get_payment(payment_id):
        return {
            "id": payment_id,
            "order_id": "order_donation_confirm",
            "status": "captured",
            "amount": 45_000,
            "currency": "INR",
        }

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    monkeypatch.setattr("app.routes.donation_confirmation.razorpay.get_payment", get_payment)
    monkeypatch.setattr(
        "app.routes.donation_confirmation.razorpay.verify_checkout_signature",
        lambda **kwargs: kwargs["signature"] == "valid",
    )

    async with _as() as client:
        initiated = await client.post(
            "/api/v1/billing/donations",
            json={"amountUsd": 5},
            headers={"Idempotency-Key": "confirm-donation"},
        )
        donation_id = initiated.json()["id"]
        wrong_order = await client.post(
            f"/api/v1/billing/donations/{donation_id}/confirm",
            json={
                "razorpayOrderId": "some-other-order",
                "razorpayPaymentId": "payment-1",
                "razorpaySignature": "valid",
            },
        )
        invalid_signature = await client.post(
            f"/api/v1/billing/donations/{donation_id}/confirm",
            json={
                "razorpayOrderId": "order_donation_confirm",
                "razorpayPaymentId": "payment-1",
                "razorpaySignature": "invalid",
            },
        )
        confirmed = await client.post(
            f"/api/v1/billing/donations/{donation_id}/confirm",
            json={
                "razorpayOrderId": "order_donation_confirm",
                "razorpayPaymentId": "payment-1",
                "razorpaySignature": "valid",
            },
        )

    assert wrong_order.status_code == 409
    assert invalid_signature.status_code == 401
    assert confirmed.status_code == 200, confirmed.text
    assert confirmed.json()["status"] == "completed"


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "amount_usd,rate,expected_paise",
    [
        ("5.00", 90.0, 45_000),
        ("1.00", 83.335, 8_334),  # 83.335 rounds half-up to 83.34, not binary-float's 83.335000000000001 artifact
        ("3.33", 10.0, 3_330),  # exercises the Decimal path with a non-trivial fractional USD amount
    ],
)
async def test_donation_fx_math_uses_decimal_rounding(db_app, monkeypatch, amount_usd, rate, expected_paise):
    async def fixed_fx(db, target_currency):
        return rate, "test-fixed", datetime.now(timezone.utc)

    monkeypatch.setattr("app.routes.donations.pricing_quote.fx.get_usd_rate", fixed_fx)

    async def create_order(*, amount_paise, receipt, notes=None):
        return {"id": f"order_{amount_paise}", "amount": amount_paise, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)

    async with _as() as client:
        response = await client.post(
            "/api/v1/billing/donations",
            json={"amountUsd": amount_usd},
            headers={"Idempotency-Key": f"decimal-{amount_usd}-{rate}"},
        )

    assert response.status_code == 201, response.text
    assert response.json()["amountInrPaise"] == expected_paise


@pytest.mark.asyncio
async def test_concurrent_requests_same_idempotency_key_create_one_order(db_app, monkeypatch):
    calls = 0
    release_first_call = asyncio.Event()
    second_call_started = asyncio.Event()

    async def create_order(*, amount_paise, receipt, notes=None):
        nonlocal calls
        calls += 1
        if calls == 1:
            second_call_started.set()
            # Give a concurrent second request a chance to reach create_order
            # too, so the advisory lock (not just the DB upsert) is what's
            # actually under test.
            await asyncio.sleep(0.05)
        return {"id": "order_concurrent", "amount": amount_paise, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    headers = {"Idempotency-Key": "concurrent-donation"}

    async with _as() as client:
        responses = await asyncio.gather(
            client.post("/api/v1/billing/donations", json={"amountUsd": 7}, headers=headers),
            client.post("/api/v1/billing/donations", json={"amountUsd": 7}, headers=headers),
        )

    assert all(r.status_code == 201 for r in responses), [r.text for r in responses]
    ids = {r.json()["id"] for r in responses}
    assert len(ids) == 1
    # The lock serializes order creation; the request that loses the lock
    # race gets the donation row as-is (possibly still `pending` with no
    # order yet) rather than a second, duplicate Razorpay order -- the
    # same "return as-is, caller can poll/replay" contract
    # purchase_order_orchestration.py uses for its own lock loser.
    order_ids = {r.json()["gatewayOrderId"] for r in responses}
    assert order_ids <= {"order_concurrent", None}
    assert calls == 1, "the advisory lock must prevent a second create_order call for the same donation"

    async with _as() as client:
        final = await client.get(f"/api/v1/billing/donations/{next(iter(ids))}")
    assert final.json()["gatewayOrderId"] == "order_concurrent"


@pytest.mark.asyncio
async def test_ambiguous_timeout_recovers_via_find_order_by_receipt_not_a_second_create(db_app, monkeypatch):
    create_calls = 0
    seen_receipt = {}

    async def create_order(*, amount_paise, receipt, notes=None):
        nonlocal create_calls
        create_calls += 1
        seen_receipt["value"] = receipt
        raise httpx.ReadTimeout("simulated ambiguous timeout")

    async def find_order_by_receipt(receipt):
        assert receipt == seen_receipt["value"]
        return {"id": "order_recovered_from_timeout", "amount": 100, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    monkeypatch.setattr("app.routes.donations.razorpay.find_order_by_receipt", find_order_by_receipt)

    async with _as() as client:
        response = await client.post(
            "/api/v1/billing/donations",
            json={"amountUsd": 2},
            headers={"Idempotency-Key": "timeout-donation"},
        )

    assert response.status_code == 201, response.text
    assert response.json()["gatewayOrderId"] == "order_recovered_from_timeout"
    assert create_calls == 1, "recovery must look up the existing order, never call create_order a second time"


@pytest.mark.asyncio
async def test_ambiguous_timeout_with_no_recoverable_order_stays_pending(db_app, monkeypatch):
    async def create_order(*, amount_paise, receipt, notes=None):
        raise httpx.ReadTimeout("simulated ambiguous timeout, nothing recoverable")

    async def find_order_by_receipt(receipt):
        return None

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    monkeypatch.setattr("app.routes.donations.razorpay.find_order_by_receipt", find_order_by_receipt)

    async with _as() as client:
        response = await client.post(
            "/api/v1/billing/donations",
            json={"amountUsd": 2},
            headers={"Idempotency-Key": "unrecoverable-timeout-donation"},
        )

    # The donation itself was already durably persisted before the gateway
    # call; an unresolved ambiguous outcome must leave it `pending` with no
    # gateway_order_id for a later retry, not surface as a hard failure.
    assert response.status_code == 201, response.text
    assert response.json()["gatewayOrderId"] is None
    assert response.json()["status"] == "pending"


@pytest.mark.asyncio
async def test_duplicate_receipt_rejection_recovers_the_existing_order(db_app, monkeypatch):
    create_calls = 0

    async def create_order(*, amount_paise, receipt, notes=None):
        nonlocal create_calls
        create_calls += 1
        from app.razorpay import RazorpayApiError

        raise RazorpayApiError(
            400,
            '{"error": {"field": "receipt", "description": "The receipt you have entered already exists."}}',
        )

    async def find_order_by_receipt(receipt):
        return {"id": "order_recovered_from_duplicate_receipt", "amount": 100, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    monkeypatch.setattr("app.routes.donations.razorpay.find_order_by_receipt", find_order_by_receipt)

    async with _as() as client:
        response = await client.post(
            "/api/v1/billing/donations",
            json={"amountUsd": 2},
            headers={"Idempotency-Key": "duplicate-receipt-donation"},
        )

    assert response.status_code == 201, response.text
    assert response.json()["gatewayOrderId"] == "order_recovered_from_duplicate_receipt"
    assert create_calls == 1


@pytest.mark.asyncio
async def test_donation_webhook_is_authoritative_and_amount_checked(db_app, monkeypatch):
    async def create_order(*, amount_paise, receipt, notes=None):
        return {"id": "order_donation_webhook", "amount": amount_paise, "currency": "INR"}

    monkeypatch.setattr("app.routes.donations.razorpay.create_order", create_order)
    monkeypatch.setattr("app.routes.razorpay_webhook.razorpay.verify_webhook_signature", lambda *_: True)

    async with _as() as client:
        initiated = await client.post(
            "/api/v1/billing/donations",
            json={"amountUsd": 1},
            headers={"Idempotency-Key": "webhook-donation"},
        )
        donation_id = initiated.json()["id"]
        payload = {
            "event": "payment.captured",
            "payload": {
                "payment": {
                    "entity": {
                        "id": "payment-captured",
                        "order_id": "order_donation_webhook",
                        "amount": 9_000,
                        "currency": "INR",
                    }
                }
            },
        }
        webhook = await client.post("/webhooks/razorpay", json=payload)
        status = await client.get(f"/api/v1/billing/donations/{donation_id}")

    assert webhook.status_code == 200
    assert webhook.json()["status"] == "completed"
    assert status.json()["status"] == "completed"

    mismatch = {
        "event": "payment.captured",
        "payload": {
            "payment": {
                "entity": {
                    "id": "another-payment",
                    "order_id": "order_donation_webhook",
                    "amount": 1,
                    "currency": "INR",
                }
            }
        },
    }
    async with _as() as client:
        response = await client.post("/webhooks/razorpay", json=mismatch)
    assert response.json()["status"] == "amount_mismatch"
