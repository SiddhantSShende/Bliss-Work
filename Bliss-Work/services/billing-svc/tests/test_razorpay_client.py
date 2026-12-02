"""Unit tests for app/razorpay.py -- no Postgres, no real network. Mocks
httpx.AsyncClient the same way tests/test_exemption_enforcement.py does."""
from __future__ import annotations

import hashlib
import hmac

import pytest


def _enable(monkeypatch):
    from app import razorpay

    monkeypatch.setattr(razorpay.settings, "razorpay_enabled", True)
    monkeypatch.setattr(razorpay.settings, "razorpay_key_id", "key_id")
    monkeypatch.setattr(razorpay.settings, "razorpay_key_secret", "key_secret")
    monkeypatch.setattr(razorpay.settings, "razorpay_webhook_secret", "webhook_secret")


class _Response:
    def __init__(self, status_code: int, body: dict | None = None, text: str = ""):
        self.status_code = status_code
        self._body = body or {}
        self.text = text or str(body)

    def json(self):
        return self._body


def _client(monkeypatch, *, post=None, get=None):
    from app import razorpay

    class _Client:
        def __init__(self, *args, **kwargs):
            pass

        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            return False

        async def post(self, url, *, json, auth):
            return await post(url, json=json, auth=auth)

        async def get(self, url, *, auth, params=None):
            return await get(url, auth=auth, params=params)

    monkeypatch.setattr(razorpay.httpx, "AsyncClient", _Client)


@pytest.mark.asyncio
async def test_create_order_disabled_raises_without_network(monkeypatch):
    from app import razorpay

    class _MustNotBeCalled:
        def __init__(self, *a, **k):
            raise AssertionError("network client must not be constructed when disabled")

    monkeypatch.setattr(razorpay.httpx, "AsyncClient", _MustNotBeCalled)
    with pytest.raises(razorpay.RazorpayDisabledError):
        await razorpay.create_order(amount_paise=100, receipt="r1")


@pytest.mark.asyncio
async def test_create_order_success(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)
    captured = {}

    async def fake_post(url, *, json, auth):
        captured["url"] = url
        captured["json"] = json
        captured["auth"] = auth
        return _Response(200, {"id": "order_abc", "amount": json["amount"]})

    _client(monkeypatch, post=fake_post)

    order = await razorpay.create_order(amount_paise=108324, receipt="r1", notes={"purchase_id": "p1"})
    assert order["id"] == "order_abc"
    assert captured["url"] == "/orders"
    assert captured["json"]["amount"] == 108324
    assert captured["json"]["currency"] == "INR"
    # Deliberate hedge across both the legacy and current documented
    # automatic-capture configuration -- see razorpay.py's module docstring
    # and create_order's docstring for why both are sent, and the mandatory
    # staging gate to confirm which one (if either) actually governs.
    assert captured["json"]["payment_capture"] is True
    assert captured["json"]["payment"] == {"capture": "automatic"}
    assert captured["json"]["receipt"] == "r1"
    assert captured["auth"] == ("key_id", "key_secret")


def test_is_duplicate_receipt_error_detects_genuine_receipt_conflict():
    from app import razorpay

    exc = razorpay.RazorpayApiError(
        400,
        '{"error":{"code":"BAD_REQUEST_ERROR","description":"Order with this receipt already exists",'
        '"field":"receipt"}}',
    )
    assert razorpay.is_duplicate_receipt_error(exc)


def test_is_duplicate_receipt_error_false_for_unrelated_receipt_validation_error():
    """A receipt that is merely missing/malformed also names "receipt" as
    the field, but its description doesn't say the value already exists --
    must NOT be misclassified as a duplicate (which would otherwise trigger
    a lookup for an order that was never created)."""
    from app import razorpay

    exc = razorpay.RazorpayApiError(
        400,
        '{"error":{"code":"BAD_REQUEST_ERROR","description":"receipt must be at most 40 characters",'
        '"field":"receipt"}}',
    )
    assert not razorpay.is_duplicate_receipt_error(exc)


def test_is_duplicate_receipt_error_false_for_unknown_400():
    from app import razorpay

    exc = razorpay.RazorpayApiError(401, '{"error":{"description":"Authentication failed"}}')
    assert not razorpay.is_duplicate_receipt_error(exc)
    exc2 = razorpay.RazorpayApiError(
        400, '{"error":{"code":"BAD_REQUEST_ERROR","description":"amount must be at least 100","field":"amount"}}'
    )
    assert not razorpay.is_duplicate_receipt_error(exc2)
    exc3 = razorpay.RazorpayApiError(400, "not even json")
    assert not razorpay.is_duplicate_receipt_error(exc3)


@pytest.mark.asyncio
async def test_create_order_api_error_raises(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)

    async def fake_post(url, *, json, auth):
        return _Response(401, text="unauthorized")

    _client(monkeypatch, post=fake_post)

    with pytest.raises(razorpay.RazorpayApiError):
        await razorpay.create_order(amount_paise=100, receipt="r1")


