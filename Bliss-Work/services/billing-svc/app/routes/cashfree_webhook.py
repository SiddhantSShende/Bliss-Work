"""Cashfree webhook receiver. No principal auth — authenticity comes
entirely from the HMAC signature (app/cashfree.verify_webhook_signature).

Idempotency / ordering: the credit_purchases row is looked up and row-locked
(`SELECT ... FOR UPDATE`) by gateway_order_id, inside a transaction, before
any status transition — this is what makes concurrent/duplicate webhook
deliveries for the same order serialize safely. Once a purchase is final
(`completed`, `refunded`) any further webhook for it is a no-op: we never
regress a completed purchase on a late/out-of-order attempt event, and we
never grant credits twice.

Cashfree semantics (docs: webhook-idempotency): one order can have multiple
payment attempts; only `PAYMENT_SUCCESS_WEBHOOK` / payment_status SUCCESS is
final. `PAYMENT_FAILED_WEBHOOK` and `PAYMENT_USER_DROPPED_WEBHOOK` describe a
single attempt and must leave the order payable, so they are recorded but do
NOT move the purchase out of `pending`. Order-level expiry/termination is
handled by reconciliation against Get Order.

Route is registered unconditionally (so it's testable without live
credentials), but every verified event's credit grant only runs if the
signature itself verifies, which requires CASHFREE_WEBHOOK_SECRET to be
configured — with no secret configured, verify_webhook_signature always
returns False and the endpoint responds 401.
"""
from __future__ import annotations

import json

from fastapi import APIRouter, HTTPException, Request
from sqlalchemy import text

from .. import cashfree
from ..db import session
from ..logging_setup import log
from ..purchase_settlement import (
    FINAL_STATUSES,
    PaidAmountMismatch,
    record_payment_attempt_failure,
    settle_purchase_success,
)

router = APIRouter()

_SUCCESS_TYPES = {"PAYMENT_SUCCESS_WEBHOOK"}
# Attempt-level outcomes, explicitly NOT terminal for the order.
_ATTEMPT_FAILURE_TYPES = {"PAYMENT_FAILED_WEBHOOK", "PAYMENT_USER_DROPPED_WEBHOOK"}


@router.post("/webhooks/cashfree")
async def cashfree_webhook(request: Request) -> dict:
    raw_body = await request.body()
    timestamp = request.headers.get("x-webhook-timestamp", "")
    signature = request.headers.get("x-webhook-signature", "")

    if not cashfree.verify_webhook_signature(raw_body, timestamp, signature):
        raise HTTPException(status_code=401, detail="invalid webhook signature")

    payload = await request.json()
    event_type = payload.get("type", "")
    data = payload.get("data", {}) or {}
    order = data.get("order", {}) or {}
    payment = data.get("payment", {}) or {}
    gateway_order_id = order.get("order_id")
    cf_order_id = order.get("cf_order_id") or order.get("order_id")
    # Use the per-attempt cf_payment_id when present: several attempts share
    # one order, and the successful one is the reference we want to store.
    payment_reference = payment.get("cf_payment_id") or cf_order_id

    if not gateway_order_id:
        # Malformed/unexpected payload shape — ack with 200 so Cashfree
        # doesn't retry forever, but do nothing.
        return {"status": "ignored", "reason": "missing order_id"}

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT * FROM credit_purchases WHERE gateway_order_id = :id FOR UPDATE"),
                {"id": gateway_order_id},
            )
        ).first()
        if row is None:
            return {"status": "ignored", "reason": "unknown order"}

        await db.execute(
            text("UPDATE credit_purchases SET gateway_last_event = :ev WHERE id = :id"),
            {"ev": json.dumps(payload), "id": row.id},
        )

        if row.status in FINAL_STATUSES:
            # Duplicate delivery or an out-of-order event after settlement.
            # No-op by design — never regress a completed purchase, never
            # re-grant, never resurrect a refund.
            await db.commit()
            return {"status": "noop", "purchaseStatus": row.status}

        if event_type in _SUCCESS_TYPES:
            # Defensive: a SUCCESS-typed event must actually carry a
            # successful payment. Never grant on a non-SUCCESS status.
            payment_status = str(payment.get("payment_status") or "SUCCESS").upper()
            if payment_status != "SUCCESS":
                await db.commit()
                return {"status": "noop", "reason": f"payment_status={payment_status}"}

            paid_amount = payment.get("payment_amount")
            if paid_amount is None:
                paid_amount = order.get("order_amount")
            paid_currency = payment.get("payment_currency") or order.get("order_currency")

            try:
                outcome = await settle_purchase_success(
                    db,
                    row,
                    payment_reference=payment_reference,
                    paid_amount=paid_amount,
                    paid_currency=paid_currency,
                    source="webhook",
                )
            except PaidAmountMismatch as exc:
                # Acknowledge so Cashfree stops retrying the same bad payload,
                # but leave the row pending and grant nothing. Reconciliation
                # will keep reporting the mismatch for manual investigation.
                log.error(
                    "cashfree_webhook_amount_mismatch",
                    purchase_id=str(row.id),
                    gateway_order_id=gateway_order_id,
                    expected_cents=exc.expected_cents,
                    expected_currency=exc.expected_currency,
                    paid_amount=exc.paid_amount,
                    paid_currency=exc.paid_currency,
                )
                await db.commit()
                return {"status": "amount_mismatch", "purchaseStatus": row.status}
            await db.commit()
            return {"status": outcome.status}

        if event_type in _ATTEMPT_FAILURE_TYPES:
            outcome = await record_payment_attempt_failure(
                db,
                row,
                event_type=event_type,
                payment_reference=payment_reference,
                source="webhook",
            )
            await db.commit()
            return {"status": outcome.action, "purchaseStatus": outcome.status}

        # Unrecognized event type — ack, no state change.
        await db.commit()
        return {"status": "noop", "reason": "unhandled event type"}
