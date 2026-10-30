"""Support-donation initiation. Donations share billing-svc's Razorpay
gateway (migrations/0010) without creating credit_purchases rows or
granting credits -- see app/donation_queries.py's docstring for the other
half (lookup/confirmation lives in app/routes/donation_confirmation.py).

Idempotency: `Idempotency-Key` is unique per (org_id, user_id) via
support_donations_user_idempotency. The insert is `ON CONFLICT DO NOTHING`
+ re-read, same pattern as app/routes/purchases.py's initiate_purchase, so
two concurrent requests with the same key both resolve to the SAME
donation row. The row (and its FX-derived INR amount) is committed before
the Razorpay call: a gateway timeout/error leaves a recoverable `pending`
row with no gateway_order_id, and replaying the same Idempotency-Key
retries only the order-creation step, never re-prices or re-inserts.

Order creation: guarded by a session-scoped Postgres advisory lock
namespaced "donation_order:{id}" (see _claim_order_lock), distinct from
purchases' "purchase_order:{id}" namespace used in
app/purchase_order_orchestration.py -- the two lock key spaces never
collide (hashtext of different strings), so this can never deadlock
against the purchase flow. Ambiguous outcomes (a network timeout, or
Razorpay rejecting our receipt as already-used) are recovered by looking
the order up via the SAME persisted `receipt` rather than minting a new
one, the same pattern app/purchase_order_orchestration.py uses -- see its
module docstring and app/razorpay.py's find_order_by_receipt /
is_duplicate_receipt_error for the (NOT independently re-verified against
a live Razorpay account) provider-contract caveat this relies on. A
definite, non-ambiguous gateway error (e.g. a 502) is still reported to
the caller immediately and is safe to retry with the same Idempotency-Key,
since nothing was persisted remotely for that attempt.
"""
from __future__ import annotations

from decimal import Decimal

import httpx
import uuid6

from fastapi import APIRouter, Header, HTTPException
from sqlalchemy import text

from .. import pricing_quote, razorpay
from ..auth import Principal, PrincipalDep
from ..db import get_engine, session
from ..donation_queries import _donation_to_response, _fetch_donation
from ..logging_setup import log
from ..pricing_quote import _round_paise
from ..schemas import DonationRequest, DonationResponse

router = APIRouter()


async def _claim_order_lock(donation_id: str):
    """Session-scoped Postgres advisory lock, non-blocking, scoped to this
    donation -- mirrors purchase_order_orchestration._claim_order_lock but
    in its own "donation_order:" namespace so the two never collide or
    deadlock against each other. Held on its own dedicated connection for
    the duration of order creation/recovery (including the outbound
    Razorpay HTTP call). Returns the connection to pass to
    _release_order_lock, or None if another create/recover is already in
    flight for this donation."""
    engine = get_engine()
    conn = await engine.connect()
    raw = await conn.get_raw_connection()
    apg = raw.driver_connection
    acquired = await apg.fetchval("SELECT pg_try_advisory_lock(hashtext($1))", f"donation_order:{donation_id}")
    if not acquired:
        await conn.close()
        return None
    return conn


async def _release_order_lock(conn, donation_id: str) -> None:
    """Always closes the dedicated connection; Postgres releases any
    session-held advisory lock automatically when its backend connection
    terminates, so the lock can never leak even if the explicit unlock
    call fails. Mirrors purchase_order_orchestration._release_order_lock."""
    try:
        raw = await conn.get_raw_connection()
        apg = raw.driver_connection
        await apg.execute("SELECT pg_advisory_unlock(hashtext($1))", f"donation_order:{donation_id}")
    except Exception as exc:  # noqa: BLE001 - best-effort unlock only
        log.warning("razorpay_donation_order_lock_unlock_failed", donation_id=donation_id, error=type(exc).__name__)
    finally:
        try:
            await conn.close()
        except Exception as exc:  # noqa: BLE001 - connection may already be dead
            log.warning("razorpay_donation_order_lock_close_failed", donation_id=donation_id, error=type(exc).__name__)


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


