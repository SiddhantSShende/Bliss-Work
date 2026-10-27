"""The advisory-lock-guarded, 3-phase Razorpay order-creation state machine
for credit purchases, used by both app/routes/purchases.py's
initiate_purchase (first order only) and retry_purchase (explicit retry).

Durable receipts and ambiguous-timeout recovery (migrations/0009): both
order-creation paths go through _create_or_recover_order, which PERSISTS an
attempt row (with a locally-generated but durably-committed `receipt`, and
`gateway_order_id = NULL`) BEFORE ever calling Razorpay. If the create call's
outcome is ambiguous (a timeout, or Razorpay rejecting the receipt as
already-used), recovery looks the order up by that SAME persisted receipt
rather than minting a new one -- so an order genuinely created remotely can
never be orphaned by losing its receipt, and two different receipts/orders
can never be created for one logical attempt. Both order-creation paths also
acquire this purchase's advisory order-creation lock (_claim_order_lock)
before touching anything, so concurrent requests for the same purchase
serialize instead of racing into duplicate orders.
"""
from __future__ import annotations

import uuid6

import httpx
from sqlalchemy import text

from . import razorpay
from .config import settings
from .db import get_engine, session
from .logging_setup import log
from .purchase_attempts import find_ambiguous_attempt, insert_pending_attempt, resolve_attempt_order_id
from .purchase_queries import _fetch_purchase


async def _claim_order_lock(purchase_id: str):
    """Session-scoped Postgres advisory lock, non-blocking, scoped to this
    purchase — NOT a transaction/row lock. Held on its own dedicated
    connection for the duration of order creation/recovery (including the
    outbound Razorpay HTTP call) purely to stop two concurrent requests for
    the SAME purchase from both creating/recovering an order at once; it
    never blocks unrelated transactions or holds any row locked. Shared by
    first-order creation and the explicit retry endpoint. Returns the
    connection to pass to _release_order_lock, or None if another
    create/retry is already in flight for this purchase."""
    engine = get_engine()
    conn = await engine.connect()
    raw = await conn.get_raw_connection()
    apg = raw.driver_connection
    acquired = await apg.fetchval("SELECT pg_try_advisory_lock(hashtext($1))", f"purchase_order:{purchase_id}")
    if not acquired:
        await conn.close()
        return None
    return conn


async def _release_order_lock(conn, purchase_id: str) -> None:
    """Always closes the dedicated connection. Postgres itself releases any
    session-held advisory lock automatically the moment its backend
    connection terminates, so the lock can never actually leak even if the
    explicit unlock call below fails (e.g. the connection already dropped).
    That means a failure here is purely cosmetic (the lock still gets
    released, just not "early" via the explicit call) and must never be
    allowed to override the caller's real result -- a successfully
    created/recovered order, or a legitimate business error -- so every
    exception here is caught and logged, never re-raised."""
    try:
        raw = await conn.get_raw_connection()
        apg = raw.driver_connection
        await apg.execute("SELECT pg_advisory_unlock(hashtext($1))", f"purchase_order:{purchase_id}")
    except Exception as exc:  # noqa: BLE001 - best-effort unlock only; see docstring
        log.warning("razorpay_order_lock_unlock_failed", purchase_id=purchase_id, error=type(exc).__name__)
    finally:
        try:
            await conn.close()
        except Exception as exc:  # noqa: BLE001 - connection may already be dead; nothing more to do
            log.warning("razorpay_order_lock_close_failed", purchase_id=purchase_id, error=type(exc).__name__)


async def _persist_pending_attempt(purchase_id: str) -> tuple[str, str]:
    """Phase 1 of order creation -- a short, dedicated session that commits
    and closes BEFORE any network call. Finds an existing ambiguous attempt
    (gateway_order_id still unknown) to reuse, or durably persists a new
    one. Returns (attempt_id, receipt); holds no connection once it
    returns."""
    async with session() as db:
        ambiguous = await find_ambiguous_attempt(db, purchase_id)
        if ambiguous is not None:
            attempt_id, receipt = str(ambiguous.id), ambiguous.pending_receipt
        else:
            attempt_id = str(uuid6.uuid7())
            receipt = str(uuid6.uuid7())
            await insert_pending_attempt(db, attempt_id=attempt_id, purchase_id=purchase_id, receipt=receipt)
        # Durable BEFORE the network call -- a crash or lost response after
        # this commits can never lose the receipt-to-purchase mapping.
        await db.commit()
    return attempt_id, receipt


