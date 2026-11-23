"""Authenticated billing endpoints. BlissWork shows status and hands the admin
over to AEIV; it has no plan picker, price, or payment form.

  GET  /auth/billing/status     any member (admins get the full picture)
  POST /auth/billing/handover   owner/admin -> signed redirect URL to AEIV
  POST /auth/billing/refresh    owner/admin -> one signed pull of AEIV's snapshot
"""
from __future__ import annotations

import time
import uuid
from typing import Literal

from fastapi import APIRouter, Depends, HTTPException, Request, status
from pydantic import BaseModel
from sqlalchemy import text

from .. import service
from ..billing import aeiv_client, entitlement, reconcile, signing
from ..billing.state_machine import Status
from ..config import settings
from ..db import engine
from ..logging_config import log
from ..security.auth_dep import Principal, get_principal, require_org_admin
from ..security.origin import enforce_origin
from .members_service import require_live_admin

router = APIRouter(prefix="/auth/billing", tags=["billing"])
TOKEN_TTL_SECONDS = 600
BILLING_NOT_CONFIGURED = "BILLING_NOT_CONFIGURED"
COMPLIMENTARY_ACTIVE = "COMPLIMENTARY_ACTIVE"


class HandoverRequest(BaseModel):
    purpose: Literal["checkout", "manage"]


def _iso(d):
    return d.isoformat().replace("+00:00", "Z") if d else None


@router.get("/status")
async def billing_status(principal: Principal = Depends(get_principal)) -> dict:
    is_admin = "org_admin" in principal.roles
    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        e = await entitlement.get_entitlement(conn, principal.org_id)
    base = {"status": e.status.value, "access": e.access, "isAdmin": is_admin}
    if not is_admin:
        return base  # members learn only whether the org is usable
    complimentary = {"paymentStatus": "NOT_REQUIRED", "paymentAmountMinor": 0, "autoRenew": False} \
        if e.complimentary else {}
    return base | complimentary | {
        "subscriptionType": e.subscription_type, "planType": e.plan_type, "memberLimit": e.member_limit, "activeMembers": e.active_members,
        "reservedInvitations": e.reserved_invitations, "availableSeats": e.available_seats,
        "overLimit": e.over_limit, "trialEndsAt": _iso(e.trial_ends_at), "periodStart": _iso(e.current_period_start),
        "periodEnd": _iso(e.current_period_end),
        "nextBillingDate": _iso(e.next_billing_date), "cancelAtPeriodEnd": e.cancel_at_period_end,
        "suspendAt": _iso(e.suspend_at), "deleteAt": _iso(e.delete_at), "billedBy": "AEIV Global",
    }


@router.post("/handover", dependencies=[Depends(enforce_origin)])
async def handover(body: HandoverRequest, principal: Principal = Depends(require_org_admin)) -> dict:
    keys = signing.parse_secrets(settings.aeiv_api_secrets)
    if not keys:
        # The server has no credentials for AEIV: nothing the admin can retry. A
        # machine-readable code lets the UI say so instead of "try again".
        raise HTTPException(status.HTTP_503_SERVICE_UNAVAILABLE,
                            {"code": BILLING_NOT_CONFIGURED, "message": "billing is not configured on this server"})
    kid, secret = keys[0]
    jti = uuid.uuid4().hex
    now = int(time.time())
    async with engine.begin() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_admin(conn, principal)  # DB check, not just the JWT claim
        # A live complimentary grant has no AEIV subscription behind it, and AEIV events
        # are not applied over it, so a checkout started now could take a payment that
        # never reaches this organization. Refuse before any token is minted.
        ent = await entitlement.get_entitlement(conn, principal.org_id)
        if ent.complimentary and ent.status == Status.ACTIVE:
            raise HTTPException(status.HTTP_409_CONFLICT, {
                "code": COMPLIMENTARY_ACTIVE,
                "message": "this organization has a complimentary subscription; there is nothing to buy or manage"})
        user = await service.user_dto(conn, principal.user_id)
        org_name = (await conn.execute(text("SELECT name FROM orgs WHERE id=:o"), {"o": principal.org_id})).scalar()
        if user is None or not org_name:
            raise HTTPException(status.HTTP_404_NOT_FOUND, "not found")
        await conn.execute(
            text("INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose) VALUES (:j,:o,:a,:p)"),
            {"j": jti, "o": principal.org_id, "a": principal.user_id, "p": body.purpose})
    claims = {"purpose": body.purpose, "org_id": str(principal.org_id), "org_name": str(org_name)[:200],
              "admin_user_id": str(principal.user_id), "admin_email": str(user.email), "jti": jti,
              "iat": now, "exp": now + TOKEN_TTL_SECONDS}
    if settings.blisswork_app_url:
        claims["return_url"] = settings.blisswork_app_url.rstrip("/") + "/app/settings/billing?billing=return"
    token = signing.mint_handover_token(claims, kid, secret)
    page = settings.aeiv_billing_page_url.rstrip("/")
    url = f"{page}/manage" if body.purpose == "manage" else page
    log.info("billing_handover_issued", org_id=principal.org_id, purpose=body.purpose)  # never log the token
    return {"url": f"{url}?session={token}", "origin": settings.aeiv_billing_origin, "expiresIn": TOKEN_TTL_SECONDS}


@router.post("/refresh", dependencies=[Depends(enforce_origin)])
async def refresh(principal: Principal = Depends(require_org_admin)) -> dict:
    """Snapshot-on-return: one signed GET of AEIV's current state for this org,
    applied through the same idempotent path as an event."""
    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_admin(conn, principal)
    try:
        out = await reconcile.pull_snapshot(principal.org_id)
    except aeiv_client.AeivError as exc:
        log.warning("billing_refresh_failed", org_id=principal.org_id, status=exc.status)
        raise HTTPException(status.HTTP_502_BAD_GATEWAY, "billing provider unavailable") from exc
    return {"applied": bool(out and out.status == "processed"), "result": out.status if out else "no_subscription"}
