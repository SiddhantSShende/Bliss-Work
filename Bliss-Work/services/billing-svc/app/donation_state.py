"""Donation state machine and the pure "what does Razorpay say this donation is?" derivation.

Nothing here touches the database or the network, so every rule is unit-tested without either.

Lifecycle (our word -> the product's word):
    pending               created; no Razorpay order yet
    processing            a Razorpay order exists / a payment attempt is in flight or only authorised
    completed             Successful: Razorpay reports a captured payment of exactly our amount in USD
    failed                every attempt on the order failed (the donor may retry the same order)
    cancelled             the donor dismissed Checkout and Razorpay holds no payment
    partially_refunded / refunded   cumulative PROCESSED refunds (a refund request alone changes nothing)
    disputed              an open dispute; won/closed -> back to the refund-derived state, lost -> refunded

Stale or repeated input can never revert a newer verified state because (1) every state is derived from a
fresh provider read and (2) a transition not listed in ALLOWED is refused, e.g. refunded -> completed.
"""
from __future__ import annotations

from dataclasses import dataclass, field

PENDING, PROCESSING, COMPLETED, FAILED, CANCELLED = "pending", "processing", "completed", "failed", "cancelled"
PARTIALLY_REFUNDED, REFUNDED, DISPUTED = "partially_refunded", "refunded", "disputed"

ALL_STATUSES = frozenset({PENDING, PROCESSING, COMPLETED, FAILED, CANCELLED, PARTIALLY_REFUNDED, REFUNDED, DISPUTED})
SETTLED = frozenset({COMPLETED, PARTIALLY_REFUNDED, REFUNDED, DISPUTED})  # money was kept at some point
UNSETTLED = frozenset({PENDING, PROCESSING, FAILED, CANCELLED})

ALLOWED: dict[str, frozenset[str]] = {
    PENDING: frozenset({PROCESSING, COMPLETED, FAILED, CANCELLED}),
    PROCESSING: frozenset({COMPLETED, FAILED, CANCELLED}),
    # A failed attempt is not final: the donor can pay the same order again, and a late capture still counts.
    FAILED: frozenset({PROCESSING, COMPLETED, CANCELLED}),
    # Real money on a cancelled donation is recorded, never ignored.
    CANCELLED: frozenset({PROCESSING, COMPLETED}),
    COMPLETED: frozenset({PARTIALLY_REFUNDED, REFUNDED, DISPUTED}),
    PARTIALLY_REFUNDED: frozenset({REFUNDED, DISPUTED}),
    DISPUTED: frozenset({COMPLETED, PARTIALLY_REFUNDED, REFUNDED}),
    REFUNDED: frozenset(),
}


def can_transition(frm: str, to: str) -> bool:
    return to in ALLOWED.get(frm, frozenset())


@dataclass(frozen=True)
class PaymentView:
    id: str
    status: str  # Razorpay: created | authorized | captured | refunded | failed
    amount: int
    currency: str
    order_id: str | None
    method: str | None = None
    error_code: str | None = None
    error_description: str | None = None
    amount_refunded: int = 0
    created_at: int = 0


@dataclass(frozen=True)
class RefundView:
    id: str
    payment_id: str
    amount: int
    status: str  # Razorpay: pending | processed | failed
    notes: dict = field(default_factory=dict)


@dataclass(frozen=True)
class DisputeView:
    id: str
    payment_id: str
    status: str  # our summary: open | won | lost | closed
    provider_status: str | None = None
    amount: int | None = None
    reason_code: str | None = None
    phase: str | None = None


@dataclass(frozen=True)
class Target:
    status: str | None  # None: the provider has nothing that decides a state
    payment_id: str | None = None
    refunded_minor: int = 0
    method: str | None = None
    provider_payment_status: str | None = None
    failure_code: str | None = None
    failure_reason: str | None = None
    anomaly: str | None = None
    dispute_status: str | None = None


def summarise_dispute_status(provider_status: str | None) -> str:
    """Razorpay's word -> open | won | lost | closed. An unknown word is treated as `open`: the conservative
    reading is "someone must look", never "resolved in our favour"."""
    s = (provider_status or "").strip().lower()
    if s in ("won",):
        return "won"
    if s in ("lost",):
        return "lost"
    if s in ("closed",):
        return "closed"
    return "open"


def _short(value: str | None, n: int) -> str | None:
    if not value:
        return None
    return str(value).strip()[:n] or None


def derive_target(
    *,
    amount_minor: int,
    currency: str,
    payments: list[PaymentView],
    refunds: list[RefundView],
    disputes: list[DisputeView],
    current_refunded_minor: int = 0,
) -> Target:
    """Everything that decides a donation's state, from what Razorpay reports for ITS order."""
    captured = [p for p in payments if p.status in ("captured", "refunded")]
    if captured:
        valid = [p for p in captured if p.amount == amount_minor and p.currency == currency]
        if not valid:
            # Money moved but not the amount/currency we asked for: never settle on it, never hide it.
            p = captured[0]
            return Target(None, anomaly=f"captured_amount_mismatch:{p.amount}{p.currency}")
        valid.sort(key=lambda p: (p.created_at, p.id))
        pay = valid[0]
        anomaly = f"duplicate_capture:{len(valid)}" if len(valid) > 1 else None
        processed = sum(r.amount for r in refunds if r.status == "processed" and r.payment_id == pay.id)
        if pay.status == "refunded" and processed < pay.amount:
            processed = pay.amount  # Razorpay itself says fully refunded
        total = min(processed, amount_minor)
        if total < current_refunded_minor:
            anomaly = anomaly or "refund_total_decreased"
            total = current_refunded_minor  # a refund never un-happens
        dstat = None
        status = COMPLETED if total == 0 else (REFUNDED if total >= amount_minor else PARTIALLY_REFUNDED)
        mine = [d for d in disputes if d.payment_id == pay.id]
        if mine:
            if any(d.status == "open" for d in mine):
                dstat, status = "open", DISPUTED
            elif any(d.status == "lost" for d in mine):
                dstat, status, total = "lost", REFUNDED, amount_minor  # funds returned to the cardholder
            elif any(d.status == "won" for d in mine):
                dstat = "won"
            else:
                dstat = "closed"
        return Target(status, pay.id, total, pay.method, pay.status, anomaly=anomaly, dispute_status=dstat)

    authorised = [p for p in payments if p.status == "authorized"]
    if authorised:
        p = authorised[0]
        if p.amount != amount_minor or p.currency != currency:
            return Target(None, anomaly=f"authorized_amount_mismatch:{p.amount}{p.currency}")
        return Target(PROCESSING, None, 0, p.method, "authorized")
    if payments:
        inflight = [p for p in payments if p.status == "created"]
        if inflight:
            return Target(PROCESSING, None, 0, inflight[0].method, "created")
        last = sorted(payments, key=lambda p: (p.created_at, p.id))[-1]
        return Target(FAILED, None, 0, last.method, "failed",
                      failure_code=_short(last.error_code, 64), failure_reason=_short(last.error_description, 200))
    return Target(None)
