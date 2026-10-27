"""Credit-purchase quote, initiation, and lookup endpoints. org_admin-gated
(reuses OrgAdminDep, same as balance.py's /balance/reconcile).

Pricing is computed ENTIRELY server-side (app/pricing_quote.py) from
credits + live FX only — the client never supplies price/tax/rate, and
org_id always comes from the authenticated principal, never the request
body.

Idempotency: `Idempotency-Key` is unique per org (migrations/0007). The
insert is `ON CONFLICT DO NOTHING` + re-read, so two concurrent requests with
the same key both return the SAME purchase row instead of one hitting the
unique index and 500ing. The row is committed before the Razorpay call, so a
gateway timeout/error leaves a recoverable `pending` row. `initiate_purchase`
creates at most ONE order (the first attempt) for a purchase; replaying the
same Idempotency-Key never creates a second one.

A genuine retry (new order for a NEW attempt) and checkout-confirmation live
in app/routes/purchase_resolution.py. The order-creation/recovery state
machine itself (advisory lock, durable receipts, ambiguous-timeout recovery
per migrations/0009) lives in app/purchase_order_orchestration.py, shared by
initiate_purchase here and retry_purchase there.
"""
from __future__ import annotations

import json
import uuid6

from fastapi import APIRouter, Header, HTTPException
from sqlalchemy import text

from .. import pricing_quote
from ..auth import OrgAdminDep, Principal
from ..db import session
from .. import purchase_order_orchestration
from ..purchase_queries import (
    _existing_by_key,
    _fetch_purchase_for_org,
    _has_completed_purchase,
    _row_to_response,
)
from ..schemas import InitiatePurchaseRequest, PurchaseResponse, QuoteRequest, QuoteResponse

router = APIRouter()


@router.post("/purchases/quote", response_model=QuoteResponse)
async def quote_purchase(body: QuoteRequest, principal: Principal = OrgAdminDep) -> QuoteResponse:
    async with session() as db:
        min_credits = await pricing_quote.first_purchase_min_credits(db)
        if body.credits < min_credits and not await _has_completed_purchase(db, principal.org_id):
            raise HTTPException(
                status_code=422,
                detail=f"first purchase must be at least {min_credits} credits",
            )
        q = await pricing_quote.compute_quote(db, body.credits, body.displayCurrency)
        await db.commit()  # fx_rate_cache may have been written (app/fx.py)
    return QuoteResponse(
        credits=q.credits,
        baseUsd=str(q.base_usd),
        baseInr=str(q.base_inr),
        gstInr=str(q.gst_inr),
        totalPayableInr=str(q.total_inr),
        displayCurrency=q.display_currency,
        displayCurrencyAmount=str(q.display_currency_amount) if q.display_currency_amount is not None else None,
        fxRate=str(q.usd_to_inr_rate),
        fxSource=q.fx_source,
        minCredits=min_credits,
    )


@router.post("/purchases", response_model=PurchaseResponse, status_code=201)
async def initiate_purchase(
    body: InitiatePurchaseRequest,
    principal: Principal = OrgAdminDep,
    idempotency_key: str | None = Header(default=None, alias="Idempotency-Key"),
) -> PurchaseResponse:
    key = idempotency_key or str(uuid6.uuid7())

    async with session() as db:
        existing = await _existing_by_key(db, principal.org_id, key)
        if existing is not None:
            # Retry with the same key: return the SAME row, never create a
            # second one, and never recompute the price. If the previous
            # order-creation call failed/timed out, this is the recovery
            # path for THAT (the first attempt only — see
            # _try_create_first_order's docstring).
            await db.commit()
            row = await purchase_order_orchestration._try_create_first_order(existing)
            await db.commit()
            return _row_to_response(row)

        min_credits = await pricing_quote.first_purchase_min_credits(db)
        if body.credits < min_credits and not await _has_completed_purchase(db, principal.org_id):
            raise HTTPException(
                status_code=422,
                detail=f"first purchase must be at least {min_credits} credits",
            )

        q = await pricing_quote.compute_quote(db, body.credits, body.displayCurrency)

        purchase_id = str(uuid6.uuid7())
        amount_cents = q.as_cents(q.total_inr)

        # ON CONFLICT DO NOTHING (no target) is deliberate: it also covers
        # the partial unique index on (org_id, idempotency_key), so a
        # concurrent duplicate cannot surface as a unique-violation 500.
        # gateway_order_id starts NULL — Razorpay, not us, assigns it once
        # _try_create_first_order succeeds below.
        inserted = (
            await db.execute(
                text(
                    """
                    INSERT INTO credit_purchases (
                        id, org_id, credits, amount_cents, currency, payment_provider, status,
                        idempotency_key, requested_credits, display_currency, display_currency_amount,
                        uplift_pct, calculation_breakdown,
                        fx_rate_used, fx_rate_source, fx_quoted_at,
                        base_inr_cents, gst_inr_cents, total_payable_inr_cents
                    ) VALUES (
                        :id, :org, :credits, :amount_cents, 'inr', 'razorpay', 'pending',
                        :key, :req_credits, :disp_ccy, :disp_amt,
                        :uplift_pct, :breakdown,
                        :fx_rate, :fx_source, :fx_quoted_at,
                        :base_inr_cents, :gst_inr_cents, :total_inr_cents
                    )
                    ON CONFLICT DO NOTHING
                    RETURNING *
                    """
                ),
                {
                    "id": purchase_id,
                    "org": principal.org_id,
                    "credits": q.credits,
                    "amount_cents": amount_cents,
                    "key": key,
                    "req_credits": q.credits,
                    "disp_ccy": q.display_currency,
                    "disp_amt": q.display_currency_amount,
                    "uplift_pct": q.uplift_pct,
                    "breakdown": json.dumps(q.breakdown),
                    "fx_rate": q.usd_to_inr_rate,
                    "fx_source": q.fx_source,
                    "fx_quoted_at": q.fx_quoted_at,
                    "base_inr_cents": q.as_cents(q.base_inr),
                    "gst_inr_cents": q.as_cents(q.gst_inr),
                    "total_inr_cents": amount_cents,
                },
            )
        ).first()

        if inserted is None:
            # Another request won the race. Read its committed row and return
            # it; both callers observe the same purchase id.
            await db.commit()
            row = await _existing_by_key(db, principal.org_id, key)
            if row is None:
                raise HTTPException(status_code=409, detail="idempotent purchase conflict; retry")
            row = await purchase_order_orchestration._try_create_first_order(row)
            await db.commit()
            return _row_to_response(row)

        # Commit the purchase before the outbound call: a gateway timeout must
        # not roll back the only record of this purchase.
        await db.commit()
        row = await purchase_order_orchestration._try_create_first_order(inserted)
        await db.commit()

    return _row_to_response(row)


@router.get("/purchases/{purchase_id}", response_model=PurchaseResponse)
async def get_purchase(purchase_id: str, principal: Principal = OrgAdminDep) -> PurchaseResponse:
    async with session() as db:
        row = await _fetch_purchase_for_org(db, purchase_id, principal.org_id)
    if row is None:
        raise HTTPException(status_code=404, detail="purchase not found")
    return _row_to_response(row)
