"""Razorpay Payment Gateway client — order creation, payment lookup,
checkout-signature verification, and webhook-signature verification.

Verified against Razorpay's own docs (2026-10-26):
  - Create Order: https://razorpay.com/docs/api/orders/create/
      POST https://api.razorpay.com/v1/orders, Basic-Auth key_id:key_secret.
      amount is in the smallest currency unit (paise for INR). `receipt` is
      our own opaque reference (persisted BEFORE this call, see
      app/purchase_attempts.insert_pending_attempt -- never generated and
      discarded in memory), max 40 chars, and must be UNIQUE per account --
      Razorpay itself rejects a second create_order call with a receipt
      that's already in use. That rejection is deliberately leaned on here
      as an extra safety net: retrying create_order with the SAME persisted
      receipt after an ambiguous timeout either creates the order for the
      first time, or safely discovers it already exists (see
      is_duplicate_receipt_error / find_order_by_receipt) -- it can never
      create two orders for one receipt.
      Automatic capture: sends BOTH the legacy `payment_capture: true`
      (deprecated per Razorpay's current Orders API docs -- "no longer
      required", but not documented as removed, and Razorpay's own
      versioning policy warns before removing deprecated parameters) AND
      the current documented replacement, a `payment: {capture:
      "automatic"}` object (see
      https://razorpay.com/docs/payments/payment-gateway/rainy-day/capture-settings/api/).
      Sending both is a deliberate hedge, NOT a verified-correct choice --
      which one (if either) actually governs capture for this account has
      NOT been confirmed against a live/test-mode Razorpay account in this
      change. This is a MANDATORY STAGING GATE: before relying on this in
      production, create one real test-mode order with this exact payload,
      complete a test payment, and confirm the resulting payment reaches
      `captured` without a manual capture call. If it does not, the
      account's Dashboard-level capture default must also be set to
      automatic capture; this code cannot verify or override that setting.
      IMPORTANT: a Razorpay order id maps 1:1 to a single payment ATTEMPT --
      reusing an order_id for a retry after a failed attempt is rejected by
      Razorpay. A new order must be created per retry (see
      app/routes/purchases.py's retry flow).
  - Fetch Payment: https://razorpay.com/docs/api/payments/fetch-with-id/
      GET /v1/payments/{id} -> status in {created, authorized, captured,
      refunded, failed}.
  - Fetch Payments for an Order: https://razorpay.com/docs/api/orders/fetch-payments/
      GET /v1/orders/{id}/payments -- lists every attempt against one order.
  - Fetch All Orders (by receipt, for ambiguous-timeout recovery):
      GET /v1/orders?receipt={receipt} -- NOT independently re-verified
      against a live Razorpay account in this change; flagged in the
      implementation report as needing a staging check.
  - Checkout signature: https://razorpay.com/docs/developer-tools/integrations/standard-checkout/
      razorpay_signature = HMAC-SHA256(order_id + "|" + payment_id, key_secret),
      hex digest, compared to what Checkout.js returns. order_id MUST be the
      one this server created, never trust razorpay_order_id from the client
      as the basis for the HMAC input alone.
  - Webhook signature: https://razorpay.com/docs/webhooks/validate-test/
      X-Razorpay-Signature = HMAC-SHA256(raw_request_body, webhook_secret),
      hex digest. webhook_secret is a DEDICATED dashboard secret, distinct
      from key_secret. The raw body must be hashed as received -- never
      re-parsed/re-serialized first (Razorpay's own docs warn this changes
      the bytes and breaks verification).

Single host for both test and live mode -- Razorpay distinguishes by which
key pair is configured, not by base URL (unlike Cashfree's sandbox/
production hosts).

Gating: every outbound call checks settings.razorpay_ready first and raises
RazorpayDisabledError otherwise -- callers must treat that as "gateway not
configured", never silently no-op. A missing webhook secret is a hard
failure for the same reason Cashfree's was: an order we could never verify a
webhook for must not be created.
"""
from __future__ import annotations

import hashlib
import hmac
import json

import httpx

from .config import settings

_BASE_URL = "https://api.razorpay.com/v1"
_TIMEOUT = 10.0


class RazorpayDisabledError(RuntimeError):
    """Razorpay call attempted but RAZORPAY_ENABLED is false or required
    configuration (key id/secret, webhook secret) is missing."""


