"""Shared purchase-settlement state machine: applies a payment-gateway
outcome (success / payment-attempt failure / terminal order failure) to a
single `credit_purchases` row. Gateway-independent by design — it takes
plain `payment_reference`/`paid_amount`/`paid_currency`/`source` values, not
any gateway-specific type, which is what let the Cashfree-to-Razorpay
migration leave this file's logic untouched.

This is the ONE place that transitions a purchase and grants credits — both
the webhook route (app/routes/razorpay_webhook.py) and the reconciliation
poller (app/reconciliation.py) call it, so the two paths can never diverge or
double-grant.

Gateway semantics this encodes (Razorpay payments/orders docs; see
app/razorpay.py for citations):
  - A given order id maps to a single payment attempt (Razorpay requires a
    NEW order per retry, unlike the former Cashfree integration's one-order-
    many-attempts model) — resolving an order id to its purchase, including
    a superseded one, is credit_purchase_attempts' job (app/purchase_attempts.py),
    not this module's.
  - Only a CAPTURED payment is final for the purchase.
  - FAILED is an *attempt* outcome: it must not mark the purchase failed,
    because the customer can retry (with a new order).
  - `settle_purchase_order_failure` below remains available for a genuinely
    terminal, order-level failure if a future gateway surfaces one; Razorpay
    orders don't expose an equivalent of Cashfree's EXPIRED/TERMINATED order
    states, so this path is currently unused by the Razorpay integration.

Contract for callers:
  - Caller must have already `SELECT ... FOR UPDATE`'d the credit_purchases
    row in an open transaction before calling, and must commit after it
    returns. These functions do not themselves lock or commit.
  - The credited amount and credits always come from the ALREADY STORED
    purchase row (row.requested_credits / row.credits) — never from
    caller-supplied fields, so a compromised or buggy caller can't
    over/under-credit.
  - Success requires the authoritative paid amount + currency from the
    gateway; they are compared against the stored purchase before any state
    change.
  - Idempotency: the credit grant uses a stable key derived only from the
    purchase id (`purchase:{row.id}`), so settling twice for the same row
    (webhook then poller, duplicate webhook) is a no-op after the first and
    can never grant twice.
"""
from __future__ import annotations

from decimal import Decimal, InvalidOperation

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from . import ledger
from .logging_setup import log

# Genuinely final for credit-granting purposes. A completed purchase is never
# regressed by a late failure event; a refunded purchase is never re-credited
# by a duplicate success event.
FINAL_STATUSES = {"completed", "refunded"}
# Legacy alias — kept so any existing import keeps the strict meaning (never
# re-settle these), now narrowed to the two truly final states.
TERMINAL_STATUSES = FINAL_STATUSES

# Get Order statuses that mean the order itself can no longer be paid.
_ORDER_EXPIRED_STATUSES = {"EXPIRED"}
_ORDER_TERMINATED_STATUSES = {"TERMINATED", "TERMINATION_REQUESTED", "CANCELLED"}


class PaidAmountMismatch(ValueError):
    """Raised when the amount/currency the gateway says was paid does not
    match the stored purchase. Callers must not grant credits; the row is
    left untouched for manual investigation."""

    def __init__(self, expected_cents: int, expected_currency: str, paid_amount, paid_currency) -> None:
        self.expected_cents = expected_cents
        self.expected_currency = expected_currency
        self.paid_amount = paid_amount
        self.paid_currency = paid_currency
        super().__init__(
            f"paid amount/currency mismatch: expected {expected_cents} "
            f"{expected_currency} cents, got {paid_amount!r} {paid_currency!r}"
        )


class SettlementOutcome:
    __slots__ = ("purchase_id", "status", "action")

    def __init__(self, purchase_id: str, status: str, action: str) -> None:
        self.purchase_id = purchase_id
        self.status = status
        self.action = action
        # actions: "noop_already_terminal" | "completed" | "attempt_failed" |
        #          "failed" | "expired" | "noop_unrecognized"


def _expected_amount(row) -> tuple[int, str]:
    cents = row.total_payable_inr_cents
    if cents is None:
        cents = row.amount_cents
    return int(cents), str(row.currency or "inr").lower()


def validate_paid_amount(row, paid_amount, paid_currency) -> None:
    """Compare the gateway's authoritative paid amount/currency with the
    stored purchase. Raises PaidAmountMismatch rather than returning a bool
    so a caller can never accidentally fall through to a credit grant."""
    expected_cents, expected_currency = _expected_amount(row)

    if paid_currency is None or str(paid_currency).strip().lower() != expected_currency:
        raise PaidAmountMismatch(expected_cents, expected_currency, paid_amount, paid_currency)
    if paid_amount is None:
        raise PaidAmountMismatch(expected_cents, expected_currency, paid_amount, paid_currency)

    try:
        amount = Decimal(str(paid_amount))
    except (InvalidOperation, ValueError):
        raise PaidAmountMismatch(
            expected_cents, expected_currency, paid_amount, paid_currency
        ) from None
    if not amount.is_finite() or amount < 0:
        raise PaidAmountMismatch(expected_cents, expected_currency, paid_amount, paid_currency)

    paid_cents = amount * 100
    if paid_cents != paid_cents.to_integral_value() or int(paid_cents) != expected_cents:
        raise PaidAmountMismatch(expected_cents, expected_currency, paid_amount, paid_currency)


