"""Razorpay webhook receiver. No principal auth — authenticity comes
entirely from the HMAC signature (app/razorpay.verify_webhook_signature),
computed over the EXACT raw request bytes, never a re-parsed/re-serialized
body.

Idempotency / ordering: the Razorpay order id is resolved to its purchase
through credit_purchase_attempts (app/purchase_attempts.py) — NOT read
directly off credit_purchases.gateway_order_id — so a delayed event for an
order a retry has since superseded still finds the right purchase. The
purchase row is then row-locked (`SELECT ... FOR UPDATE`) before any status
transition, exactly as the former Cashfree handler did. Once a purchase is
final (`completed`, `refunded`) any further webhook for it is a no-op for
credit-granting purposes; see app/purchase_attempts.log_double_capture for
why a second CAPTURED event still gets a distinct log line rather than
being silently indistinguishable from an ordinary duplicate webhook.

Razorpay semantics this encodes:
  - `payment.authorized`: payment approved by the bank but not yet captured.
    Not authoritative for settlement — acknowledged, no state change.
  - `payment.captured`: THE authoritative success signal. Only this (or the
    equivalent authoritative GET in the confirm endpoint / reconciliation)
    ever triggers settle_purchase_success.
  - `order.paid`: fires alongside payment.captured for the same capture.
    Treated as redundant/informational — handling only payment.captured
    keeps one single source of truth instead of two races to the same
    outcome.
  - `payment.failed`: an attempt-level failure. Recorded via
    record_payment_attempt_failure, which — like the pre-existing Cashfree
    behavior this preserves — does NOT make the purchase terminal; the
    customer can retry (a NEW order, created by routes/purchases.py's retry
    flow; Razorpay does not allow reusing a failed order's id).

Route is registered unconditionally (so it's testable without live
credentials), but every verified event's credit grant only runs if the
signature itself verifies, which requires RAZORPAY_WEBHOOK_SECRET to be
configured — with no secret configured, verify_webhook_signature always
returns False and the endpoint responds 401.
"""
from __future__ import annotations

import json

from fastapi import APIRouter, HTTPException, Request
from sqlalchemy import text

from .. import razorpay
from ..config import settings
from ..db import session
from ..logging_setup import log
from ..purchase_attempts import (
    captured_attempt_order_id,
    log_double_capture,
    mark_attempt_captured,
    mark_attempt_failed,
    resolve_purchase_id,
)
from ..purchase_settlement import (
    FINAL_STATUSES,
    PaidAmountMismatch,
    record_payment_attempt_failure,
    settle_purchase_success,
)

router = APIRouter()

_CAPTURED_EVENTS = {"payment.captured"}
_FAILED_EVENTS = {"payment.failed"}
# Acknowledged but never authoritative for settlement on their own.
_INFORMATIONAL_EVENTS = {"payment.authorized", "order.paid"}


def _paise_to_rupees_str(paise) -> str | None:
    if paise is None:
        return None
    try:
        return str(int(paise) / 100)
    except (TypeError, ValueError):
        return None