async def _call_razorpay_for_order(purchase_id: str, amount_paise: int, receipt: str) -> dict | None:
    """Phase 2 -- the actual Razorpay HTTP call(s) and any recovery lookup.
    Deliberately takes NO database session and opens none: nothing in this
    function holds a pooled connection, so an ordinary SQLAlchemy session
    is never held across these (up to 10s each, possibly two in sequence)
    network calls. Returns the resolved order dict, or None if the outcome
    is still unresolved."""
    try:
        order = await razorpay.create_order(
            amount_paise=amount_paise, receipt=receipt, notes={"purchase_id": purchase_id}
        )
    except razorpay.RazorpayApiError as exc:
        if razorpay.is_duplicate_receipt_error(exc):
            # Razorpay itself confirms an order for this receipt already
            # exists -- a prior ambiguous attempt really did succeed
            # remotely. Recover it; never treat this as a fresh failure.
            log.info("razorpay_receipt_already_used_recovering", purchase_id=purchase_id, receipt=receipt)
            try:
                order = await razorpay.find_order_by_receipt(receipt)
            except Exception:  # noqa: BLE001 - recovery attempt only, never raise past it
                order = None
            if order is None:
                return None
        else:
            log.warning(
                "razorpay_create_order_failed",
                purchase_id=purchase_id,
                receipt=receipt,
                status_code=exc.status_code,
            )
            return None
    except httpx.ConnectError as exc:
        # Definite pre-request failure: the request never reached Razorpay
        # (no TCP connection), so there is nothing to recover -- the SAME
        # persisted receipt is safe to retry later and will create the
        # order for real, since it genuinely never happened.
        log.warning("razorpay_create_order_connect_error", purchase_id=purchase_id, receipt=receipt, error=type(exc).__name__)
        return None
    except httpx.HTTPError as exc:
        # Ambiguous (e.g. a read timeout): Razorpay may have processed the
        # request even though we never saw the response. Try to recover it
        # by receipt before giving up -- never silently lose the mapping to
        # an order that was in fact created remotely. (The `receipt` filter
        # on Fetch All Orders has not been independently re-verified
        # against a live Razorpay account in this change.)
        log.warning("razorpay_create_order_network_error", purchase_id=purchase_id, receipt=receipt, error=type(exc).__name__)
        try:
            order = await razorpay.find_order_by_receipt(receipt)
        except Exception:  # noqa: BLE001
            order = None
        if order is None:
            return None
    return order


async def _persist_order_result(purchase_id: str, attempt_id: str, gateway_order_id: str) -> None:
    """Phase 3 -- a fresh, short session opened only after the network
    call(s) complete. Rechecks the purchase's CURRENT state: a webhook or
    reconciliation may have settled it (via a different, e.g. superseded,
    attempt) while this HTTP call was in flight, in which case
    credit_purchases.gateway_order_id must NOT be overwritten -- the new
    order's mapping is still safely recorded in credit_purchase_attempts
    either way, so a late/duplicate capture on it remains discoverable and
    subject to the existing double-capture detection."""
    async with session() as db:
        await resolve_attempt_order_id(db, attempt_id=attempt_id, gateway_order_id=gateway_order_id)
        row = await _fetch_purchase(db, purchase_id)
        if row is not None and row.status == "pending":
            await db.execute(
                text("UPDATE credit_purchases SET gateway_order_id = :oid WHERE id = :id"),
                {"oid": gateway_order_id, "id": purchase_id},
            )
        await db.commit()


async def _create_or_recover_order(purchase_id: str, amount_paise: int) -> str | None:
    """Must be called while holding this purchase's order-creation advisory
    lock (_claim_order_lock) -- and deliberately NOT while holding an
    ordinary database session: callers must have already closed theirs
    before calling this, and must open a fresh one only after it returns.
    Orchestrates the three phases above and returns the resolved Razorpay
    order id, or None if the outcome is still unresolved (an ambiguous
    timeout, or a rejected-as-duplicate receipt whose recovery lookup also
    came up empty). On None, the caller must leave state exactly as it is:
    the durably-persisted attempt row (with its receipt) remains for a
    LATER call -- another request, or reconciliation's
    resolve_ambiguous_order_creations -- to resolve, reusing the SAME
    receipt rather than minting a new one.
    """
    attempt_id, receipt = await _persist_pending_attempt(purchase_id)
    order = await _call_razorpay_for_order(purchase_id, amount_paise, receipt)
    if order is None:
        return None
    gateway_order_id = order["id"]
    await _persist_order_result(purchase_id, attempt_id, gateway_order_id)
    return gateway_order_id


async def _try_create_first_order(row):
    """Creates the FIRST (and only automatically-created) Razorpay order for
    a persisted pending purchase, if one hasn't been created/recovered yet.

    Safe to call repeatedly: once `row.gateway_order_id` is set, this is a
    no-op — a retry with the same Idempotency-Key must never create a
    second order. Creating a genuine SECOND attempt after a confirmed
    failure is `retry_purchase`'s job, not this function's.

    Session lifecycle: every ordinary database session this function opens
    is short-lived and closed BEFORE _create_or_recover_order's network
    call(s) run, and a fresh one is opened only after they return -- only
    the dedicated advisory-lock connection (_claim_order_lock) spans the
    HTTP call, and that one holds no transaction and touches no table row.
    """
    if not settings.razorpay_ready or row.status != "pending" or row.gateway_order_id:
        return row

    claim = await _claim_order_lock(str(row.id))
    if claim is None:
        # Another request is already creating/recovering this purchase's
        # order -- never race it; the caller gets the row as-is and can
        # poll/replay later.
        return row
    try:
        async with session() as db2:
            fresh = await _fetch_purchase(db2, row.id)
        if fresh is None or fresh.status != "pending" or fresh.gateway_order_id:
            return fresh if fresh is not None else row

        gateway_order_id = await _create_or_recover_order(
            str(row.id), int(fresh.total_payable_inr_cents or fresh.amount_cents)
        )

        async with session() as db3:
            refreshed = await _fetch_purchase(db3, row.id)
        return refreshed if refreshed is not None else row
    finally:
        await _release_order_lock(claim, str(row.id))
