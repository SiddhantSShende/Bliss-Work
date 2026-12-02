"""Support donations: creation, history and the configuration the UI needs.

BlissWork owns the whole donation lifecycle. This module creates the pending record (the amount is fixed HERE, in
integer cents, from the validated request) and lists the caller's history. Paying it (Razorpay Checkout) lives in
routes/donation_payments.py and settlement in app/donation_service.py; neither this module nor the browser ever
decides that a payment succeeded.

Idempotency: `Idempotency-Key` is unique per (org_id, user_id) via support_donations_user_idempotency. The insert
is `ON CONFLICT DO NOTHING` + re-read (same pattern as app/routes/purchases.py), so concurrent requests with one key
resolve to ONE donation row. The amount is fixed at creation: reusing a key with a different amount is a 409.
A donor who already has an open, still-unpaid donation is not given a second one: the same amount returns it, a
different amount supersedes it (it never reached Razorpay), and one whose order exists must be finished first.

Lookup and one-donation status live in donation_confirmation.py.
"""
from __future__ import annotations

import math
from datetime import timedelta
from decimal import Decimal

import uuid6
from fastapi import APIRouter, Header, HTTPException, Query
from sqlalchemy import text

from .. import donation_state as ds
from ..donation_service import DonationAPIError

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


PRESETS_USD = (1, 5, 10, 25)


async def _refuse_if_abusive(db, principal: Principal):
    """Before creating a NEW donation (a retry with a known Idempotency-Key never gets here):
      * at most DONATION_MAX_PER_HOUR creations per user (429 + Retry-After);
      * an open donation (pending/processing, younger than DONATION_OPEN_MINUTES) is returned for the caller to
        reuse or supersede -- see initiate_donation. Soft limits: two simultaneous requests can both pass; the
        money is protected by Razorpay's own order/receipt uniqueness and by the donation <-> order mapping."""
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
    return (
        await db.execute(
            text("SELECT * FROM support_donations WHERE user_id = :user_id AND org_id = :org_id "
                 "AND payment_provider = 'razorpay_usd' AND status IN ('pending', 'processing') "
                 "AND created_at > now() - CAST(:m AS interval) ORDER BY created_at DESC LIMIT 1 FOR UPDATE"),
            {**who, "m": timedelta(minutes=settings.donation_open_minutes)},
        )
    ).first()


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
                    'razorpay_usd', 'USD'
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


async def _supersede(db, row) -> None:
    """An earlier donation that never reached Razorpay (no order) is replaced by a new amount: cancelled, audited."""
    await db.execute(
        text("INSERT INTO support_donation_transitions (donation_id, from_status, to_status, amount_refunded_minor, trigger, note) "
             "VALUES (:id, :f, 'cancelled', 0, 'cancel', 'superseded by a new donation')"),
        {"id": str(row.id), "f": row.status})
    await db.execute(text("UPDATE support_donations SET status = 'cancelled', updated_at = now() WHERE id = :id"),
                     {"id": str(row.id)})


@router.get("/donations/config")
async def donation_config(principal: Principal = PrincipalDep) -> dict:
    """What the UI may offer. `enabled` is true ONLY when billing-svc can really create Razorpay orders (credentials
    present, not blocked by DONATIONS_ALLOW_LIVE); otherwise `reason` says why without leaking any value. The Razorpay
    KEY ID is public by design and is returned only when enabled; no secret ever appears here."""
    enabled, reason, mode = settings.donations_checkout_state
    return {
        "enabled": enabled, "reason": reason, "currency": "USD",
        "minUsd": 1, "maxUsd": settings.donation_max_usd, "presetsUsd": list(PRESETS_USD),
        "razorpayKeyId": settings.razorpay_key_id if enabled else None, "mode": mode,
        # PayPal is NOT advertised until Razorpay confirms it is enabled on the merchant account.
        "paypalEnabled": bool(enabled and settings.donations_paypal_enabled),
    }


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
            enabled, _reason, _mode = settings.donations_checkout_state
            if not enabled:
                raise DonationAPIError(503, "DONATIONS_NOT_CONFIGURED", "donations are temporarily unavailable")
            try:
                open_one = await _refuse_if_abusive(db, principal)
            except HTTPException:
                # A concurrent request with THIS key may have created the donation an instant ago, and it
                # is what the guard just saw. A retry of one request is never "another donation".
                donation = await _existing_donation_by_key(db, principal.org_id, principal.user_id, key)
                if donation is None:
                    raise
                open_one = None
            if donation is None and open_one is not None:
                if open_one.gateway_order_id or open_one.status != ds.PENDING:
                    IN_PROGRESS_REFUSED.inc()
                    raise DonationAPIError(409, "DONATION_IN_PROGRESS",
                                           "a donation is already in progress; continue to pay it, or wait for it to expire")
                if Decimal(str(open_one.amount_usd)) == body.amountUsd:
                    await db.commit()
                    return _donation_to_response(open_one)  # same amount, never paid: the donor continues with it
                await _supersede(db, open_one)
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
