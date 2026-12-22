"""Authenticated billing endpoints. BlissWork shows status and hands the admin
over to AEIV; it has no plan picker, price, or payment form.

  GET  /auth/billing/status     any member (admins get the full picture)
  POST /auth/billing/handover   owner/admin -> signed redirect URL to AEIV (purpose: checkout | manage | add_seats)
  POST /auth/billing/refresh    owner/admin -> one signed pull of AEIV's snapshot
"""
from __future__ import annotations

import time
import uuid
from typing import Literal

from fastapi import APIRouter, Depends, HTTPException, status
from pydantic import BaseModel, Field, StrictInt, model_validator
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


MAX_ADDITIONAL_SEATS = 1000  # AEIV's add-seats token refuses `additional_qty` above this (and any total above its plan ceiling)


class HandoverRequest(BaseModel):
    purpose: Literal["checkout", "manage", "add_seats"]
    # add_seats only: how many seats to ADD to the running subscription (not the new total).
    requested_seats: StrictInt | None = Field(default=None, ge=1, le=MAX_ADDITIONAL_SEATS)

    @model_validator(mode="after")
    def _seats_only_with_add_seats(self):
        if (self.purpose == "add_seats") != (self.requested_seats is not None):
            raise ValueError("requested_seats is required for, and only valid with, purpose add_seats")
        return self


SEAT_PURCHASE_UNAVAILABLE = "SEAT_PURCHASE_UNAVAILABLE"
ADD_SEATS_DISABLED = "ADD_SEATS_DISABLED"
SEAT_LIMIT_EXCEEDED = "SEAT_LIMIT_EXCEEDED"
PENDING_WINDOW_HOURS = 24  # how long a started, unconfirmed seat purchase is shown as "pending"


def _can_add_seats(e: entitlement.Entitlement) -> bool:
    """Seats are bought on a RUNNING, verified, paid AEIV subscription. Not on a trial, a complimentary grant, a lapsed or
    cancelling subscription: those buy a (new) subscription through checkout, which is a different flow."""
    return settings.aeiv_add_seats_enabled and e.paid and not e.complimentary and e.status in (Status.ACTIVE, Status.RENEWAL_DUE) \
        and not e.cancel_at_period_end and e.member_limit < settings.aeiv_seat_ceiling(e.plan_type)


def _max_additional(plan_type: str | None, member_limit: int) -> int:
    """How many seats AEIV would still sell on this plan: its plan ceiling less what the subscription already has."""
    return max(0, min(MAX_ADDITIONAL_SEATS, settings.aeiv_seat_ceiling(plan_type) - member_limit))


def _iso(d):
    return d.isoformat().replace("+00:00", "Z") if d else None


@router.get("/status")
async def billing_status(principal: Principal = Depends(get_principal)) -> dict:
    is_admin = "org_admin" in principal.roles
    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        e = await entitlement.get_entitlement(conn, principal.org_id)
        pending = (await conn.execute(
            text("SELECT requested_seats, created_at FROM subscription_seat_requests WHERE org_id=:o AND status='pending' "
                 "AND created_at > now() - make_interval(hours => :h) ORDER BY created_at DESC LIMIT 1"),
            {"o": principal.org_id, "h": PENDING_WINDOW_HOURS})).mappings().first() if is_admin else None
    base = {"status": e.status.value, "access": e.access, "isAdmin": is_admin}
    if not is_admin:
        return base  # members learn only whether the org is usable
    complimentary = {"paymentStatus": "NOT_REQUIRED", "paymentAmountMinor": 0, "autoRenew": False} \
        if e.complimentary else {}
    seats = {"canAddSeats": _can_add_seats(e), "maxAdditionalSeats": _max_additional(e.plan_type, e.member_limit),
             "pendingSeatRequest": None if pending is None else
             {"requestedSeats": pending["requested_seats"], "requestedAt": _iso(pending["created_at"])}}
    return base | complimentary | seats | {
        "subscriptionType": e.subscription_type, "planType": e.plan_type, "memberLimit": e.member_limit, "activeMembers": e.active_members,
        "reservedInvitations": e.reserved_invitations, "availableSeats": e.available_seats,
        "overLimit": e.over_limit, "trialEndsAt": _iso(e.trial_ends_at), "periodStart": _iso(e.current_period_start),
        "periodEnd": _iso(e.current_period_end),
        "nextBillingDate": _iso(e.next_billing_date), "cancelAtPeriodEnd": e.cancel_at_period_end,
        "suspendAt": _iso(e.suspend_at), "deleteAt": _iso(e.delete_at), "billedBy": "AEIV Global",
    }