@router.post("/webhooks/razorpay")
async def razorpay_webhook(request: Request) -> dict:
    if not settings.razorpay_direct_webhook_enabled:
        # AEIV owns the one registered Razorpay webhook; this receiver must not become a second one by accident.
        raise HTTPException(status_code=404, detail="not found")
    raw_body = await request.body()
    signature = request.headers.get("x-razorpay-signature", "")

    if not razorpay.verify_webhook_signature(raw_body, signature):
        raise HTTPException(status_code=401, detail="invalid webhook signature")

    payload = await request.json()
    event_type = payload.get("event", "")
    entity = ((payload.get("payload") or {}).get("payment") or {}).get("entity") or {}
    gateway_order_id = entity.get("order_id")
    payment_id = entity.get("id")

    if not gateway_order_id:
        # Malformed/unexpected payload shape — ack with 200 so Razorpay
        # doesn't retry forever, but do nothing.
        return {"status": "ignored", "reason": "missing order_id"}

    async with session() as db:
        purchase_id = await resolve_purchase_id(db, gateway_order_id)
        if purchase_id is None:
            # Only donations created by the earlier direct-Razorpay flow. A donation whose
            # payment_provider is 'aeiv' is settled solely by AEIV (the payment authority) through
            # its authenticated events; a Razorpay event for such an order must not decide it here.
            donation = (
                await db.execute(
                    text(
                        "SELECT * FROM support_donations "
                        "WHERE gateway_order_id = :order_id AND payment_provider = 'razorpay' FOR UPDATE"
                    ),
                    {"order_id": gateway_order_id},
                )
            ).first()
            if donation is None:
                await db.commit()
                return {"status": "ignored", "reason": "unknown order"}
            if event_type in _CAPTURED_EVENTS:
                if not payment_id:
                    await db.commit()
                    return {"status": "ignored", "reason": "missing payment id"}
                if (
                    entity.get("amount") != int(donation.amount_inr_paise)
                    or entity.get("currency") != "INR"
                ):
                    log.error("razorpay_donation_webhook_amount_mismatch", donation_id=str(donation.id))
                    await db.commit()
                    return {"status": "amount_mismatch", "donationStatus": donation.status}
                if donation.status == "completed":
                    if donation.gateway_payment_id != payment_id:
                        log.error(
                            "razorpay_donation_double_capture",
                            donation_id=str(donation.id),
                            captured_payment_id=payment_id,
                        )
                    await db.commit()
                    return {"status": "noop", "donationStatus": donation.status}
                await db.execute(
                    text(
                        "UPDATE support_donations SET status = 'completed', gateway_payment_id = :payment_id, "
                        "completed_at = now() WHERE id = :id"
                    ),
                    {"payment_id": payment_id, "id": donation.id},
                )
                await db.commit()
                return {"status": "completed"}
            if event_type in _FAILED_EVENTS and donation.status != "completed":
                await db.execute(
                    text("UPDATE support_donations SET status = 'failed' WHERE id = :id"),
                    {"id": donation.id},
                )
                await db.commit()
                return {"status": "failed", "donationStatus": "failed"}
            await db.commit()
            return {"status": "noop", "donationStatus": donation.status}

        row = (
            await db.execute(
                text("SELECT * FROM credit_purchases WHERE id = :id FOR UPDATE"),
                {"id": purchase_id},
            )
        ).first()
        if row is None:
            await db.commit()
            return {"status": "ignored", "reason": "unknown purchase"}

        await db.execute(
            text("UPDATE credit_purchases SET gateway_last_event = :ev WHERE id = :id"),
            {"ev": json.dumps(payload), "id": row.id},
        )

        if row.status in FINAL_STATUSES:
            if event_type in _CAPTURED_EVENTS:
                settled_order_id = await captured_attempt_order_id(db, str(row.id))
                if settled_order_id is not None and settled_order_id != gateway_order_id:
                    # A DIFFERENT order than the one that actually settled
                    # this purchase just reported captured too — a real
                    # double charge, not a duplicate delivery of the same
                    # capture.
                    log_double_capture(
                        purchase_id=str(row.id),
                        settled_order_id=settled_order_id,
                        duplicate_order_id=gateway_order_id,
                    )
                await mark_attempt_captured(db, gateway_order_id)
            await db.commit()
            return {"status": "noop", "purchaseStatus": row.status}

        if event_type in _CAPTURED_EVENTS:
            paid_amount = _paise_to_rupees_str(entity.get("amount"))
            paid_currency = entity.get("currency")
            try:
                outcome = await settle_purchase_success(
                    db,
                    row,
                    payment_reference=payment_id,
                    paid_amount=paid_amount,
                    paid_currency=paid_currency,
                    source="webhook",
                )
            except PaidAmountMismatch as exc:
                log.error(
                    "razorpay_webhook_amount_mismatch",
                    purchase_id=str(row.id),
                    gateway_order_id=gateway_order_id,
                    expected_cents=exc.expected_cents,
                    expected_currency=exc.expected_currency,
                    paid_amount=exc.paid_amount,
                    paid_currency=exc.paid_currency,
                )
                await db.commit()
                return {"status": "amount_mismatch", "purchaseStatus": row.status}
            await mark_attempt_captured(db, gateway_order_id)
            await db.commit()
            return {"status": outcome.status}

        if event_type in _FAILED_EVENTS:
            outcome = await record_payment_attempt_failure(
                db,
                row,
                event_type=event_type,
                payment_reference=payment_id,
                source="webhook",
            )
            await mark_attempt_failed(db, gateway_order_id)
            await db.commit()
            return {"status": outcome.action, "purchaseStatus": outcome.status}

        if event_type in _INFORMATIONAL_EVENTS:
            await db.commit()
            return {"status": "noop", "reason": "informational event"}

        # Unrecognized event type — ack, no state change.
        await db.commit()
        return {"status": "noop", "reason": "unhandled event type"}
