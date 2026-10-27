"""Support-donation lookup and checkout-confirmation. Donation creation
(app/routes/donations.py's initiate_donation) is the only way a donation
row is created; this module only reads and resolves one."""
from __future__ import annotations

import httpx
from fastapi import APIRouter, HTTPException
from sqlalchemy import text

from .. import razorpay
from ..auth import Principal, PrincipalDep
from ..db import session
from ..donation_queries import _donation_to_response, _fetch_donation
from ..logging_setup import log
from ..schemas import ConfirmPurchaseRequest, DonationResponse

router = APIRouter()


@router.get("/donations/{donation_id}", response_model=DonationResponse)
async def get_donation(donation_id: str, principal: Principal = PrincipalDep) -> DonationResponse:
    async with session() as db:
        row = await _fetch_donation(db, donation_id, principal)
    if row is None:
        raise HTTPException(status_code=404, detail="donation not found")
    return _donation_to_response(row)


@router.post("/donations/{donation_id}/confirm", response_model=DonationResponse)
async def confirm_donation(
    donation_id: str,
    body: ConfirmPurchaseRequest,
    principal: Principal = PrincipalDep,
) -> DonationResponse:
    async with session() as db:
        row = await _fetch_donation(db, donation_id, principal)
    if row is None:
        raise HTTPException(status_code=404, detail="donation not found")
    if row.status == "completed":
        return _donation_to_response(row)
    if body.razorpayOrderId != row.gateway_order_id:
        raise HTTPException(status_code=409, detail="order id does not match this donation")
    if not razorpay.verify_checkout_signature(
        order_id=row.gateway_order_id,
        payment_id=body.razorpayPaymentId,
        signature=body.razorpaySignature,
    ):
        raise HTTPException(status_code=401, detail="invalid checkout signature")

    try:
        payment = await razorpay.get_payment(body.razorpayPaymentId)
    except (httpx.HTTPError, razorpay.RazorpayApiError) as exc:
        log.warning("razorpay_donation_confirmation_failed", donation_id=donation_id, error=type(exc).__name__)
        raise HTTPException(status_code=503, detail="could not verify donation payment yet") from exc
    if payment.get("id") != body.razorpayPaymentId or payment.get("order_id") != row.gateway_order_id:
        raise HTTPException(status_code=409, detail="payment does not match this donation")
    if payment.get("status") != "captured":
        if payment.get("status") == "failed":
            async with session() as db:
                await db.execute(
                    text("UPDATE support_donations SET status = 'failed' WHERE id = :id AND status = 'pending'"),
                    {"id": donation_id},
                )
                await db.commit()
            async with session() as db:
                refreshed = await _fetch_donation(db, donation_id, principal)
            return _donation_to_response(refreshed)
        return _donation_to_response(row)
    if payment.get("amount") != int(row.amount_inr_paise) or payment.get("currency") != "INR":
        log.error("razorpay_donation_amount_mismatch", donation_id=donation_id)
        raise HTTPException(status_code=409, detail="payment amount does not match this donation")

    async with session() as db:
        locked = (
            await db.execute(
                text("SELECT * FROM support_donations WHERE id = :id FOR UPDATE"),
                {"id": donation_id},
            )
        ).first()
        if locked is None:
            raise HTTPException(status_code=404, detail="donation not found")
        if locked.status != "completed":
            await db.execute(
                text(
                    "UPDATE support_donations SET status = 'completed', gateway_payment_id = :payment_id, "
                    "completed_at = now() WHERE id = :id"
                ),
                {"payment_id": payment["id"], "id": donation_id},
            )
        await db.commit()
        refreshed = (
            await db.execute(text("SELECT * FROM support_donations WHERE id = :id"), {"id": donation_id})
        ).first()
    return _donation_to_response(refreshed)
