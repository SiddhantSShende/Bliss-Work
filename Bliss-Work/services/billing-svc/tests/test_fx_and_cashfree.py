"""Unit tests (no DB): FX provider failure behaviour and Cashfree webhook
signature verification — both pure/async-mockable without touching Postgres."""
from __future__ import annotations

import base64
import hashlib
import hmac
import time

import httpx
import pytest


class _FakeResult:
    def __init__(self, row=None):
        self._row = row

    def first(self):
        return self._row


class _FakeDB:
    """Just enough of AsyncSession.execute for app.fx to run against."""

    async def execute(self, *_args, **_kwargs):
        return _FakeResult(None)  # no ttl config row, no cache row


@pytest.mark.asyncio
async def test_fx_raises_on_network_error_no_fallback(monkeypatch):
    from app import fx

    fx._memory_cache.clear()

    class _BoomClient:
        async def __aenter__(self):
            return self

        async def __aexit__(self, *a):
            return False

        async def get(self, *_a, **_kw):
            raise httpx.ConnectError("boom")

    monkeypatch.setattr(fx.httpx, "AsyncClient", lambda *a, **kw: _BoomClient())

    with pytest.raises(fx.FxUnavailableError):
        await fx.get_usd_rate(_FakeDB(), "INR")


@pytest.mark.asyncio
async def test_fx_raises_on_non_success_result(monkeypatch):
    from app import fx

    fx._memory_cache.clear()

    class _Resp:
        def raise_for_status(self):
            return None

        def json(self):
            return {"result": "error"}

    class _Client:
        async def __aenter__(self):
            return self

        async def __aexit__(self, *a):
            return False

        async def get(self, *_a, **_kw):
            return _Resp()

    monkeypatch.setattr(fx.httpx, "AsyncClient", lambda *a, **kw: _Client())

    with pytest.raises(fx.FxUnavailableError):
        await fx.get_usd_rate(_FakeDB(), "INR")


def _sign(secret: str, ts: str, body: bytes) -> str:
    digest = hmac.new(secret.encode(), ts.encode() + body, hashlib.sha256).digest()
    return base64.b64encode(digest).decode()


def _now_ms() -> str:
    return str(int(time.time() * 1000))


def test_webhook_signature_accepts_cashfree_millisecond_timestamp(monkeypatch):
    from app import cashfree
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_webhook_secret", "my-secret")
    body = b'{"type":"PAYMENT_SUCCESS_WEBHOOK"}'
    ts = _now_ms()
    assert len(ts) == 13  # Cashfree's documented format
    assert cashfree.verify_webhook_signature(body, ts, _sign("my-secret", ts, body)) is True


def test_webhook_signature_still_accepts_legacy_second_timestamp(monkeypatch):
    from app import cashfree
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_webhook_secret", "my-secret")
    body = b'{"type":"PAYMENT_SUCCESS_WEBHOOK"}'
    ts = str(int(time.time()))
    assert cashfree.verify_webhook_signature(body, ts, _sign("my-secret", ts, body)) is True


def test_webhook_signature_valid_and_invalid(monkeypatch):
    from app import cashfree
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_webhook_secret", "my-secret")
    body = b'{"type":"PAYMENT_SUCCESS_WEBHOOK"}'
    ts = _now_ms()
    good_sig = _sign("my-secret", ts, body)

    assert cashfree.verify_webhook_signature(body, ts, good_sig) is True
    assert cashfree.verify_webhook_signature(body, ts, "wrong") is False
    assert cashfree.verify_webhook_signature(body + b" ", ts, good_sig) is False
    assert cashfree.verify_webhook_signature(body, "", good_sig) is False
    assert cashfree.verify_webhook_signature(body, ts, "") is False


def test_webhook_signature_rejected_when_secret_unconfigured(monkeypatch):
    from app import cashfree
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_webhook_secret", "")
    assert cashfree.verify_webhook_signature(b"{}", _now_ms(), "anything") is False


