"""Reconciliation poller for stale credit_purchases rows.

Not wired to any scheduler by this change — see app/jobs/run_reconciliation.py
for a thin CLI entrypoint and its docstring for the recommended cron
schedule. This module only provides the callable.

Why this exists: a webhook can be lost (network blip, Razorpay retry budget
exhausted, our endpoint briefly down) and leave a purchase `pending` forever
even though Razorpay actually captured the payment. This asks Razorpay
directly (list payments for an order) for any `pending` purchase that's been
sitting for longer than a reasonable window.

Resolution goes through `credit_purchase_attempts`, not just the purchase's
CURRENT `gateway_order_id` — Razorpay requires a new order per retry, so an
older, superseded attempt can still resolve to `captured` after the fact
(a delayed webhook for it, or simply never checked before). Every non-final
attempt for a purchase is rechecked, oldest first, bounded and backed off,
rather than only the latest one.

Ambiguous states (an `authorized`-but-not-yet-captured payment, or an order
with zero payment attempts at all) are left alone — elapsed time alone is
never treated as proof of failure. A `_GRACE_PERIOD_MINUTES` window (default
5) exists only to decide when it is worth rechecking an ambiguous attempt
again, never to flip it to failed by itself.

Applies the SAME settlement state machine the webhook uses
(app/purchase_settlement.py) — same row lock, same final-check-before
-transition guard, same validated paid amount, same idempotent credit grant
— so running this concurrently with a webhook (in either order) can never
double-grant or regress a completed purchase.

`completed` and `refunded` rows are NEVER scanned or downgraded.
"""
from __future__ import annotations

import asyncio
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from . import razorpay
from .config import settings
from .logging_setup import log
from .purchase_attempts import (
    attempt_cannot_succeed,
    captured_attempt_order_id,
    log_double_capture,
    mark_attempt_captured,
    mark_attempt_failed,
    resolve_attempt_order_id,
)
from .purchase_settlement import FINAL_STATUSES, PaidAmountMismatch, settle_purchase_success

_DEFAULT_MAX_AGE_MINUTES = 15
_DEFAULT_LIMIT = 50
_LIST_PAYMENTS_RETRIES = 2
_LIST_PAYMENTS_RETRY_BACKOFF_SECONDS = 1.0
# How soon an ambiguous (authorized/no-attempt-yet) order is eligible to be
# rechecked again -- NOT a failure timeout. An ambiguous attempt that hasn't
# reached this age yet is simply skipped this pass.
_GRACE_PERIOD_MINUTES = 5


@dataclass
class ReconciliationResult:
    purchase_id: str
    gateway_order_id: str
    # "completed" | "attempt_failed" | "left_pending" | "api_error" |
    # "amount_mismatch" | "would_complete" | "would_leave_pending" |
    # "double_capture" | "order_recovered" (resolve_ambiguous_order_creations
    # only -- an ambiguous order-creation's mapping was recovered; does NOT
    # mean credits were granted) | "would_recover_order" (dry-run of same)
    action: str


async def _list_payments_with_retries(order_id: str) -> list[dict] | None:
    """Bounded retries + the per-request timeout already enforced inside
    razorpay.list_order_payments. Returns None (treated as "leave alone,
    log, move on" -- never corrupts local state on an API outage/rate
    limit) if every attempt fails."""
    last_exc: Exception | None = None
    for attempt in range(_LIST_PAYMENTS_RETRIES + 1):
        try:
            return await razorpay.list_order_payments(order_id)
        except razorpay.RazorpayDisabledError:
            raise
        except Exception as exc:  # noqa: BLE001 - network/API errors, deliberately broad: never crash the batch
            last_exc = exc
            if attempt < _LIST_PAYMENTS_RETRIES:
                await asyncio.sleep(_LIST_PAYMENTS_RETRY_BACKOFF_SECONDS * (attempt + 1))
    log.warning("reconciliation_list_payments_failed", order_id=order_id, error=str(last_exc))
    return None


async def _find_stale_pending_purchase_ids(db: AsyncSession, max_age_minutes: int, limit: int) -> list[str]:
    cutoff = datetime.now(timezone.utc) - timedelta(minutes=max_age_minutes)
    rows = (
        await db.execute(
            text(
                "SELECT id FROM credit_purchases WHERE status = 'pending' "
                "AND gateway_order_id IS NOT NULL AND created_at < :cutoff "
                "ORDER BY created_at ASC LIMIT :limit"
            ),
            {"cutoff": cutoff, "limit": limit},
        )
    ).all()
    return [str(r.id) for r in rows]


