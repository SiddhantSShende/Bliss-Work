"""RETIRED: POST /auth/billing/donations/handover -- the signed hand-over to AEIV's hosted donation page.

BlissWork now owns the whole donation flow: the browser talks to billing-svc (`/api/v1/billing/donations/...`), which creates
the Razorpay USD order, and the donor pays in Razorpay Checkout without leaving BlissWork. AEIV no longer hosts a
checkout, so this route mints NO token and returns NO AEIV URL, whatever the configuration.

Kept (instead of removed) so an old cached client gets a clear, stable answer rather than a 404 or, worse, a working
hosted checkout:
  * `POST /auth/billing/donations/handover` -> 410 Gone, code DONATION_HANDOVER_RETIRED;
  * `GET  /auth/billing/donations/availability` -> `{"available": false, "deprecated": true, "configUrl": ...}`: a
    deliberate `false` -- an old client must never offer a hosted flow that no longer exists. The authoritative
    answer is billing-svc's `GET /api/v1/billing/donations/config`.
Historical `billing_handover_tokens` rows (purpose 'donation', migration 0036) are never touched.
"""
from __future__ import annotations

from fastapi import APIRouter, Depends, HTTPException, status

from ..security.auth_dep import Principal, get_principal
from ..security.origin import enforce_origin

router = APIRouter(prefix="/auth/billing", tags=["billing"])
RETIRED = "DONATION_HANDOVER_RETIRED"
CONFIG_URL = "/api/v1/billing/donations/config"


@router.get("/donations/availability")
async def donation_availability(principal: Principal = Depends(get_principal)) -> dict:
    return {"available": False, "deprecated": True, "configUrl": CONFIG_URL}


@router.post("/donations/handover", dependencies=[Depends(enforce_origin)])
async def donation_handover(principal: Principal = Depends(get_principal)) -> dict:
    raise HTTPException(status.HTTP_410_GONE, {
        "code": RETIRED,
        "message": "donations are now paid inside BlissWork; the hosted hand-over no longer exists"})
