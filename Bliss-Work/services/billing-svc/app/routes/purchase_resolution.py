"""The two ways a `pending` credit purchase created by initiate_purchase
(app/routes/purchases.py) reaches a resolved outcome.

retry_purchase: a genuine retry (new order for a NEW attempt), gated on an
AUTHORITATIVE server-side check that the current attempt can no longer
succeed (see `attempt_cannot_succeed`) — never on a browser dismiss/cancel
callback or an ambiguous timeout. Every order ever created for a purchase is
recorded in `credit_purchase_attempts` (app/purchase_attempts.py), which is
what lets a late/delayed result for a superseded order still resolve to its
purchase. Shares the advisory-lock order-creation/recovery state machine
(app/purchase_order_orchestration.py) with initiate_purchase.

confirm_purchase: checkout-success confirmation. A valid checkout signature
proves the Checkout response is authentic — it is NOT, by itself, evidence
of a captured payment, so it never grants credits on its own. This endpoint
independently fetches the authoritative payment record from Razorpay and
only then hands off to the exact same centralized settlement function
(purchase_settlement.settle_purchase_success) a webhook would use, under the
same row lock and FINAL_STATUSES guard.
"""
from __future__ import annotations

from fastapi import APIRouter, HTTPException
from sqlalchemy import text

from .. import razorpay
from ..auth import OrgAdminDep, Principal
from ..db import session
from .. import purchase_order_orchestration
from ..purchase_attempts import attempt_cannot_succeed, mark_attempt_captured
from ..purchase_queries import _fetch_purchase, _fetch_purchase_for_org, _latest_attempt, _row_to_response
from ..purchase_settlement import FINAL_STATUSES, PaidAmountMismatch, settle_purchase_success
from ..schemas import ConfirmPurchaseRequest, PurchaseResponse

router = APIRouter()


@router.post("/purchases/{purchase_id}/retry", response_model=PurchaseResponse)
async def retry_purchase(purchase_id: str, principal: Principal = OrgAdminDep) -> PurchaseResponse:
    async with session() as db:
        row = await _fetch_purchase_for_org(db, purchase_id, principal.org_id)
        if row is None:
            raise HTTPException(status_code=404, detail="purchase not found")
        if row.status != "pending":
            raise HTTPException(status_code=409, detail="purchase is not retryable")
        attempt = await _latest_attempt(db, purchase_id)
        await db.commit()

    if attempt is not None and attempt.status == "captured":
        raise HTTPException(status_code=409, detail="purchase already captured")
    if attempt is not None and attempt.gateway_order_id is not None and attempt.status == "pending":
        # Authoritative check: can this specific order still succeed?
        # Never trust a client-reported dismiss/cancel. An order with an
        # authorized-or-captured payment is NOT eligible (Razorpay itself
        # would reject a new attempt in that state); `failed`/`refunded`
        # evidence is required (see attempt_cannot_succeed's docstring for
        # why refunded counts too).
        payments = await razorpay.list_order_payments(attempt.gateway_order_id)
        if not attempt_cannot_succeed(payments):
            raise HTTPException(
                status_code=409,
                detail="current attempt is not confirmed failed yet; cannot retry",
            )
    # Remaining cases, all of which `retry_purchase` allows:
    #  - attempt is None (no order was ever created for this purchase yet),
    #  - attempt.gateway_order_id is None (an earlier create_order call is
    #    still ambiguous -- the claim below will resolve/recover it, reusing
    #    its persisted receipt, not create a new one), or
    #  - attempt.status == "failed" already (confirmed by a webhook/
    #    reconciliation, or by the authoritative check just above).

    claim = await purchase_order_orchestration._claim_order_lock(purchase_id)
    if claim is None:
        raise HTTPException(status_code=409, detail="a retry is already in progress for this purchase")
    try:
        # Short, dedicated session: re-verify nothing changed between the
        # pre-check above and acquiring the claim, and supersede the old
        # attempt if applicable -- closed BEFORE any network call below, so
        # no ordinary pooled connection is held across it.
        async with session() as db:
            row = await _fetch_purchase_for_org(db, purchase_id, principal.org_id)
            if row is None or row.status != "pending":
                raise HTTPException(status_code=409, detail="purchase is no longer retryable")
            current = await _latest_attempt(db, purchase_id)
            if (attempt is None) != (current is None) or (attempt is not None and current.id != attempt.id):
                raise HTTPException(status_code=409, detail="a different retry already completed")

            # Only supersede a RESOLVED, confirmed-terminal attempt. An
            # ambiguous attempt (gateway_order_id IS NULL) is left alone --
            # _create_or_recover_order will find and reuse it below.
            if attempt is not None and attempt.gateway_order_id is not None and attempt.status != "captured":
                await db.execute(
                    text(
                        "UPDATE credit_purchase_attempts SET status = 'superseded', superseded_at = now() "
                        "WHERE id = :id"
                    ),
                    {"id": attempt.id},
                )
            await db.commit()
            amount_paise = int(row.total_payable_inr_cents or row.amount_cents)

        # No ordinary database session is open here -- only the dedicated
        # advisory-lock connection (no transaction, no row) spans this call.
        gateway_order_id = await purchase_order_orchestration._create_or_recover_order(purchase_id, amount_paise)
        if gateway_order_id is None:
            raise HTTPException(
                status_code=503,
                detail="gateway timeout; retry status unconfirmed, check back before retrying again",
            )

        # Fresh, short session opened only now that the network call(s)
        # have completed.
        async with session() as db:
            refreshed = await _fetch_purchase(db, purchase_id)
        return _row_to_response(refreshed)
    finally:
        await purchase_order_orchestration._release_order_lock(claim, purchase_id)


