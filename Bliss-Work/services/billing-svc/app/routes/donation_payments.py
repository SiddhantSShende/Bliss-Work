"""Donation payment lifecycle (BlissWork-owned Razorpay USD orders). Thin HTTP layer over app/donation_service.py.

  POST /donations/{id}/checkout   create (or reuse) the Razorpay order; returns only what Checkout needs
  POST /donations/{id}/verify     the browser's Checkout callback: signature check, then Razorpay is asked
  POST /donations/{id}/refresh    re-read Razorpay (polling while "processing", or after a failed attempt)
  POST /donations/{id}/cancel     the donor dismissed Checkout
  GET  /donations/{id}/receipt    receipt data once the donation is confirmed
  POST /admin/donations/{id}/refund   platform operator: refund a confirmed donation

Every donor route is scoped to the caller's (org_id, user_id) from the verified JWT; another user's or another
organisation's donation answers 404, indistinguishable from "does not exist". None of these routes decides that
money arrived: that is app/donation_service.sync_donation, from Razorpay's own answer.
"""
from __future__ import annotations

from fastapi import APIRouter

from .. import donation_service as svc
from ..auth import Principal, PrincipalDep
from ..donation_queries import _donation_to_response
from ..platform_authz import PlatformOperatorDep
from ..schemas import DonationRefundRequest, DonationResponse, DonationVerifyRequest

router = APIRouter()


@router.post("/donations/{donation_id}/checkout")
async def start_checkout(donation_id: str, principal: Principal = PrincipalDep) -> dict:
    co = await svc.create_checkout(donation_id, principal)
    return svc.checkout_payload(principal, co)


@router.post("/donations/{donation_id}/verify", response_model=DonationResponse)
async def verify_payment(donation_id: str, body: DonationVerifyRequest, principal: Principal = PrincipalDep) -> DonationResponse:
    row = await svc.verify_checkout(
        donation_id, principal, order_id=body.razorpayOrderId, payment_id=body.razorpayPaymentId,
        signature=body.razorpaySignature)
    return _donation_to_response(row)


@router.post("/donations/{donation_id}/refresh", response_model=DonationResponse)
async def refresh_donation(donation_id: str, principal: Principal = PrincipalDep) -> DonationResponse:
    return _donation_to_response(await svc.refresh(donation_id, principal))


@router.post("/donations/{donation_id}/cancel", response_model=DonationResponse)
async def cancel_donation(donation_id: str, principal: Principal = PrincipalDep) -> DonationResponse:
    return _donation_to_response(await svc.cancel(donation_id, principal))


@router.get("/donations/{donation_id}/receipt")
async def donation_receipt(donation_id: str, principal: Principal = PrincipalDep) -> dict:
    return await svc.get_receipt(donation_id, principal)


@router.post("/admin/donations/{donation_id}/refund")
async def refund_donation(donation_id: str, body: DonationRefundRequest, principal: Principal = PlatformOperatorDep) -> dict:
    from ..donation_queries import parse_donation_id
    return await svc.refund_donation(
        parse_donation_id(donation_id), amount_minor=body.amountMinor, reason=body.reason,
        idempotency_key=body.idempotencyKey, actor=principal.user_id)