async def settle_purchase_success(
    db: AsyncSession,
    row,
    *,
    payment_reference: str | None,
    paid_amount,
    paid_currency,
    source: str,
) -> SettlementOutcome:
    """row must already be FOR UPDATE locked within db's current transaction.

    Validates the authoritative paid amount/currency, then marks the purchase
    completed and grants credits exactly once. A later success for an
    already-completed/refunded purchase is a no-op. A `failed`/`expired` row
    CAN still complete on a verified success (the money was actually paid;
    reconciliation recovery), which is safe because the ledger key is stable.
    """
    if row.status in FINAL_STATUSES:
        log.info(
            "purchase_settlement_noop_terminal",
            purchase_id=str(row.id),
            current_status=row.status,
            attempted="completed",
            source=source,
        )
        return SettlementOutcome(str(row.id), row.status, "noop_already_terminal")

    # Validate BEFORE any UPDATE so a mismatch leaves the row exactly as it
    # was and can never fall through to a credit grant.
    validate_paid_amount(row, paid_amount, paid_currency)

    await db.execute(
        text(
            "UPDATE credit_purchases SET status = 'completed', completed_at = now(), "
            "payment_reference = :ref, failed_reason = NULL WHERE id = :id"
        ),
        {"ref": payment_reference, "id": row.id},
    )
    await ledger.grant_credits(
        db,
        str(row.org_id),
        int(row.requested_credits or row.credits),
        reason="credit_purchase",
        reference_type="credit_purchase",
        reference_id=str(row.id),
        idempotency_key=f"purchase:{row.id}",
    )
    log.info(
        "purchase_settlement_completed",
        purchase_id=str(row.id),
        org_id=str(row.org_id),
        credits=int(row.requested_credits or row.credits),
        source=source,
    )
    return SettlementOutcome(str(row.id), "completed", "completed")


async def record_payment_attempt_failure(
    db: AsyncSession,
    row,
    *,
    event_type: str,
    payment_reference: str | None,
    source: str,
) -> SettlementOutcome:
    """Record a failed/dropped PAYMENT ATTEMPT without changing order status.

    An attempt-level failure must not make the whole purchase unrecoverable
    while a retry is still possible, so the purchase stays `pending` and a
    later success (on this attempt or a retry's new one) can still settle it.
    """
    if row.status in FINAL_STATUSES or row.status == "expired":
        log.info(
            "purchase_settlement_noop_terminal",
            purchase_id=str(row.id),
            current_status=row.status,
            attempted="attempt_failed",
            source=source,
        )
        return SettlementOutcome(str(row.id), row.status, "noop_already_terminal")

    await db.execute(
        text("UPDATE credit_purchases SET failed_reason = :reason WHERE id = :id"),
        {"reason": event_type, "id": row.id},
    )
    log.info(
        "purchase_attempt_failed",
        purchase_id=str(row.id),
        event_type=event_type,
        payment_reference=payment_reference,
        source=source,
    )
    return SettlementOutcome(str(row.id), row.status, "attempt_failed")


async def settle_purchase_order_failure(
    db: AsyncSession,
    row,
    *,
    order_status: str,
    payment_reference: str | None,
    source: str,
) -> SettlementOutcome:
    """Apply a genuinely terminal ORDER failure (EXPIRED/TERMINATED).

    Never touches completed/refunded rows, and grants nothing.
    """
    if row.status in FINAL_STATUSES:
        log.info(
            "purchase_settlement_noop_terminal",
            purchase_id=str(row.id),
            current_status=row.status,
            attempted="order_failed",
            source=source,
        )
        return SettlementOutcome(str(row.id), row.status, "noop_already_terminal")

    status = "expired" if order_status.upper() in _ORDER_EXPIRED_STATUSES else "failed"
    reason = (
        f"order:{order_status.upper()}"
        if order_status.upper() in _ORDER_EXPIRED_STATUSES | _ORDER_TERMINATED_STATUSES
        else f"order:{order_status}"
    )
    await db.execute(
        text(
            "UPDATE credit_purchases SET status = :status, failed_reason = :reason, "
            "payment_reference = COALESCE(payment_reference, :ref) WHERE id = :id"
        ),
        {"status": status, "reason": reason, "ref": payment_reference, "id": row.id},
    )
    log.info(
        "purchase_settlement_failed",
        purchase_id=str(row.id),
        status=status,
        reason=reason,
        source=source,
    )
    return SettlementOutcome(str(row.id), status, status)
