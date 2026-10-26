"""Reconciliation poller for stale credit_purchases rows.

Not wired to any scheduler by this change — see app/jobs/run_reconciliation.py
for a thin CLI entrypoint and its docstring for the recommended cron
schedule. This module only provides the callable.

Why this exists: a webhook can be lost (network blip, Cashfree retry budget
exhausted, our endpoint briefly down) and leave a purchase `pending` forever
even though Cashfree actually settled it. This asks Cashfree directly ("Get
Order") for any `pending` purchase that's been sitting for longer than a
reasonable window, plus any `failed` purchase (payment-attempt failures used
to be — incorrectly — stored as terminal before this fix, so those rows need
a recovery path). It applies the SAME settlement state machine the webhook
uses (app/purchase_settlement.py) — same row lock, same final-check-before
-transition guard, same validated paid amount, same idempotent credit grant —
so running this concurrently with a webhook (in either order) can never
double-grant or regress a completed purchase.

`completed` and `refunded` rows are NEVER scanned or downgraded.
"""
from __future__ import annotations

import asyncio
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from . import cashfree
from .config import settings
from .logging_setup import log
from .purchase_settlement import (
    FINAL_STATUSES,
    PaidAmountMismatch,
    settle_purchase_order_failure,
    settle_purchase_success,
    validate_paid_amount,
)

_DEFAULT_MAX_AGE_MINUTES = 15
_DEFAULT_LIMIT = 50
_GET_ORDER_RETRIES = 2
_GET_ORDER_RETRY_BACKOFF_SECONDS = 1.0

# Cashfree `order_status` values (Get Order response) — per cashfree.py's
# docs reference: "ACTIVE" | "PAID" | "EXPIRED" | "TERMINATED"/"TERMINATION_REQUESTED".
_PAID_STATUSES = {"PAID"}
_FAILED_STATUSES = {"EXPIRED", "TERMINATED", "TERMINATION_REQUESTED", "CANCELLED"}
# Anything else (e.g. "ACTIVE") is treated as still-pending: leave alone.

# Rows eligible for reconciliation: genuine pending rows, plus legacy
# `failed` rows created by the old handler that marked retryable payment
# attempts terminal (their failed_reason is the attempt event type). Order-
# terminal failures written by this version use "order:" reasons and are not
# re-scanned, so a backlog of genuinely dead orders cannot starve pending
# work. `completed`/`refunded`/`expired` are excluded.


@dataclass
class ReconciliationResult:
    purchase_id: str
    gateway_order_id: str
    # "completed" | "failed" | "expired" | "left_pending" | "api_error" |
    # "amount_mismatch" | "would_complete" | "would_fail" |
    # "would_leave_pending"
    action: str


async def _get_order_with_retries(order_id: str) -> dict | None:
    """Bounded retries + the per-request timeout already enforced inside
    cashfree.get_order. Returns None (treated as "leave alone, log, move on")
    if every attempt fails."""
    last_exc: Exception | None = None
    for attempt in range(_GET_ORDER_RETRIES + 1):
        try:
            return await cashfree.get_order(order_id)
        except cashfree.CashfreeDisabledError:
            raise
        except Exception as exc:  # noqa: BLE001 - network/API errors, deliberately broad: never crash the batch
            last_exc = exc
            if attempt < _GET_ORDER_RETRIES:
                await asyncio.sleep(_GET_ORDER_RETRY_BACKOFF_SECONDS * (attempt + 1))
    log.warning("reconciliation_get_order_failed", order_id=order_id, error=str(last_exc))
    return None


async def _find_stale_pending(db: AsyncSession, max_age_minutes: int, limit: int) -> list:
    cutoff = datetime.now(timezone.utc) - timedelta(minutes=max_age_minutes)
    rows = (
        await db.execute(
            text(
                "SELECT id, gateway_order_id FROM credit_purchases "
                "WHERE gateway_order_id IS NOT NULL "
                "AND created_at < :cutoff "
                "AND (status = 'pending' OR (status = 'failed' AND failed_reason IN "
                "('PAYMENT_FAILED_WEBHOOK', 'PAYMENT_USER_DROPPED_WEBHOOK', "
                "'PAYMENT_EXPIRED_WEBHOOK'))) "
                "ORDER BY created_at ASC LIMIT :limit"
            ),
            {
                "cutoff": cutoff,
                "limit": limit,
            },
        )
    ).all()
    return rows