@pytest.mark.asyncio
async def test_create_order_malformed_response_raises_on_missing_id(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)

    async def fake_post(url, *, json, auth):
        return _Response(200, {"unexpected": "shape"})

    _client(monkeypatch, post=fake_post)

    order = await razorpay.create_order(amount_paise=100, receipt="r1")
    with pytest.raises(KeyError):
        _ = order["id"]


@pytest.mark.asyncio
async def test_get_payment_success(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)

    async def fake_get(url, *, auth, params=None):
        assert url == "/payments/pay_1"
        return _Response(200, {"id": "pay_1", "status": "captured"})

    _client(monkeypatch, get=fake_get)

    payment = await razorpay.get_payment("pay_1")
    assert payment["status"] == "captured"


@pytest.mark.asyncio
async def test_list_order_payments_returns_items(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)

    async def fake_get(url, *, auth, params=None):
        assert url == "/orders/order_1/payments"
        return _Response(200, {"items": [{"id": "pay_1", "status": "captured"}]})

    _client(monkeypatch, get=fake_get)

    payments = await razorpay.list_order_payments("order_1")
    assert payments == [{"id": "pay_1", "status": "captured"}]


@pytest.mark.asyncio
async def test_list_order_payments_empty_list_on_no_items(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)

    async def fake_get(url, *, auth, params=None):
        return _Response(200, {})

    _client(monkeypatch, get=fake_get)

    assert await razorpay.list_order_payments("order_1") == []


@pytest.mark.asyncio
async def test_find_order_by_receipt(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)

    async def fake_get(url, *, auth, params=None):
        assert url == "/orders"
        assert params == {"receipt": "r1"}
        return _Response(200, {"items": [{"id": "order_recovered"}]})

    _client(monkeypatch, get=fake_get)

    order = await razorpay.find_order_by_receipt("r1")
    assert order["id"] == "order_recovered"


@pytest.mark.asyncio
async def test_find_order_by_receipt_none_when_absent(monkeypatch):
    from app import razorpay

    _enable(monkeypatch)

    async def fake_get(url, *, auth, params=None):
        return _Response(200, {"items": []})

    _client(monkeypatch, get=fake_get)

    assert await razorpay.find_order_by_receipt("r1") is None


def test_verify_checkout_signature_valid():
    from app import razorpay

    secret = "key_secret"
    order_id, payment_id = "order_1", "pay_1"
    sig = hmac.new(secret.encode(), f"{order_id}|{payment_id}".encode(), hashlib.sha256).hexdigest()
    # verify_checkout_signature reads settings.razorpay_key_secret directly.
    razorpay.settings.razorpay_key_secret = secret
    assert razorpay.verify_checkout_signature(order_id=order_id, payment_id=payment_id, signature=sig)


def test_verify_checkout_signature_tampered_rejected():
    from app import razorpay

    razorpay.settings.razorpay_key_secret = "key_secret"
    assert not razorpay.verify_checkout_signature(order_id="order_1", payment_id="pay_1", signature="wrong")


def test_verify_checkout_signature_missing_secret_rejected():
    from app import razorpay

    razorpay.settings.razorpay_key_secret = ""
    assert not razorpay.verify_checkout_signature(order_id="order_1", payment_id="pay_1", signature="anything")


def test_verify_webhook_signature_valid():
    from app import razorpay

    razorpay.settings.razorpay_webhook_secret = "webhook_secret"
    body = b'{"event":"payment.captured"}'
    sig = hmac.new(b"webhook_secret", body, hashlib.sha256).hexdigest()
    assert razorpay.verify_webhook_signature(body, sig)


def test_verify_webhook_signature_rejects_reserialized_body():
    """A body that was parsed and re-serialized (even if semantically
    identical JSON) must NOT verify -- this is the exact Razorpay-documented
    pitfall app/razorpay.py's docstring warns about."""
    from app import razorpay
    import json

    razorpay.settings.razorpay_webhook_secret = "webhook_secret"
    raw_body = b'{"event":  "payment.captured"}'  # unusual spacing, as received
    sig = hmac.new(b"webhook_secret", raw_body, hashlib.sha256).hexdigest()

    reserialized = json.dumps(json.loads(raw_body)).encode()
    assert reserialized != raw_body
    assert not razorpay.verify_webhook_signature(reserialized, sig)
    assert razorpay.verify_webhook_signature(raw_body, sig)


def test_verify_webhook_signature_missing_secret_rejected():
    from app import razorpay

    razorpay.settings.razorpay_webhook_secret = ""
    assert not razorpay.verify_webhook_signature(b"anything", "anything")


# ---- USD donation orders / refunds (donations use API credentials only; the webhook secret is AEIV's) ----------

