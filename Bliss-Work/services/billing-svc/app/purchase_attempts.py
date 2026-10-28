"""credit_purchase_attempts helpers -- the durable Razorpay order_id ->
purchase_id mapping (migrations/0008_razorpay_purchase_attempts.sql).

Every webhook, checkout-confirmation, and reconciliation lookup resolves a
Razorpay order id through this table FIRST, then locks credit_purchases by
id exactly as before. This is what lets a late/delayed result for a
SUPERSEDED order (one overwritten by a retry) still find its purchase --
Razorpay requires a new order per retry, so credit_purchases.gateway_order_id
alone can only ever point at the current attempt.

This module does not itself transition a purchase or grant credits --
app/purchase_settlement.py remains the sole authority for that. It only
answers "which purchase does this order id belong to" and records each
attempt's own outcome.
"""
from __future__ import annotations

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from .logging_setup import log


async def insert_pending_attempt(db: AsyncSession, *, attempt_id: str, purchase_id: str, receipt: str) -> None:
    """Persists an attempt BEFORE its Razorpay order id is known -- i.e.
    before the create_order HTTP call is even made. This is what makes an
    ambiguous timeout recoverable: the receipt sent to Razorpay is durable
    (migrations/0009_razorpay_ambiguous_order_recovery.sql) from the moment
    this commits, not generated-and-discarded in memory. Caller must commit
    this in its own right BEFORE calling razorpay.create_order."""
    await db.execute(
        text(
            "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, pending_receipt, status) "
            "VALUES (:id, :pid, NULL, :receipt, 'pending')"
        ),
        {"id": attempt_id, "pid": purchase_id, "receipt": receipt},
    )


async def find_ambiguous_attempt(db: AsyncSession, purchase_id: str):
    """The most recent attempt for this purchase whose Razorpay order id is
    still unknown (gateway_order_id IS NULL) -- i.e. a create_order call
    that hasn't yet been confirmed to have succeeded OR failed. Callers
    (purchases.py, reconciliation.py) must resolve/reuse this instead of
    minting a brand-new receipt, or a second real order could be created
    for the one logical attempt."""
    return (
        await db.execute(
            text(
                "SELECT * FROM credit_purchase_attempts WHERE purchase_id = :pid "
                "AND gateway_order_id IS NULL AND status = 'pending' "
                "ORDER BY created_at DESC LIMIT 1"
            ),
            {"pid": purchase_id},
        )
    ).first()


async def resolve_attempt_order_id(db: AsyncSession, *, attempt_id: str, gateway_order_id: str) -> None:
    """Backfills a previously-ambiguous attempt's order id once recovery
    (find_order_by_receipt) or a successful create_order call confirms it."""
    await db.execute(
        text("UPDATE credit_purchase_attempts SET gateway_order_id = :oid WHERE id = :id"),
        {"oid": gateway_order_id, "id": attempt_id},
    )


def attempt_cannot_succeed(payments: list[dict]) -> bool:
    """Authoritative "this specific order can never capture, a NEW order is
    required and safe" check -- used to gate retry authorization and to
    decide whether a non-captured attempt should be marked terminal during
    reconciliation.

    `failed` (never captured) and `refunded` (captured once, then given
    back) are BOTH terminal for this purpose: Razorpay's own order lifecycle
    forbids any further payment attempt on an order once it has reached
    `paid` -- refunded or not -- so a refunded order needs a brand-new order
    just as much as a failed one does. But a `refunded` entry only proves
    THIS attempt is done; it must never be confused with "no captured
    payment ever happened" at the purchase level, so this function is used
    purely for RETRY AUTHORIZATION, never to change a purchase's own status
    (settlement/refund-of-a-completed-purchase remains out of scope here).

    `created`/`authorized`/`captured` all mean the attempt might still
    succeed, or already has -- never terminal, regardless of what other
    entries say (a payment list should practically never mix a captured/
    authorized entry with others once one exists, since Razorpay disallows
    further attempts at that point, but this checks defensively anyway)."""
    if not payments:
        return False
    if any(p.get("status") in ("created", "authorized", "captured") for p in payments):
        return False
    return all(p.get("status") in ("failed", "refunded") for p in payments)