async def _non_final_attempts(db: AsyncSession, purchase_id: str, grace_cutoff: datetime) -> list:
    """Every attempt not yet confirmed captured/failed, oldest first,
    excluding ones created too recently to be worth rechecking yet (the
    grace period -- not a failure timeout). Includes `superseded` attempts
    deliberately: a retry overwrote the purchase's current order id, but a
    superseded attempt can still turn out to have captured late -- only
    `captured` (already resolved) and `failed` (already authoritatively
    confirmed) are excluded."""
    rows = (
        await db.execute(
            text(
                "SELECT * FROM credit_purchase_attempts WHERE purchase_id = :pid "
                "AND status IN ('pending', 'superseded') AND created_at < :grace_cutoff "
                "ORDER BY created_at ASC"
            ),
            {"pid": purchase_id, "grace_cutoff": grace_cutoff},
        )
    ).all()
    return list(rows)


async def _find_ambiguous_attempts(db: AsyncSession, grace_cutoff: datetime, limit: int) -> list:
    """Attempts whose create_order call never resolved (gateway_order_id
    still NULL) -- the durable-receipt side of the P0 remediation. These
    cannot be looked up via list_order_payments (there's no order id yet);
    only find_order_by_receipt, keyed on the receipt persisted BEFORE the
    original create_order call, can recover them."""
    rows = (
        await db.execute(
            text(
                "SELECT * FROM credit_purchase_attempts WHERE gateway_order_id IS NULL "
                "AND status = 'pending' AND created_at < :grace_cutoff "
                "ORDER BY created_at ASC LIMIT :limit"
            ),
            {"grace_cutoff": grace_cutoff, "limit": limit},
        )
    ).all()
    return list(rows)


async def resolve_ambiguous_order_creations(
    db_session_factory, dry_run: bool = False, limit: int = _DEFAULT_LIMIT
) -> list[ReconciliationResult]:
    """Recovers attempts left ambiguous by a create_order call whose
    outcome was never confirmed (a timeout with no successful recovery at
    the time, or a crash between the remote call and local persistence).
    Reuses the SAME persisted `pending_receipt` on every attempt -- never
    generates a new one -- so this can run arbitrarily many times without
    ever risking a second order for one logical attempt.

    This is the durable, retryable half of the P0 remediation: even if an
    inline recovery attempt (inside the request that hit the ambiguous
    timeout) also fails, this function -- run on the normal reconciliation
    cadence -- keeps trying until Razorpay's eventual consistency catches
    up or the order is confirmed to have never been created.
    """
    if not settings.razorpay_ready:
        return []

    results: list[ReconciliationResult] = []
    grace_cutoff = datetime.now(timezone.utc) - timedelta(minutes=_GRACE_PERIOD_MINUTES)

    async with db_session_factory() as db:
        ambiguous = await _find_ambiguous_attempts(db, grace_cutoff, limit)

    for attempt in ambiguous:
        purchase_id = str(attempt.purchase_id)
        receipt = attempt.pending_receipt
        try:
            order = await razorpay.find_order_by_receipt(receipt)
        except razorpay.RazorpayDisabledError:
            raise
        except Exception as exc:  # noqa: BLE001 - never corrupt local state on an API error
            log.warning("reconciliation_ambiguous_order_lookup_failed", purchase_id=purchase_id, error=str(exc))
            results.append(ReconciliationResult(purchase_id, "", "api_error"))
            continue

        if order is None:
            # Still unresolved -- NOT proof the order doesn't exist (could
            # still be eventual consistency, or it may really never have
            # been created). Leave it; eligible to be rechecked next pass.
            results.append(ReconciliationResult(purchase_id, "", "would_leave_pending" if dry_run else "left_pending"))
            continue

        if dry_run:
            results.append(ReconciliationResult(purchase_id, order["id"], "would_recover_order"))
            continue

        async with db_session_factory() as db:
            await resolve_attempt_order_id(db, attempt_id=str(attempt.id), gateway_order_id=order["id"])
            # credit_purchases.gateway_order_id only needs backfilling if
            # this attempt is still the purchase's CURRENT one (it may have
            # since been superseded by a retry, in which case its own
            # gateway_order_id column must not be touched here).
            await db.execute(
                text(
                    "UPDATE credit_purchases SET gateway_order_id = :oid "
                    "WHERE id = :pid AND gateway_order_id IS NULL"
                ),
                {"oid": order["id"], "pid": purchase_id},
            )
            await db.commit()
        results.append(ReconciliationResult(purchase_id, order["id"], "order_recovered"))

    return results