class RazorpayApiError(RuntimeError):
    def __init__(self, status_code: int, body: str) -> None:
        self.status_code = status_code
        self.body = body
        super().__init__(f"razorpay API error {status_code}: {body[:500]}")


def _auth() -> tuple[str, str]:
    return (settings.razorpay_key_id, settings.razorpay_key_secret)


def _require_ready(*, api_only: bool = False) -> None:
    """`api_only` is for DONATIONS: BlissWork only calls the Razorpay API (create order, fetch payment,
    refund) and the webhook is AEIV's, so the webhook signing secret is neither needed nor held here.
    Credit purchases (api_only False) still require it, exactly as before."""
    ready = settings.razorpay_api_ready if api_only else settings.razorpay_ready
    if not ready:
        raise RazorpayDisabledError("Razorpay is not enabled/configured")


# Currencies this client will create orders in. Amounts are ALWAYS integer minor units (paise / cents).
SUPPORTED_ORDER_CURRENCIES = frozenset({"INR", "USD"})


async def create_order(
    *,
    amount_paise: int,
    receipt: str,
    notes: dict | None = None,
    currency: str = "INR",
    api_only: bool = False,
) -> dict:
    """Creates a Razorpay order for an amount already computed server-side
    (app/pricing_quote.py). Never pass a client-supplied amount here.

    amount_paise is the final amount in the currency's minor unit (paise for INR, cents for USD).
    `currency` defaults to INR so every existing credit-purchase caller is unchanged.
    `receipt` MUST be a value the caller has already durably persisted
    (app/purchase_attempts.insert_pending_attempt) before this call, and
    MUST be reused as-is on any retry of an ambiguous outcome for the same
    attempt -- see is_duplicate_receipt_error for why reuse is safe.
    """
    _require_ready(api_only=api_only)
    if currency not in SUPPORTED_ORDER_CURRENCIES:
        raise ValueError(f"unsupported order currency {currency!r}")
    if isinstance(amount_paise, bool) or not isinstance(amount_paise, int) or amount_paise <= 0:
        raise ValueError("amount must be a positive integer in minor units")
    payload = {
        "amount": amount_paise,
        "currency": currency,
        "receipt": receipt,
        # Deliberate hedge across Razorpay's legacy and current documented
        # automatic-capture configuration -- see module docstring. NOT
        # independently verified against a live account; staging gate.
        "payment_capture": True,
        "payment": {"capture": "automatic"},
        **({"notes": notes} if notes else {}),
    }
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.post("/orders", json=payload, auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    return resp.json()


def is_duplicate_receipt_error(exc: RazorpayApiError) -> bool:
    """True if `exc` is Razorpay rejecting create_order because `receipt`
    is already in use on this account -- i.e. the order from an earlier,
    ambiguous attempt at this SAME receipt already exists remotely.

    Razorpay's error responses follow {"error": {"code", "description",
    "field", "source", "step", "reason", ...}} (see
    https://razorpay.com/docs/api/errors/). This checks the structured
    "field" the error names (== "receipt") together with a semantic check
    on "description" (mentions the value already existing) -- narrower
    than a bare substring search over the whole body, which could
    otherwise misclassify an unrelated validation error (e.g. a missing or
    malformed receipt, which also mentions "receipt" but means something
    different) as a duplicate. Razorpay does not document a distinct
    machine-readable error CODE specific to this case as of this writing,
    so this remains a heuristic built from the strongest documented
    signals available -- NOT independently verified against a live
    account; treat as a staging-verification item alongside the
    automatic-capture hedge above. An unparseable or unrecognized body
    safely returns False (treated as a genuine, non-recoverable failure by
    the caller, never as "assume duplicate and skip creating a receipt")."""
    if exc.status_code != 400:
        return False
    try:
        body = json.loads(exc.body)
    except (ValueError, TypeError):
        return False
    error = body.get("error") if isinstance(body, dict) else None
    if not isinstance(error, dict):
        return False
    field = str(error.get("field") or "").strip().lower()
    description = str(error.get("description") or "").lower()
    return field == "receipt" and "exist" in description


async def find_order_by_receipt(receipt: str, *, api_only: bool = False) -> dict | None:
    """Ambiguous-create-order-timeout recovery: did Razorpay actually create
    an order for this receipt even though we never got the response? Returns
    the most recent matching order, or None if none exists yet.

    NOTE: the `receipt` filter on Fetch All Orders has not been
    independently re-verified against a live Razorpay account in this
    change -- treat this path as needing a staging-environment check before
    relying on it in production (see implementation report)."""
    _require_ready(api_only=api_only)
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.get("/orders", params={"receipt": receipt}, auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    body = resp.json()
    items = body.get("items") or []
    return items[0] if items else None


async def get_payment(payment_id: str, *, api_only: bool = False) -> dict:
    """GET /v1/payments/{id} -- authoritative status for a single payment."""
    _require_ready(api_only=api_only)
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.get(f"/payments/{payment_id}", auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    return resp.json()


async def list_order_payments(order_id: str, *, api_only: bool = False) -> list[dict]:
    """GET /v1/orders/{id}/payments -- every payment attempt against one
    order. Reconciliation's "Get Order" equivalent."""
    _require_ready(api_only=api_only)
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.get(f"/orders/{order_id}/payments", auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    body = resp.json()
    return body.get("items") or []


async def list_payment_refunds(payment_id: str, *, api_only: bool = True) -> list[dict]:
    """GET /v1/payments/{id}/refunds -- every refund of one payment with Razorpay's own refund status
    (pending | processed | failed). A refund counts only once it is `processed`."""
    _require_ready(api_only=api_only)
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.get(f"/payments/{payment_id}/refunds", params={"count": 100}, auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    return resp.json().get("items") or []


async def create_refund(
    *, payment_id: str, amount_minor: int, notes: dict | None = None, receipt: str | None = None, api_only: bool = True
) -> dict:
    """POST /v1/payments/{id}/refund. The caller has already persisted its own refund row (with an
    idempotency key carried in `notes`) so an ambiguous outcome can be matched afterwards by listing the
    payment's refunds; a 2xx here means "accepted", NOT "refunded" -- read `status` from the response and
    keep re-reading it from the provider."""
    _require_ready(api_only=api_only)
    if isinstance(amount_minor, bool) or not isinstance(amount_minor, int) or amount_minor <= 0:
        raise ValueError("refund amount must be a positive integer in minor units")
    payload: dict = {"amount": amount_minor, "speed": "normal"}
    if notes:
        payload["notes"] = notes
    if receipt:
        payload["receipt"] = receipt
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.post(f"/payments/{payment_id}/refund", json=payload, auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    return resp.json()


async def get_refund(refund_id: str, *, api_only: bool = True) -> dict:
    """GET /v1/refunds/{id}."""
    _require_ready(api_only=api_only)
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.get(f"/refunds/{refund_id}", auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    return resp.json()


async def get_dispute(dispute_id: str, *, api_only: bool = True) -> dict:
    """GET /v1/disputes/{id} -- payment_id, amount, status (open | under_review | won | lost | closed), reason_code, phase."""
    _require_ready(api_only=api_only)
    async with httpx.AsyncClient(base_url=_BASE_URL, timeout=_TIMEOUT) as client:
        resp = await client.get(f"/disputes/{dispute_id}", auth=_auth())
    if resp.status_code >= 400:
        raise RazorpayApiError(resp.status_code, resp.text)
    return resp.json()


def verify_checkout_signature(*, order_id: str, payment_id: str, signature: str) -> bool:
    """razorpay_signature = HMAC-SHA256(order_id + "|" + payment_id, key_secret),
    hex digest. `order_id` MUST be the one THIS SERVER created for the
    purchase/attempt being confirmed -- callers must never substitute a
    client-supplied order_id into this check."""
    if not settings.razorpay_key_secret:
        return False
    if not order_id or not payment_id or not signature:
        return False
    message = f"{order_id}|{payment_id}".encode("utf-8")
    expected = hmac.new(settings.razorpay_key_secret.encode("utf-8"), message, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, signature)


def verify_webhook_signature(raw_body: bytes, signature: str) -> bool:
    """X-Razorpay-Signature = HMAC-SHA256(raw_body, webhook_secret), hex
    digest. raw_body must be the exact bytes received -- never re-parsed/
    re-serialized JSON, which Razorpay's own docs call out as a common cause
    of false verification failures (and, if done carelessly in the other
    direction, a way a tampered body could still verify)."""
    if not settings.razorpay_webhook_secret:
        return False
    if not signature:
        return False
    expected = hmac.new(settings.razorpay_webhook_secret.encode("utf-8"), raw_body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, signature)