def _enable_api_only(monkeypatch):
    from app import razorpay

    monkeypatch.setattr(razorpay.settings, "razorpay_enabled", True)
    monkeypatch.setattr(razorpay.settings, "razorpay_key_id", "rzp_test_k")
    monkeypatch.setattr(razorpay.settings, "razorpay_key_secret", "s")
    monkeypatch.setattr(razorpay.settings, "razorpay_webhook_secret", "")


@pytest.mark.asyncio
async def test_usd_order_in_cents_needs_no_webhook_secret(monkeypatch):
    from app import razorpay

    _enable_api_only(monkeypatch)
    sent = {}

    async def fake_post(url, *, json, auth):
        sent.update(json=json, auth=auth)
        return _Response(200, {"id": "order_usd", "amount": json["amount"]})

    _client(monkeypatch, post=fake_post)
    await razorpay.create_order(amount_paise=2500, receipt="dn_x", currency="USD", api_only=True, notes={"source": "blisswork"})
    assert sent["json"]["amount"] == 2500 and sent["json"]["currency"] == "USD" and sent["json"]["notes"] == {"source": "blisswork"}
    assert sent["auth"] == ("rzp_test_k", "s")


@pytest.mark.asyncio
async def test_credit_purchase_orders_still_require_the_webhook_secret_and_default_to_inr(monkeypatch):
    from app import razorpay

    _enable_api_only(monkeypatch)
    with pytest.raises(razorpay.RazorpayDisabledError):
        await razorpay.create_order(amount_paise=100, receipt="r")          # INR credit purchase, api_only False
    _enable(monkeypatch)
    sent = {}

    async def fake_post(url, *, json, auth):
        sent.update(json=json)
        return _Response(200, {"id": "order_inr"})

    _client(monkeypatch, post=fake_post)
    await razorpay.create_order(amount_paise=91800, receipt="r2")
    assert sent["json"]["currency"] == "INR" and sent["json"]["amount"] == 91800


@pytest.mark.asyncio
@pytest.mark.parametrize("currency,amount", [("EUR", 100), ("usd", 100), ("USD", 0), ("USD", -5), ("USD", True), ("USD", 1.5)])
async def test_order_creation_rejects_bad_currency_or_non_integer_amounts_before_any_network_call(monkeypatch, currency, amount):
    from app import razorpay

    _enable_api_only(monkeypatch)

    class _Boom:
        def __init__(self, *a, **k):
            raise AssertionError("must not reach the network")

    monkeypatch.setattr(razorpay.httpx, "AsyncClient", _Boom)
    with pytest.raises(ValueError):
        await razorpay.create_order(amount_paise=amount, receipt="r", currency=currency, api_only=True)


@pytest.mark.asyncio
async def test_donations_are_disabled_without_api_credentials(monkeypatch):
    from app import razorpay

    monkeypatch.setattr(razorpay.settings, "razorpay_enabled", True)
    monkeypatch.setattr(razorpay.settings, "razorpay_key_id", "")
    monkeypatch.setattr(razorpay.settings, "razorpay_key_secret", "")
    with pytest.raises(razorpay.RazorpayDisabledError):
        await razorpay.create_order(amount_paise=100, receipt="r", currency="USD", api_only=True)
    with pytest.raises(razorpay.RazorpayDisabledError):
        await razorpay.list_payment_refunds("pay_x")


@pytest.mark.asyncio
async def test_refund_request_shape_and_validation(monkeypatch):
    from app import razorpay

    _enable_api_only(monkeypatch)
    sent = {}

    async def fake_post(url, *, json, auth):
        sent.update(url=url, json=json)
        return _Response(200, {"id": "rfnd_1", "status": "pending"})

    _client(monkeypatch, post=fake_post)
    out = await razorpay.create_refund(payment_id="pay_9", amount_minor=300, notes={"blisswork_refund_key": "k"})
    assert out["status"] == "pending" and sent["url"] == "/payments/pay_9/refund"
    assert sent["json"]["amount"] == 300 and sent["json"]["notes"] == {"blisswork_refund_key": "k"}
    for bad in (0, -1, True, 2.5):
        with pytest.raises(ValueError):
            await razorpay.create_refund(payment_id="pay_9", amount_minor=bad)


def test_checkout_signature_is_hmac_of_order_and_payment_with_the_key_secret(monkeypatch):
    from app import razorpay

    _enable_api_only(monkeypatch)
    good = hmac.new(b"s", b"order_1|pay_1", hashlib.sha256).hexdigest()
    assert razorpay.verify_checkout_signature(order_id="order_1", payment_id="pay_1", signature=good)
    assert not razorpay.verify_checkout_signature(order_id="order_2", payment_id="pay_1", signature=good)
    assert not razorpay.verify_checkout_signature(order_id="order_1", payment_id="pay_1", signature="")
    assert not razorpay.verify_checkout_signature(order_id="order_1", payment_id="pay_1", signature=good.upper())