async def resolve_purchase_id(db: AsyncSession, gateway_order_id: str) -> str | None:
    """Looks up which purchase a Razorpay order id belongs to, regardless of
    whether that order is the purchase's current attempt or a superseded
    one. Returns None for a genuinely unknown order id."""
    row = (
        await db.execute(
            text("SELECT purchase_id FROM credit_purchase_attempts WHERE gateway_order_id = :oid"),
            {"oid": gateway_order_id},
        )
    ).first()
    return str(row.purchase_id) if row else None


async def mark_attempt_captured(db: AsyncSession, gateway_order_id: str) -> None:
    await db.execute(
        text(
            "UPDATE credit_purchase_attempts SET status = 'captured' "
            "WHERE gateway_order_id = :oid AND status != 'captured'"
        ),
        {"oid": gateway_order_id},
    )


async def mark_attempt_failed(db: AsyncSession, gateway_order_id: str) -> None:
    await db.execute(
        text(
            "UPDATE credit_purchase_attempts SET status = 'failed' "
            "WHERE gateway_order_id = :oid AND status = 'pending'"
        ),
        {"oid": gateway_order_id},
    )


async def captured_attempt_order_id(db: AsyncSession, purchase_id: str) -> str | None:
    """Which order id actually settled this purchase, if any -- NOT the
    same as credit_purchases.gateway_order_id, which only tracks the most
    recent attempt and may not be the one that captured."""
    row = (
        await db.execute(
            text(
                "SELECT gateway_order_id FROM credit_purchase_attempts "
                "WHERE purchase_id = :pid AND status = 'captured' LIMIT 1"
            ),
            {"pid": purchase_id},
        )
    ).first()
    return row.gateway_order_id if row else None


async def latest_attempt(db: AsyncSession, purchase_id: str):
    return (
        await db.execute(
            text(
                "SELECT * FROM credit_purchase_attempts WHERE purchase_id = :pid "
                "ORDER BY created_at DESC LIMIT 1"
            ),
            {"pid": purchase_id},
        )
    ).first()


async def all_non_final_attempts(db: AsyncSession, purchase_id: str) -> list:
    """Every attempt that hasn't been confirmed captured/failed yet
    (reconciliation also re-checks older, non-current attempts -- a
    superseded attempt might still resolve to captured if its webhook was
    simply delayed)."""
    rows = (
        await db.execute(
            text(
                "SELECT * FROM credit_purchase_attempts WHERE purchase_id = :pid "
                "AND status = 'pending' ORDER BY created_at ASC"
            ),
            {"pid": purchase_id},
        )
    ).all()
    return list(rows)


def log_double_capture(*, purchase_id: str, settled_order_id: str, duplicate_order_id: str) -> None:
    """A SECOND Razorpay order for the same purchase reported captured after
    the purchase was already settled from a different order -- i.e. the
    customer was genuinely charged twice, not just a duplicate webhook for
    the same capture. This must never grant a second round of credits (the
    existing FINAL_STATUSES guard in purchase_settlement.py already
    prevents that), but it must be surfaced distinctly from an ordinary
    duplicate-webhook no-op so a human can issue a manual refund -- this
    service has no refund-initiation code and no metrics/alerting pipeline
    to hook into (checked: no prometheus_client or equivalent is wired into
    billing-svc), so a structured ERROR log is the full extent of the
    "alert" available here. Wiring this into real paging is a deployment-
    infra follow-up, not something this change can satisfy."""
    log.error(
        "purchase_double_capture_detected",
        purchase_id=purchase_id,
        settled_order_id=settled_order_id,
        duplicate_order_id=duplicate_order_id,
    )