def test_webhook_signature_rejects_stale_or_future_timestamp(monkeypatch):
    from app import cashfree
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_webhook_secret", "my-secret")
    body = b'{"type":"PAYMENT_SUCCESS_WEBHOOK"}'
    now = time.time()

    # Milliseconds, Cashfree's documented format.
    stale_ms = str(int((now - cashfree._SIGNATURE_MAX_SKEW_SECONDS - 60) * 1000))
    assert cashfree.verify_webhook_signature(body, stale_ms, _sign("my-secret", stale_ms, body)) is False

    future_ms = str(int((now + cashfree._SIGNATURE_MAX_SKEW_SECONDS + 60) * 1000))
    assert cashfree.verify_webhook_signature(body, future_ms, _sign("my-secret", future_ms, body)) is False

    # Same replay policy for legacy seconds.
    stale_s = str(int(now - cashfree._SIGNATURE_MAX_SKEW_SECONDS - 60))
    assert cashfree.verify_webhook_signature(body, stale_s, _sign("my-secret", stale_s, body)) is False

    future_s = str(int(now + cashfree._SIGNATURE_MAX_SKEW_SECONDS + 60))
    assert cashfree.verify_webhook_signature(body, future_s, _sign("my-secret", future_s, body)) is False

    assert cashfree.verify_webhook_signature(body, "not-a-number", "sig") is False
    assert cashfree.verify_webhook_signature(body, "-1", _sign("my-secret", "-1", body)) is False


def test_webhook_signature_accepts_timestamp_inside_replay_window(monkeypatch):
    from app import cashfree
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_webhook_secret", "my-secret")
    body = b'{"type":"PAYMENT_SUCCESS_WEBHOOK"}'
    ts = str(int((time.time() - cashfree._SIGNATURE_MAX_SKEW_SECONDS + 30) * 1000))
    assert cashfree.verify_webhook_signature(body, ts, _sign("my-secret", ts, body)) is True


def test_cashfree_ready_requires_webhook_secret_when_enabled(monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_enabled", True)
    monkeypatch.setattr(settings, "cashfree_client_id", "client")
    monkeypatch.setattr(settings, "cashfree_client_secret", "secret")
    monkeypatch.setattr(settings, "cashfree_webhook_secret", "")

    assert settings.cashfree_ready is False
    assert settings.cashfree_config_errors == ["CASHFREE_WEBHOOK_SECRET"]

    monkeypatch.setattr(settings, "cashfree_webhook_secret", "webhook")
    assert settings.cashfree_ready is True
    assert settings.cashfree_config_errors == []


def test_cashfree_disabled_is_ready_without_credentials(monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_enabled", False)
    monkeypatch.setattr(settings, "cashfree_client_id", "")
    monkeypatch.setattr(settings, "cashfree_client_secret", "")
    monkeypatch.setattr(settings, "cashfree_webhook_secret", "")
    assert settings.cashfree_ready is False
    assert settings.cashfree_config_errors == []


def test_gateway_idempotency_key_is_stable_and_org_scoped(monkeypatch):
    from app import cashfree

    key = "client-chosen-key"
    a1 = cashfree.normalize_idempotency_key("org-a", key)
    a2 = cashfree.normalize_idempotency_key("org-a", key)
    b1 = cashfree.normalize_idempotency_key("org-b", key)

    assert a1 == a2
    assert a1 != b1
    # Cashfree requires a UUID.
    import uuid

    assert str(uuid.UUID(a1)) == a1


@pytest.mark.asyncio
async def test_create_order_sends_idempotency_key(monkeypatch):
    from app import cashfree
    from app.config import settings

    monkeypatch.setattr(settings, "cashfree_enabled", True)
    monkeypatch.setattr(settings, "cashfree_client_id", "client")
    monkeypatch.setattr(settings, "cashfree_client_secret", "secret")
    monkeypatch.setattr(settings, "cashfree_webhook_secret", "webhook")

    captured: dict = {}

    class _Resp:
        status_code = 200

        def json(self):
            return {"payment_session_id": "sess_1", "cf_order_id": "cf_1"}

    class _Client:
        async def __aenter__(self):
            return self

        async def __aexit__(self, *a):
            return False

        async def post(self, path, json=None, headers=None):
            captured["path"] = path
            captured["json"] = json
            captured["headers"] = headers
            return _Resp()

    monkeypatch.setattr(cashfree.httpx, "AsyncClient", lambda *a, **kw: _Client())

    idem = cashfree.normalize_idempotency_key("11111111-1111-1111-1111-111111111111", "k")
    await cashfree.create_order(
        order_id="po_1",
        order_amount="1083.24",
        customer_id="11111111-1111-1111-1111-111111111111",
        idempotency_key=idem,
    )

    assert captured["path"] == "/orders"
    assert captured["headers"]["x-idempotency-key"] == idem