async def reconcile_stale_purchases(
    db_session_factory,
    dry_run: bool = False,
    max_age_minutes: int = _DEFAULT_MAX_AGE_MINUTES,
    limit: int = _DEFAULT_LIMIT,
) -> list[ReconciliationResult]:
    """Scans stale `pending` credit_purchases rows and reconciles every
    non-final attempt against Razorpay's own payment records.

    `db_session_factory` is an async-context-manager factory, same shape as
    app.db.session (called with no args: `async with db_session_factory() as db`).
    Passed explicitly (rather than importing app.db.session directly) so
    tests can supply a session bound to a test database/transaction.

    No-ops entirely (logs and returns []) if Razorpay is not ready — there
    is nothing to reconcile against a disabled gateway.
    """
    if not settings.razorpay_ready:
        log.info("reconciliation_skipped_razorpay_disabled")
        return []

    results: list[ReconciliationResult] = []
    grace_cutoff = datetime.now(timezone.utc) - timedelta(minutes=_GRACE_PERIOD_MINUTES)

    async with db_session_factory() as db:
        purchase_ids = await _find_stale_pending_purchase_ids(db, max_age_minutes, limit)

    for purchase_id in purchase_ids:
        async with db_session_factory() as db:
            attempts = await _non_final_attempts(db, purchase_id, grace_cutoff)

        if not attempts:
            results.append(ReconciliationResult(purchase_id, "", "left_pending"))
            continue

        # Oldest first: a late capture on an older, superseded attempt is
        # just as real as one on the current attempt -- check every one
        # that's old enough to be worth a look, not just the latest.
        for attempt in attempts:
            order_id = attempt.gateway_order_id
            payments = await _list_payments_with_retries(order_id)
            if payments is None:
                results.append(ReconciliationResult(purchase_id, order_id, "api_error"))
                continue

            captured = next((p for p in payments if p.get("status") == "captured"), None)
            if captured is None:
                if attempt_cannot_succeed(payments):
                    if not dry_run:
                        async with db_session_factory() as db:
                            row = (
                                await db.execute(
                                    text("SELECT * FROM credit_purchases WHERE id = :id FOR UPDATE"),
                                    {"id": purchase_id},
                                )
                            ).first()
                            if row is not None and row.status not in FINAL_STATUSES:
                                await mark_attempt_failed(db, order_id)
                            await db.commit()
                    results.append(ReconciliationResult(purchase_id, order_id, "attempt_failed"))
                else:
                    # Authorized-but-not-captured, or zero attempts yet --
                    # genuinely ambiguous, never treated as failure. Leave
                    # it; it's eligible to be rechecked again next pass.
                    results.append(
                        ReconciliationResult(
                            purchase_id, order_id, "would_leave_pending" if dry_run else "left_pending"
                        )
                    )
                continue

            # Found authoritative captured-payment evidence.
            async with db_session_factory() as db:
                row = (
                    await db.execute(
                        text("SELECT * FROM credit_purchases WHERE id = :id FOR UPDATE"),
                        {"id": purchase_id},
                    )
                ).first()
                if row is None:
                    await db.commit()
                    continue

                if row.status in FINAL_STATUSES:
                    settled_order_id = await captured_attempt_order_id(db, purchase_id)
                    if settled_order_id is not None and settled_order_id != order_id:
                        log_double_capture(
                            purchase_id=purchase_id,
                            settled_order_id=settled_order_id,
                            duplicate_order_id=order_id,
                        )
                        if not dry_run:
                            await mark_attempt_captured(db, order_id)
                        await db.commit()
                        results.append(ReconciliationResult(purchase_id, order_id, "double_capture"))
                        continue
                    await db.commit()
                    results.append(ReconciliationResult(purchase_id, order_id, "left_pending"))
                    continue

                paid_amount = str(int(captured["amount"]) / 100)
                paid_currency = captured.get("currency")

                if dry_run:
                    log.info(
                        "reconciliation_dry_run_would_complete",
                        purchase_id=purchase_id,
                        gateway_order_id=order_id,
                    )
                    await db.rollback()
                    results.append(ReconciliationResult(purchase_id, order_id, "would_complete"))
                    continue

                try:
                    await settle_purchase_success(
                        db,
                        row,
                        payment_reference=captured.get("id"),
                        paid_amount=paid_amount,
                        paid_currency=paid_currency,
                        source="reconciliation",
                    )
                except PaidAmountMismatch as exc:
                    log.error(
                        "reconciliation_amount_mismatch",
                        purchase_id=purchase_id,
                        gateway_order_id=order_id,
                        expected_cents=exc.expected_cents,
                        expected_currency=exc.expected_currency,
                        paid_amount=exc.paid_amount,
                        paid_currency=exc.paid_currency,
                    )
                    await db.rollback()
                    results.append(ReconciliationResult(purchase_id, order_id, "amount_mismatch"))
                    continue

                await mark_attempt_captured(db, order_id)
                await db.commit()
                results.append(ReconciliationResult(purchase_id, order_id, "completed"))

    log.info(
        "reconciliation_run_complete",
        candidates=len(purchase_ids),
        dry_run=dry_run,
        max_age_minutes=max_age_minutes,
    )
    return results