async def reconcile_stale_purchases(
    db_session_factory,
    dry_run: bool = False,
    max_age_minutes: int = _DEFAULT_MAX_AGE_MINUTES,
    limit: int = _DEFAULT_LIMIT,
) -> list[ReconciliationResult]:
    """Scans stale pending/failed credit_purchases rows and reconciles each
    against Cashfree's own order status.

    `db_session_factory` is an async-context-manager factory, same shape as
    app.db.session (called with no args: `async with db_session_factory() as db`).
    Passed explicitly (rather than importing app.db.session directly) so
    tests can supply a session bound to a test database/transaction.

    No-ops entirely (logs and returns []) if Cashfree is not ready — there is
    nothing to reconcile against a disabled gateway, and calling
    cashfree.get_order() would just raise CashfreeDisabledError for every row.
    """
    if not settings.cashfree_ready:
        log.info("reconciliation_skipped_cashfree_disabled")
        return []

    results: list[ReconciliationResult] = []

    # Discover candidates in their own short read, then settle each one in
    # its own locked transaction — avoids holding one row lock while making
    # a slow outbound HTTP call to Cashfree for a DIFFERENT row.
    async with db_session_factory() as db:
        candidates = await _find_stale_pending(db, max_age_minutes, limit)

    for cand in candidates:
        purchase_id = str(cand.id)
        gateway_order_id = cand.gateway_order_id
        order = await _get_order_with_retries(gateway_order_id)
        if order is None:
            results.append(ReconciliationResult(purchase_id, gateway_order_id, "api_error"))
            continue

        order_status = str(order.get("order_status") or "").upper()
        cf_order_id = order.get("cf_order_id") or order.get("order_id")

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
                # Already settled (e.g. by a webhook that landed between the
                # discovery read and this lock, or an earlier reconciliation
                # pass). Never re-derive a transition or downgrade it.
                log.info(
                    "reconciliation_noop_already_terminal",
                    purchase_id=purchase_id,
                    current_status=row.status,
                )
                await db.commit()
                results.append(ReconciliationResult(purchase_id, gateway_order_id, "left_pending"))
                continue

            if order_status in _PAID_STATUSES:
                # Money was collected: validate the authoritative amount and
                # currency BEFORE any state change (dry-run included).
                try:
                    validate_paid_amount(
                        row, order.get("order_amount"), order.get("order_currency")
                    )
                except PaidAmountMismatch as exc:
                    # Does not match the stored purchase. Grant nothing; leave
                    # the row for manual investigation (it stays pending/failed
                    # and will be re-reported on later runs).
                    log.error(
                        "reconciliation_amount_mismatch",
                        purchase_id=purchase_id,
                        gateway_order_id=gateway_order_id,
                        expected_cents=exc.expected_cents,
                        expected_currency=exc.expected_currency,
                        paid_amount=exc.paid_amount,
                        paid_currency=exc.paid_currency,
                    )
                    await db.rollback()
                    results.append(
                        ReconciliationResult(purchase_id, gateway_order_id, "amount_mismatch")
                    )
                    continue

                if dry_run:
                    log.info(
                        "reconciliation_dry_run_would_complete",
                        purchase_id=purchase_id,
                        gateway_order_id=gateway_order_id,
                        cashfree_order_status=order_status,
                    )
                    await db.rollback()
                    results.append(
                        ReconciliationResult(purchase_id, gateway_order_id, "would_complete")
                    )
                    continue
                await settle_purchase_success(
                    db,
                    row,
                    payment_reference=cf_order_id,
                    paid_amount=order.get("order_amount"),
                    paid_currency=order.get("order_currency"),
                    source="reconciliation",
                )
                await db.commit()
                results.append(ReconciliationResult(purchase_id, gateway_order_id, "completed"))
            elif order_status in _FAILED_STATUSES:
                if dry_run:
                    log.info(
                        "reconciliation_dry_run_would_fail",
                        purchase_id=purchase_id,
                        gateway_order_id=gateway_order_id,
                        cashfree_order_status=order_status,
                    )
                    await db.rollback()
                    results.append(ReconciliationResult(purchase_id, gateway_order_id, "would_fail"))
                    continue
                outcome = await settle_purchase_order_failure(
                    db,
                    row,
                    order_status=order_status,
                    payment_reference=cf_order_id,
                    source="reconciliation",
                )
                await db.commit()
                results.append(ReconciliationResult(purchase_id, gateway_order_id, outcome.status))
            else:
                # Still pending/active at Cashfree (or an unrecognized
                # status) — leave the row alone, try again next run.
                log.info(
                    "reconciliation_still_pending",
                    purchase_id=purchase_id,
                    gateway_order_id=gateway_order_id,
                    cashfree_order_status=order_status,
                )
                await db.rollback()
                results.append(
                    ReconciliationResult(
                        purchase_id,
                        gateway_order_id,
                        "would_leave_pending" if dry_run else "left_pending",
                    )
                )

    log.info(
        "reconciliation_run_complete",
        candidates=len(candidates),
        dry_run=dry_run,
        max_age_minutes=max_age_minutes,
    )
    return results