@router.post("/donations", response_model=DonationResponse, status_code=201)
async def initiate_donation(
    body: DonationRequest,
    principal: Principal = PrincipalDep,
    idempotency_key: str | None = Header(default=None, alias="Idempotency-Key"),
) -> DonationResponse:
    key = idempotency_key or str(uuid6.uuid7())

    async with session() as db:
        donation = await _existing_donation_by_key(db, principal.org_id, principal.user_id, key)
        if donation is None:
            rate, fx_source, _quoted_at = await pricing_quote.fx.get_usd_rate(db, "INR")
            usd_to_inr_rate = Decimal(str(rate))
            amount_inr_rupees = _round_paise(body.amountUsd * usd_to_inr_rate)
            amount_inr_paise = int((amount_inr_rupees * 100).to_integral_value())
            donation_id = str(uuid6.uuid7())
            receipt = f"donation_{donation_id}"
            inserted = (
                await db.execute(
                    text(
                        """
                        INSERT INTO support_donations (
                            id, user_id, org_id, amount_usd, amount_inr_paise, fx_rate,
                            status, idempotency_key, receipt
                        ) VALUES (
                            :id, :user_id, :org_id, :amount_usd, :amount_inr_paise, :fx_rate,
                            'pending', :key, :receipt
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
                        "amount_inr_paise": amount_inr_paise,
                        "fx_rate": rate,
                        "key": key,
                        "receipt": receipt,
                    },
                )
            ).first()
            await db.commit()
            if inserted is None:
                # Another request won the race on the same idempotency key.
                donation = await _existing_donation_by_key(db, principal.org_id, principal.user_id, key)
                if donation is None:
                    raise HTTPException(status_code=409, detail="idempotent donation conflict; retry")
            else:
                donation = inserted
        else:
            await db.commit()

    if donation.status == "pending" and donation.gateway_order_id is None:
        claim = await _claim_order_lock(str(donation.id))
        if claim is None:
            # Another request is already creating/recovering this
            # donation's order -- never race it; return the row as-is.
            return _donation_to_response(donation)
        try:
            # Re-check under the lock: another request may have already
            # resolved the order while we were waiting to acquire it.
            async with session() as db:
                fresh = await _fetch_donation(db, str(donation.id), principal)
            if fresh is not None:
                donation = fresh
            if donation.status == "pending" and donation.gateway_order_id is None:
                order = await _create_or_recover_order(donation)
                if order is not None:
                    async with session() as db:
                        await db.execute(
                            text(
                                "UPDATE support_donations SET gateway_order_id = :order_id "
                                "WHERE id = :id AND gateway_order_id IS NULL"
                            ),
                            {"order_id": order["id"], "id": donation.id},
                        )
                        await db.commit()
                        donation = await _fetch_donation(db, str(donation.id), principal)
        finally:
            await _release_order_lock(claim, str(donation.id))

    return _donation_to_response(donation)


async def _create_or_recover_order(donation) -> dict | None:
    """Deliberately takes no database session -- nothing here holds a
    pooled connection across the outbound Razorpay HTTP call(s). Must be
    called while holding this donation's order-creation advisory lock.
    Returns the resolved order dict, or None if the outcome is still
    unresolved (donation stays `pending` with no gateway_order_id for a
    later request/reconciliation to retry -- the same persisted `receipt`
    is reused, never a fresh one)."""
    try:
        return await razorpay.create_order(
            amount_paise=int(donation.amount_inr_paise),
            receipt=donation.receipt,
            notes={"donation_id": str(donation.id)},
        )
    except razorpay.RazorpayApiError as exc:
        if razorpay.is_duplicate_receipt_error(exc):
            # Razorpay confirms an order for this receipt already exists --
            # a prior ambiguous attempt really did succeed remotely.
            log.info("razorpay_donation_receipt_already_used_recovering", donation_id=str(donation.id))
            try:
                return await razorpay.find_order_by_receipt(donation.receipt)
            except Exception:  # noqa: BLE001 - recovery attempt only
                return None
        # A definite, non-ambiguous gateway error: nothing was created
        # remotely for this receipt, so it's safe to retry later, but the
        # caller must see this failure now rather than silently pending.
        raise HTTPException(status_code=exc.status_code, detail="donation gateway error") from exc
    except httpx.ConnectError as exc:
        # Definite pre-request failure -- the request never reached
        # Razorpay, so there is nothing to recover; the same receipt is
        # safe to retry later.
        log.warning("razorpay_donation_create_order_connect_error", donation_id=str(donation.id), error=type(exc).__name__)
        return None
    except httpx.HTTPError as exc:
        # Ambiguous (e.g. a read timeout): Razorpay may have processed the
        # request even though we never saw the response. Try to recover by
        # receipt before giving up. (The `receipt` filter on Fetch All
        # Orders has not been independently re-verified against a live
        # Razorpay account -- see app/razorpay.py.)
        log.warning("razorpay_donation_create_order_network_error", donation_id=str(donation.id), error=type(exc).__name__)
        try:
            return await razorpay.find_order_by_receipt(donation.receipt)
        except Exception:  # noqa: BLE001
            return None
