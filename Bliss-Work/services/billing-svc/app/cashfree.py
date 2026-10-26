"""Cashfree Payment Gateway client — order creation, order-status
verification, and webhook signature verification.

Verified against Cashfree's own docs (2026-10-22):
  - Create Order: https://www.cashfree.com/docs/api-reference/payments/latest/orders/create
      POST {base}/orders
      headers: x-client-id, x-client-secret, x-api-version (e.g. 2023-08-01),
               x-request-id (optional), x-idempotency-key (optional, UUID),
               Content-Type: application/json
      body: {order_id, order_amount, order_currency, customer_details: {
               customer_id, customer_phone, customer_email?, customer_name?},
             order_meta: {return_url}}
      response includes: payment_session_id, order_id, cf_order_id, order_status
  - Get Order (status check / reconciliation):
      GET {base}/orders/{order_id}  with the same x-client-id/x-client-secret/
      x-api-version headers.
  - Webhook signature: https://www.cashfree.com/docs/payments/online/webhooks/signature-verification
      headers `x-webhook-signature` (base64 HMAC-SHA256) and
      `x-webhook-timestamp`. signatureData = timestamp + rawBody (string
      concatenation, no separator), HMAC-SHA256 keyed by the webhook secret,
      base64-encoded, compared to x-webhook-signature. Reject if either header
      is missing or the computed value doesn't match. Cashfree's documented
      timestamp format is unix epoch **milliseconds** (e.g.
      `1617695238078`); older integrations/tests still send seconds, so both
      are accepted, converted to seconds only for the replay-window check.
      The signature itself always uses the literal header value.

Sandbox base: https://sandbox.cashfree.com/pg
Production base: https://api.cashfree.com/pg

Gating: every outbound call checks settings.cashfree_ready (cashfree_enabled
AND both client credentials AND the webhook secret) first and raises
CashfreeDisabledError otherwise — callers (routes/purchases.py) must handle
that and respond with a clear "gateway not configured" error rather than
silently no-opping. A missing webhook secret is a hard failure: creating an
order we could never verify a webhook for would take money without granting
credits.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import math
import time
import uuid

import httpx

from .config import settings

_TIMEOUT = 10.0
# Replay-window: reject a webhook whose x-webhook-timestamp is further than
# this many seconds from "now" in either direction. Bounds how long a
# captured, validly-signed webhook payload could be replayed.
_SIGNATURE_MAX_SKEW_SECONDS = 300
# Cashfree sends unix epoch milliseconds (13 digits today); historical
# callers/tests send seconds (10 digits). Split on magnitude: anything at or
# above this is milliseconds. 10^11 seconds is year 5138, so this can't
# mistake a plausible seconds value for milliseconds.
_MILLISECOND_THRESHOLD = 100_000_000_000


class CashfreeDisabledError(RuntimeError):
    """Raised when a Cashfree call is attempted but CASHFREE_ENABLED is
    false or required configuration (client credentials + webhook secret) is
    missing. Callers (routes/purchases.py) treat this as "gateway not
    configured" rather than silently no-opping."""


class CashfreeApiError(RuntimeError):
    def __init__(self, status_code: int, body: str) -> None:
        self.status_code = status_code
        self.body = body
        super().__init__(f"cashfree API error {status_code}: {body[:500]}")


def normalize_idempotency_key(org_id: str, key: str) -> str:
    """Map our org-scoped purchase idempotency key to a Cashfree-compatible
    UUID idempotency key, deterministically.

    Cashfree's `x-idempotency-key` is a UUID scoped to the merchant account,
    while our key is scoped to (org_id, key). Hashing both together keeps
    retries of the same purchase stable AND stops two orgs that happen to
    choose the same client key from colliding in Cashfree.
    """
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"blisswork:credit-purchase:{org_id}:{key}"))


def _headers(idempotency_key: str | None = None) -> dict[str, str]:
    headers = {
        "x-client-id": settings.cashfree_client_id,
        "x-client-secret": settings.cashfree_client_secret,
        "x-api-version": settings.cashfree_api_version,
        "Content-Type": "application/json",
    }
    if idempotency_key:
        headers["x-idempotency-key"] = idempotency_key
    return headers


