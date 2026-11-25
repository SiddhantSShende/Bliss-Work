"""Support donations, paid on AEIV International's hosted checkout ("Design 1").

BlissWork owns the donation RECORD and its amount; AEIV owns payment, Razorpay and verification. This
module only creates the pending record (and lists the caller's history). It never contacts AEIV or
Razorpay and never decides that a payment succeeded: the donor is then handed to AEIV by auth-svc, which
signs this record's amount into a short-lived hand-over token (routes/billing_donation.py), and the
donation changes state only when a verified AEIV event or pull snapshot is applied
(app/donation_sync.py, reached through routes/internal_donations.py).

Idempotency: `Idempotency-Key` is unique per (org_id, user_id) via support_donations_user_idempotency.
The insert is `ON CONFLICT DO NOTHING` + re-read (same pattern as app/routes/purchases.py), so concurrent
requests with one key resolve to ONE donation row. The amount is fixed at creation: reusing a key with a
different amount is a 409, never a silent reuse of the old amount.

Lookup and one-donation status live in donation_confirmation.py.
"""
from __future__ import annotations

import math
from datetime import timedelta
from decimal import Decimal

import uuid6
from fastapi import APIRouter, Header, HTTPException, Query
from sqlalchemy import text

from ..auth import Principal, PrincipalDep
from ..config import settings
from ..db import session
from ..donation_metrics import IN_PROGRESS_REFUSED, RATE_LIMITED
from ..donation_queries import _donation_to_response, _list_donations
from ..schemas import DonationRequest, DonationResponse

router = APIRouter()

_MAX_IDEMPOTENCY_KEY = 128


async def _existing_donation_by_key(db, org_id: str, user_id: str, key: str):
    return (
        await db.execute(
            text(
                "SELECT * FROM support_donations "
                "WHERE org_id = :org_id AND user_id = :user_id AND idempotency_key = :key"
            ),
            {"org_id": org_id, "user_id": user_id, "key": key},
        )
    ).first()


async def _refuse_if_abusive(db, principal: Principal) -> None:
    """Before creating a NEW donation (a retry with a known Idempotency-Key never gets here):
      * at most DONATION_MAX_PER_HOUR creations per user, so one account cannot create donations in
        bulk (429 + Retry-After);
      * only one open donation at a time: while an earlier one is pending and younger than
        DONATION_OPEN_MINUTES the donor continues to pay that one (409) instead of starting another.
    Soft limits (two simultaneous requests can both pass); the money is protected by AEIV, not by this."""
    who = {"user_id": principal.user_id, "org_id": principal.org_id}
    window = timedelta(hours=1)
    oldest = (
        await db.execute(
            text("SELECT count(*) AS n, min(created_at) AS oldest, now() AS now FROM support_donations "
                 "WHERE user_id = :user_id AND org_id = :org_id AND created_at > now() - CAST(:w AS interval)"),
            {**who, "w": window},
        )
    ).one()
    if oldest.n >= settings.donation_max_per_hour:
        RATE_LIMITED.inc()
        retry_after = max(1, math.ceil((oldest.oldest + window - oldest.now).total_seconds()))
        raise HTTPException(status_code=429, detail="too many donations; try again later",
                            headers={"Retry-After": str(retry_after)})
    open_one = (
        await db.execute(
            text("SELECT 1 FROM support_donations WHERE user_id = :user_id AND org_id = :org_id AND status = 'pending' "
                 "AND payment_provider = 'aeiv' AND created_at > now() - CAST(:m AS interval) LIMIT 1"),
            {**who, "m": timedelta(minutes=settings.donation_open_minutes)},
        )
    ).first()
    if open_one is not None:
        IN_PROGRESS_REFUSED.inc()
        raise HTTPException(status_code=409, detail="a donation is already in progress; continue to pay it, or wait for it to expire")


async def _insert_donation(db, body: DonationRequest, principal: Principal, key: str):
    donation_id = str(uuid6.uuid7())
    return (
        await db.execute(
            text(
                """
                INSERT INTO support_donations (
                    id, user_id, org_id, amount_usd, status, idempotency_key, receipt,
                    payment_provider, currency
                ) VALUES (
                    :id, :user_id, :org_id, :amount_usd, 'pending', :key, :receipt,
                    'aeiv', 'USD'
                )
                ON CONFLICT DO NOTHING
                RETURNING *
                """
            ),
            {
                "id": donation_id,
                "user_id": principal.user_id,
                "org_id": principal.org_id,
                "amount_usd": body.amountUsd,
                "key": key,
                "receipt": f"donation_{donation_id}",
            },
        )
    ).first()


@router.get("/donations/limits")
async def donation_limits(principal: Principal = PrincipalDep) -> dict:
    """What the UI may offer: USD only, from 1 up to the configured cap (DONATION_MAX_USD)."""
    return {"currency": "USD", "minUsd": 1, "maxUsd": settings.donation_max_usd}


@router.post("/donations", response_model=DonationResponse, status_code=201)
async def initiate_donation(
    body: DonationRequest,
    principal: Principal = PrincipalDep,
    idempotency_key: str | None = Header(default=None, alias="Idempotency-Key"),
) -> DonationResponse:
    if body.amountUsd > settings.donation_max_usd:
        # A clear, specific refusal: the amount is the problem, not the payment service.
        raise HTTPException(status_code=422, detail=f"the maximum donation is {settings.donation_max_usd} USD")
    key = idempotency_key or str(uuid6.uuid7())
    if len(key) > _MAX_IDEMPOTENCY_KEY:
        raise HTTPException(status_code=400, detail="Idempotency-Key is too long")

    async with session() as db:
        donation = await _existing_donation_by_key(db, principal.org_id, principal.user_id, key)
        if donation is None:
            if not settings.donations_enabled:
                raise HTTPException(status_code=503, detail="donations are temporarily unavailable")
            try:
                await _refuse_if_abusive(db, principal)
            except HTTPException:
                # A concurrent request with THIS key may have created the donation an instant ago, and it
                # is what the guard just saw. A retry of one request is never "another donation": answer
                # with that one. A genuine refusal (nothing under this key) stays a refusal.
                donation = await _existing_donation_by_key(db, principal.org_id, principal.user_id, key)
                if donation is None:
                    raise
        if donation is None:
            donation = await _insert_donation(db, body, principal, key)
            await db.commit()
            if donation is None:
                # Another request won the race on the same idempotency key.
                donation = await _existing_donation_by_key(db, principal.org_id, principal.user_id, key)
                if donation is None:
                    raise HTTPException(status_code=409, detail="idempotent donation conflict; retry")
        else:
            await db.commit()
    if Decimal(str(donation.amount_usd)) != body.amountUsd:
        raise HTTPException(status_code=409, detail="Idempotency-Key was already used for a different amount")
    return _donation_to_response(donation)


@router.get("/donations", response_model=list[DonationResponse])
async def list_donations(
    principal: Principal = PrincipalDep,
    limit: int = Query(default=20, ge=1, le=50),
    before: str | None = Query(default=None, max_length=36),
) -> list[DonationResponse]:
    """The caller's own donations, newest first. Page with `before` = the last id seen."""
    async with session() as db:
        rows = await _list_donations(db, principal, limit, before)
    return [_donation_to_response(row) for row in rows]