@router.post("/handover", dependencies=[Depends(enforce_origin)])
async def handover(body: HandoverRequest, principal: Principal = Depends(require_org_admin)) -> dict:
    if body.purpose == "add_seats" and not settings.aeiv_add_seats_enabled:
        # Enforced here, on the server: hiding the button is a courtesy, this is the control. Nothing is minted or stored.
        raise HTTPException(status.HTTP_403_FORBIDDEN, {"code": ADD_SEATS_DISABLED,
                                                       "message": "buying additional seats is not available right now"})
    keys = signing.parse_secrets(settings.aeiv_api_secrets)
    if not keys:
        # The server has no credentials for AEIV: nothing the admin can retry. A
        # machine-readable code lets the UI say so instead of "try again".
        raise HTTPException(status.HTTP_503_SERVICE_UNAVAILABLE,
                            {"code": BILLING_NOT_CONFIGURED, "message": "billing is not configured on this server"})
    kid, secret = keys[0]
    jti = uuid.uuid4().hex
    now = int(time.time())
    seat_claims: dict = {}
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
        if body.purpose == "add_seats":
            # Bound to THIS organisation's own running subscription, read under the row lock: the request records the
            # subscription id and seat count it was made against, and a confirmation must match them.
            row = await entitlement.lock_row(conn, principal.org_id)
            if not _can_add_seats(ent) or not row["aeiv_subscription_id"]:
                raise HTTPException(status.HTTP_409_CONFLICT, {
                    "code": SEAT_PURCHASE_UNAVAILABLE,
                    "message": "seats can only be added to an active, paid subscription"})
            room = _max_additional(row["plan_type"], row["member_limit"])
            if body.requested_seats > room:
                raise HTTPException(status.HTTP_400_BAD_REQUEST, {
                    "code": SEAT_LIMIT_EXCEEDED, "message": f"at most {room} more seats can be added"})
            await conn.execute(
                text("INSERT INTO subscription_seat_requests (request_id, org_id, admin_id, aeiv_subscription_id, "
                     "base_quantity, requested_seats) VALUES (:j,:o,:a,:s,:b,:n)"),
                {"j": jti, "o": principal.org_id, "a": principal.user_id, "s": row["aeiv_subscription_id"],
                 "b": row["member_limit"], "n": body.requested_seats})
            # The canonical add_seats claims (docs/aeiv-seat-contract-reconciliation-final.md 3.1): exactly these two, named as AEIV
            # reads them. No price, no total: AEIV derives both from its own subscription, and BlissWork never sends a quantity it
            # could be held to other than the seats to ADD.
            seat_claims = {"subscription_id": row["aeiv_subscription_id"], "additional_qty": body.requested_seats}
        await conn.execute(
            text("INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose) VALUES (:j,:o,:a,:p)"),
            {"j": jti, "o": principal.org_id, "a": principal.user_id, "p": body.purpose})
    claims = {"purpose": body.purpose, "org_id": str(principal.org_id), "org_name": str(org_name)[:200],
              "admin_user_id": str(principal.user_id), "admin_email": str(user.email), "jti": jti,
              "iat": now, "exp": now + TOKEN_TTL_SECONDS} | seat_claims
    if settings.blisswork_app_url:
        claims["return_url"] = settings.blisswork_app_url.rstrip("/") + "/app/settings/billing?billing=return"
    token = signing.mint_handover_token(claims, kid, secret)
    page = settings.aeiv_billing_page_url.rstrip("/")
    url = {"manage": f"{page}/manage", "add_seats": f"{page}/add-seats"}.get(body.purpose, page)
    log.info("billing_handover_issued", org_id=principal.org_id, purpose=body.purpose,
             requested_seats=body.requested_seats)  # never log the token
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
    if out is not None and out.detail == "seat_purchase_pending":
        # AEIV already shows the new seat count but its confirming event has not reached us: nothing is granted yet.
        return {"applied": False, "result": "seat_purchase_pending"}
    return {"applied": bool(out and out.status == "processed"), "result": out.status if out else "no_subscription"}