@router.post("/purchases/{purchase_id}/confirm", response_model=PurchaseResponse)
async def confirm_purchase(
    purchase_id: str, body: ConfirmPurchaseRequest, principal: Principal = OrgAdminDep
) -> PurchaseResponse:
    async with session() as db:
        row = await _fetch_purchase_for_org(db, purchase_id, principal.org_id)
        if row is None:
            raise HTTPException(status_code=404, detail="purchase not found")

    if row.status in FINAL_STATUSES:
        return _row_to_response(row)

    # The signature MUST be checked against the order id THIS SERVER
    # created and stored — never the client-supplied order id — otherwise a
    # forged mismatched order/payment pair could pass verification.
    if body.razorpayOrderId != row.gateway_order_id:
        raise HTTPException(status_code=409, detail="order id does not match this purchase's current attempt")
    if not razorpay.verify_checkout_signature(
        order_id=row.gateway_order_id,
        payment_id=body.razorpayPaymentId,
        signature=body.razorpaySignature,
    ):
        raise HTTPException(status_code=401, detail="invalid checkout signature")

    try:
        payment = await razorpay.get_payment(body.razorpayPaymentId)
    except razorpay.RazorpayApiError:
        # Can't confirm right now; the webhook or reconciliation will catch
        # it. Report current (unsettled) state rather than guessing.
        return _row_to_response(row)

    if payment.get("order_id") != row.gateway_order_id or payment.get("status") != "captured":
        # Not captured (yet) — frontend keeps polling; never settle on an
        # authorization or any non-captured status.
        return _row_to_response(row)

    async with session() as db:
        locked = (
            await db.execute(
                text("SELECT * FROM credit_purchases WHERE id = :id FOR UPDATE"),
                {"id": purchase_id},
            )
        ).first()
        if locked is None:
            raise HTTPException(status_code=404, detail="purchase not found")
        if locked.status in FINAL_STATUSES:
            await db.commit()
            return _row_to_response(locked)

        paid_amount = str(int(payment["amount"]) / 100)
        try:
            await settle_purchase_success(
                db,
                locked,
                payment_reference=payment["id"],
                paid_amount=paid_amount,
                paid_currency=payment.get("currency"),
                source="checkout_confirm",
            )
        except PaidAmountMismatch:
            await db.commit()
            return _row_to_response(locked)
        await mark_attempt_captured(db, row.gateway_order_id)
        await db.commit()
        refreshed = await _fetch_purchase(db, purchase_id)
    return _row_to_response(refreshed)
