"""Readiness must fail closed when Cashfree is enabled but cannot complete a
purchase end to end (missing client credentials or webhook secret)."""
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
async def test_ready_when_cashfree_disabled(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_enabled", False)
    r = await _get_ready()
    assert r.status_code == 200
    assert r.json()["status"] == "ready"


@pytest.mark.asyncio
async def test_ready_fails_when_webhook_secret_missing(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_enabled", True)
    monkeypatch.setattr("app.config.settings.cashfree_client_id", "client")
    monkeypatch.setattr("app.config.settings.cashfree_client_secret", "secret")
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "")

    r = await _get_ready()
    assert r.status_code == 503
    body = r.json()
    assert body["status"] == "not_ready"
    assert body["missing"] == ["CASHFREE_WEBHOOK_SECRET"]
    # Never leak configured values.
    assert "client" not in str(body)
    assert "secret" not in str(body)


@pytest.mark.asyncio
async def test_ready_when_all_cashfree_config_present(db_app, monkeypatch):
    monkeypatch.setattr("app.config.settings.cashfree_enabled", True)
    monkeypatch.setattr("app.config.settings.cashfree_client_id", "client")
    monkeypatch.setattr("app.config.settings.cashfree_client_secret", "secret")
    monkeypatch.setattr("app.config.settings.cashfree_webhook_secret", "webhook")

    r = await _get_ready()
    assert r.status_code == 200
    assert r.json()["status"] == "ready"
