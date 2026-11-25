"""POST /auth/billing/donations/handover -- the signed hand-over to AEIV's hosted donation page.

BlissWork owns the donation record (billing-svc) and decides its amount; AEIV owns the checkout, the
payment and the verification. This route turns an existing pending donation into a short-lived signed
token and returns AEIV's URL. It never takes an amount from the browser: the browser names a donation
id, and everything signed (amount, currency, organisation, donor) is read from billing-svc's record of
that donation and from the authenticated session.

  * any LIVE member of the organisation may donate for it (the database is asked, not the JWT claim),
    and only the user who created the donation can pay it;
  * only a `pending` AEIV-owned donation gets a token (a paid, refunded, disputed or legacy Razorpay one
    gets 409), and a fresh token (new jti) may be minted for the same donation at any time;
  * the token is purpose "donation" and can open nothing else at AEIV; checkout/manage tokens, which
    come from routes/billing.py, can never open a donation (AEIV enforces both directions).
"""
from __future__ import annotations

import time
import uuid

from fastapi import APIRouter, Depends, HTTPException, status
from pydantic import BaseModel, field_validator
from sqlalchemy import text

from .. import service
from ..billing import billing_svc_client, donation, signing
from ..config import settings
from ..db import engine
from ..logging_config import log
from ..security.auth_dep import Principal, get_principal
from ..security.origin import enforce_origin
from .members_service import require_live_member

router = APIRouter(prefix="/auth/billing", tags=["billing"])
NOT_CONFIGURED = "BILLING_NOT_CONFIGURED"
NOT_PAYABLE = "DONATION_NOT_PAYABLE"
MAX_TOKENS_PER_MINUTE = 10  # per user: a reload or a retry, never a loop


class DonationHandoverRequest(BaseModel):
    donationId: str

    @field_validator("donationId")
    @classmethod
    def _uuid(cls, v: str) -> str:
        try:
            return str(uuid.UUID(v))
        except ValueError as exc:
            raise ValueError("donationId must be a UUID") from exc


def donations_available() -> bool:
    """Both halves are wired: BlissWork can sign for AEIV, and can reach billing-svc."""
    if not settings.donations_enabled:
        return False
    try:
        has_key = bool(signing.parse_secrets(settings.aeiv_api_secrets))
    except ValueError:
        has_key = False
    return has_key and billing_svc_client.is_configured()


@router.get("/donations/availability")
async def donation_availability(principal: Principal = Depends(get_principal)) -> dict:
    """Whether the AEIV-hosted donation flow is wired on this server, so the UI can say so instead of
    creating a donation it cannot pay. Separate from /auth/billing/status on purpose: donations and
    subscriptions are different business processes. Reveals no configuration, only a yes/no."""
    return {"available": donations_available()}


@router.post("/donations/handover", dependencies=[Depends(enforce_origin)])
async def donation_handover(body: DonationHandoverRequest, principal: Principal = Depends(get_principal)) -> dict:
    if not donations_available():
        raise HTTPException(status.HTTP_503_SERVICE_UNAVAILABLE,
                            {"code": NOT_CONFIGURED, "message": "donations are not configured on this server"})
    keys = signing.parse_secrets(settings.aeiv_api_secrets)
    kid, secret = keys[0]

    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_member(conn, principal)  # DB check, not just the JWT claim
    try:
        record = await billing_svc_client.get_donation(body.donationId)
    except billing_svc_client.BillingSvcError as exc:
        log.warning("donation_handover_billing_svc_failed", status=exc.status)
        raise HTTPException(status.HTTP_502_BAD_GATEWAY, "donations are temporarily unavailable") from exc
    # Someone else's donation, or none at all: the same answer, so ids cannot be probed.
    if record is None or record.get("orgId") != str(principal.org_id) or record.get("userId") != str(principal.user_id):
        raise HTTPException(status.HTTP_404_NOT_FOUND, "donation not found")
    if record.get("provider") != "aeiv" or record.get("status") != "pending":
        raise HTTPException(status.HTTP_409_CONFLICT, {"code": NOT_PAYABLE, "message": "this donation cannot be paid"})

    jti, now = uuid.uuid4().hex, int(time.time())
    async with engine.begin() as conn:
        await service.set_org_guc(conn, principal.org_id)
        recent = (await conn.execute(
            text("SELECT count(*) FROM billing_handover_tokens WHERE admin_id=:u AND purpose='donation' "
                 "AND created_at > now() - interval '1 minute'"), {"u": principal.user_id})).scalar() or 0
        if recent >= MAX_TOKENS_PER_MINUTE:
            raise HTTPException(status.HTTP_429_TOO_MANY_REQUESTS, "too many attempts; wait a moment",
                                headers={"Retry-After": "60"})
        user = await service.user_dto(conn, principal.user_id)
        org_name = (await conn.execute(text("SELECT name FROM orgs WHERE id=:o"), {"o": principal.org_id})).scalar()
        if user is None or not org_name:
            raise HTTPException(status.HTTP_404_NOT_FOUND, "not found")
        try:
            claims = donation.build_claims(
                donation_id=body.donationId, amount_minor=record.get("amountMinor"), org_id=str(principal.org_id),
                org_name=str(org_name), admin_user_id=str(principal.user_id), admin_email=str(user.email),
                jti=jti, now=now, app_url=settings.blisswork_app_url)
        except donation.InvalidDonationClaims as exc:
            log.error("donation_handover_invalid_claims", donation_id=body.donationId, reason=str(exc))
            raise HTTPException(status.HTTP_409_CONFLICT, {"code": NOT_PAYABLE, "message": "this donation cannot be paid"}) from exc
        await conn.execute(
            text("INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose, donation_id) "
                 "VALUES (:j, :o, :a, 'donation', CAST(:d AS uuid))"),
            {"j": jti, "o": principal.org_id, "a": principal.user_id, "d": body.donationId})
    token = signing.mint_handover_token(claims, kid, secret)
    log.info("donation_handover_issued", org_id=principal.org_id, donation_id=body.donationId)  # never log the token
    page = settings.aeiv_billing_page_url.rstrip("/")
    return {"url": f"{page}/donate?session={token}", "origin": settings.aeiv_billing_origin,
            "expiresIn": donation.TOKEN_TTL_SECONDS}