async def create_order(
    *,
    order_id: str,
    order_amount: str,
    customer_id: str,
    customer_email: str | None = None,
    customer_phone: str = "9999999999",
    idempotency_key: str | None = None,
) -> dict:
    """Creates a Cashfree order for an amount already computed server-side
    (app/pricing_quote.py). Never pass a client-supplied amount here.

    order_amount must be a decimal string already rounded to 2dp INR.
    idempotency_key must be a UUID (see normalize_idempotency_key); Cashfree
    replays the original response for a retry with the same key instead of
    creating a second order.
    """
    if not settings.cashfree_ready:
        raise CashfreeDisabledError("Cashfree is not enabled/configured")

    payload = {
        "order_id": order_id,
        "order_amount": order_amount,
        "order_currency": "INR",
        "customer_details": {
            "customer_id": customer_id,
            "customer_phone": customer_phone,
            **({"customer_email": customer_email} if customer_email else {}),
        },
        "order_meta": {"return_url": f"{settings.checkout_return_url}?order_id={{order_id}}"},
    }
    async with httpx.AsyncClient(base_url=settings.cashfree_base_url, timeout=_TIMEOUT) as client:
        resp = await client.post(
            "/orders", json=payload, headers=_headers(idempotency_key=idempotency_key)
        )
    if resp.status_code >= 400:
        raise CashfreeApiError(resp.status_code, resp.text)
    return resp.json()


async def get_order(order_id: str) -> dict:
    """Server-side payment-status verification / reconciliation call. Use
    this to double-check a webhook, or to poll a `pending` purchase that's
    been stuck past a reasonable window (no scheduler is wired up here —
    flagged in the report as a recommended follow-up: a periodic job calling
    this for any `pending` credit_purchases row older than e.g. 30 minutes)."""
    if not settings.cashfree_ready:
        raise CashfreeDisabledError("Cashfree is not enabled/configured")
    async with httpx.AsyncClient(base_url=settings.cashfree_base_url, timeout=_TIMEOUT) as client:
        resp = await client.get(f"/orders/{order_id}", headers=_headers())
    if resp.status_code >= 400:
        raise CashfreeApiError(resp.status_code, resp.text)
    return resp.json()


def _timestamp_seconds(timestamp: str) -> float | None:
    """Parse Cashfree's x-webhook-timestamp (milliseconds, or seconds for
    legacy callers) and return it as unix seconds. None if unusable."""
    try:
        value = float(timestamp)
    except (TypeError, ValueError):
        return None
    if not math.isfinite(value) or value <= 0:
        return None
    if value >= _MILLISECOND_THRESHOLD:
        value /= 1000.0
    return value


def verify_webhook_signature(raw_body: bytes, timestamp: str, signature: str) -> bool:
    """signatureData = timestamp + rawBody, HMAC-SHA256 keyed by the webhook
    secret, base64-encoded, constant-time compared to the header value.

    Also enforces a replay window: timestamp may be unix epoch milliseconds
    (Cashfree's documented format) or seconds, and must be within
    _SIGNATURE_MAX_SKEW_SECONDS of "now", so a captured/leaked,
    validly-signed payload can't be replayed indefinitely. The signature is
    computed over the header value exactly as received."""
    if not settings.cashfree_webhook_secret:
        return False
    if not timestamp or not signature:
        return False
    ts_value = _timestamp_seconds(timestamp)
    if ts_value is None:
        return False
    if abs(time.time() - ts_value) > _SIGNATURE_MAX_SKEW_SECONDS:
        return False
    signed = timestamp.encode("utf-8") + raw_body
    digest = hmac.new(
        settings.cashfree_webhook_secret.encode("utf-8"), signed, hashlib.sha256
    ).digest()
    expected = base64.b64encode(digest).decode("utf-8")
    return hmac.compare_digest(expected, signature)
