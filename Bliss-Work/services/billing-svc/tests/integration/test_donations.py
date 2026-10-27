from __future__ import annotations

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
