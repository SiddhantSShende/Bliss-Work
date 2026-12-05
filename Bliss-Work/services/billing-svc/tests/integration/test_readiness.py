"""Readiness must fail closed when Razorpay is enabled but cannot complete a
purchase end to end (missing key id/secret or webhook secret)."""
from __future__ import annotations

import httpx
import pytest

pytestmark = pytest.mark.integration


async def _get_ready():
    from app.main import app

    async with httpx.AsyncClient(
        transport=httpx.ASGITransport(app=app), base_url="http://test"
    ) as c:
        return await c.get("/readyz")


@pytest.mark.asyncio
async def test_ready_when_razorpay_disabled(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.razorpay_enabled", False)
    r = await _get_ready()
    assert r.status_code == 200
    assert r.json()["status"] == "ready"


@pytest.mark.asyncio
async def test_ready_fails_when_webhook_secret_missing(db_app, monkeypatch):
    # Only when the DIRECT webhook receiver is deliberately enabled is its signing secret mandatory.
    monkeypatch.setattr("app.config.settings.razorpay_direct_webhook_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_key_id", "key")
    monkeypatch.setattr("app.config.settings.razorpay_key_secret", "secret")
    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "")

    r = await _get_ready()
    assert r.status_code == 503
    body = r.json()
    assert body["status"] == "not_ready"
    assert body["missing"] == ["RAZORPAY_WEBHOOK_SECRET"]
    # Never leak configured values.
    assert "key" not in str(body)
    assert "secret" not in str(body)


@pytest.mark.asyncio
async def test_ready_when_all_razorpay_config_present(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.razorpay_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_purchases_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_key_id", "key")
    monkeypatch.setattr("app.config.settings.razorpay_key_secret", "secret")
    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "webhook")

    r = await _get_ready()
    assert r.status_code == 200
    assert r.json()["status"] == "ready"


@pytest.mark.asyncio
async def test_api_credentials_alone_are_ready_without_a_webhook_secret_and_keep_credit_purchases_off(db_app, monkeypatch):
    """API credentials alone must not take billing-svc out of rotation, and must not open the credit-purchase gateway."""
    from app.config import settings

    monkeypatch.setattr("app.config.settings.razorpay_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_key_id", "rzp_test_key")
    monkeypatch.setattr("app.config.settings.razorpay_key_secret", "secret")
    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "")
    monkeypatch.setattr("app.config.settings.razorpay_direct_webhook_enabled", False)

    r = await _get_ready()
    assert r.status_code == 200 and r.json()["status"] == "ready"
    assert settings.razorpay_ready is False         # credit purchases (webhook-verified INR flow) stay off


@pytest.mark.asyncio
async def test_a_webhook_secret_in_the_environment_does_not_switch_on_credit_purchases(db_app, monkeypatch):
    """The merchant account is shared and its one webhook is AEIV's. Enabling Razorpay while the (AEIV) webhook
    secret happens to be present must not open the legacy credit-purchase gateway."""
    from app.config import settings

    monkeypatch.setattr("app.config.settings.razorpay_enabled", True)
    monkeypatch.setattr("app.config.settings.razorpay_key_id", "rzp_test_key")
    monkeypatch.setattr("app.config.settings.razorpay_key_secret", "secret")
    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "present-in-env")
    monkeypatch.setattr("app.config.settings.razorpay_direct_webhook_enabled", True)   # not even the receiver flag does
    assert settings.razorpay_ready is False
    monkeypatch.setattr("app.config.settings.razorpay_purchases_enabled", True)        # only the explicit feature switch does
    assert settings.razorpay_ready is True
