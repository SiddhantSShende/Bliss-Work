"""Applying AEIV's donation state to `support_donations` ("Design 1").

AEIV hosts the checkout and is the payment authority. Everything it says about a donation -- each
signed `donation.*` event and the pull API -- is the WHOLE current state plus a `version` that only
goes up (1, 2, 3 ... per donation; 0 while pending, pull API only). auth-svc verifies the signature,
stores the event and forwards it here (routes/internal.py); billing-svc's reconciliation asks AEIV
through auth-svc and forwards the answer the same way. This module is the one place that state is
applied, so the rules cannot drift between the two paths:

  * a donation becomes `completed` only from an AEIV status of `paid`. A browser redirect, a missing
    answer or an unavailable API never does: nothing here is reachable from the browser;
  * an older or repeated version is ignored (`stale`), so a delayed event cannot undo a newer one and a
    duplicate delivery has no effect;
  * the refund total only grows. A snapshot that would lower it is refused as `mismatch`, never applied;
  * a snapshot whose amount, currency, organisation, user or AEIV order disagrees with what we stored
    is refused (`mismatch`) and logged: money or a state nobody can explain needs a person;
  * donations from the earlier direct-Razorpay flow (payment_provider = 'razorpay') are never touched
    by AEIV, whatever it sends;
  * every change writes an audit row (support_donation_transitions).

The row lock (`FOR UPDATE`) serialises concurrent appliers -- an event, a pull, a retry -- so the
highest version wins however they interleave.
"""
from __future__ import annotations

import uuid
from dataclasses import dataclass
from datetime import datetime

from sqlalchemy import text

from .donation_metrics import SNAPSHOT_MISMATCH, SNAPSHOTS
from .logging_setup import log

# AEIV's status vocabulary -> ours. `paid` is the only one that means money was kept. AEIV announces
# no `failed` (a failed attempt is not final: the donor can pay the same order again), so there is
# none here; `pending` exists only in the pull API.
EVENT_STATUS = {
    "paid": "completed",
    "partially_refunded": "partially_refunded",
    "refunded": "refunded",
    "disputed": "disputed",
}
PULL_STATUS = {**EVENT_STATUS, "pending": "pending"}
EVENT_TYPES = frozenset({"donation.paid", "donation.partially_refunded", "donation.refunded", "donation.disputed"})
CURRENCY = "USD"


class InvalidSnapshot(ValueError):
    """AEIV sent something that is not a valid donation snapshot. Retrying cannot fix it."""


@dataclass(frozen=True)
class Snapshot:
    donation_id: str
    aeiv_order_id: str | None
    status: str  # already mapped to OUR vocabulary
    amount_minor: int
    amount_refunded_minor: int
    payment_reference: str | None
    paid_at: datetime | None
    organization_ref: str
    user_ref: str
    version: int


def _int(value: object, field: str, minimum: int = 0) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < minimum:
        raise InvalidSnapshot(f"{field} must be an integer >= {minimum}")
    return value


def _str(value: object, field: str, *, required: bool, max_len: int = 128) -> str | None:
    if value is None and not required:
        return None
    if not isinstance(value, str) or not value or len(value) > max_len:
        raise InvalidSnapshot(f"{field} must be a short non-empty string")
    return value


def parse_snapshot(data: object, *, allow_pending: bool) -> Snapshot:
    """Validate the whole shape before anything is compared or written. `allow_pending` is true only for
    the pull API; an event can never describe a pending donation."""
    if not isinstance(data, dict):
        raise InvalidSnapshot("snapshot is not an object")
    try:
        donation_id = str(uuid.UUID(str(data.get("donation_id"))))
    except ValueError as exc:
        raise InvalidSnapshot("donation_id is not a UUID") from exc
    raw_status = data.get("status")
    status = (PULL_STATUS if allow_pending else EVENT_STATUS).get(raw_status) if isinstance(raw_status, str) else None
    if status is None:
        raise InvalidSnapshot("unknown or unsupported status")
    if data.get("currency") != CURRENCY:
        raise InvalidSnapshot("currency must be USD")
    amount = _int(data.get("amount_minor"), "amount_minor", 1)
    refunded = _int(data.get("amount_refunded_minor", 0), "amount_refunded_minor")
    version = _int(data.get("version"), "version", 0 if status == "pending" else 1)
    if refunded > amount:
        raise InvalidSnapshot("amount_refunded_minor exceeds amount_minor")
    # The contract's own invariants, so a contradictory snapshot is refused rather than half-believed.
    if (status in ("completed", "pending") and refunded != 0) or (status == "refunded" and refunded != amount) \
            or (status == "partially_refunded" and not 0 < refunded < amount):
        raise InvalidSnapshot("status disagrees with amount_refunded_minor")
    if status == "pending" and version != 0:
        raise InvalidSnapshot("a pending donation has version 0")
    paid_at = None
    if data.get("paid_at") is not None:
        try:
            paid_at = datetime.fromisoformat(str(data["paid_at"]).replace("Z", "+00:00"))
        except ValueError as exc:
            raise InvalidSnapshot("paid_at is not a timestamp") from exc
    return Snapshot(
        donation_id=donation_id,
        aeiv_order_id=_str(data.get("aeiv_order_id"), "aeiv_order_id", required=status != "pending"),
        status=status,
        amount_minor=amount,
        amount_refunded_minor=refunded,
        payment_reference=_str(data.get("payment_reference"), "payment_reference", required=False),
        paid_at=paid_at,
        organization_ref=_str(data.get("organization_ref"), "organization_ref", required=True),
        user_ref=_str(data.get("user_ref"), "user_ref", required=True),
        version=version,
    )


def _refuse(snap: Snapshot, trigger: str, event_id: str | None, reason: str) -> str:
    SNAPSHOT_MISMATCH.inc()
    log.error("aeiv_donation_snapshot_mismatch", donation_id=snap.donation_id, aeiv_status=snap.status,
              version=snap.version, trigger=trigger, event_id=event_id, reason=reason)
    return "mismatch"


async def apply_snapshot(db, snap: Snapshot, *, trigger: str, event_id: str | None = None) -> str:
    """Apply `snap` inside the caller's transaction (the caller commits). Returns one of
    applied | unchanged | stale | mismatch | orphaned. Never raises for a state it cannot apply."""
    outcome = await _apply(db, snap, trigger, event_id)
    SNAPSHOTS.labels(outcome=outcome, trigger=trigger).inc()
    return outcome


async def _apply(db, snap: Snapshot, trigger: str, event_id: str | None) -> str:
    row = (
        await db.execute(text("SELECT * FROM support_donations WHERE id = :id FOR UPDATE"), {"id": snap.donation_id})
    ).first()
    if row is None:
        log.error("aeiv_donation_snapshot_orphaned", donation_id=snap.donation_id, version=snap.version)
        return "orphaned"
    if row.payment_provider != "aeiv":
        return _refuse(snap, trigger, event_id, "not an AEIV-owned donation")
    if (snap.amount_minor != int(row.amount_minor) or snap.organization_ref != str(row.org_id)
            or snap.user_ref != str(row.user_id)):
        return _refuse(snap, trigger, event_id, "amount, organisation or user differs from the stored donation")
    if snap.aeiv_order_id is not None and row.aeiv_order_id not in (None, snap.aeiv_order_id):
        return _refuse(snap, trigger, event_id, "AEIV order differs from the stored one")
    if snap.status == "pending":
        # "AEIV has an order and no money yet" decides nothing: remember the order, never move the status
        # (a pending answer arriving after a settled one must not undo it).
        await db.execute(
            text("UPDATE support_donations SET aeiv_order_id = COALESCE(aeiv_order_id, :order), "
                 "last_synced_at = now() WHERE id = :id"),
            {"id": snap.donation_id, "order": snap.aeiv_order_id})
        return "unchanged"
    if snap.version <= int(row.aeiv_version):
        return "stale"  # a duplicate or a delayed older event: harmless, no side effects
    if snap.amount_refunded_minor < int(row.amount_refunded_minor):
        return _refuse(snap, trigger, event_id, "refund total would decrease")

    await db.execute(
        text(
            """
            UPDATE support_donations SET
                status = :status, aeiv_version = :version, aeiv_order_id = :order,
                payment_reference = COALESCE(:ref, payment_reference),
                amount_refunded_minor = :refunded,
                completed_at = COALESCE(completed_at, :paid_at, now()),
                updated_at = now(), last_synced_at = now()
            WHERE id = :id
            """
        ),
        {"id": snap.donation_id, "status": snap.status, "version": snap.version, "order": snap.aeiv_order_id,
         "ref": snap.payment_reference, "refunded": snap.amount_refunded_minor, "paid_at": snap.paid_at},
    )
    await db.execute(
        text(
            "INSERT INTO support_donation_transitions "
            "(donation_id, from_status, to_status, amount_refunded_minor, trigger, event_id, aeiv_version) "
            "VALUES (:id, :from_status, :to_status, :refunded, :trigger, :event_id, :version)"
        ),
        {"id": snap.donation_id, "from_status": row.status, "to_status": snap.status,
         "refunded": snap.amount_refunded_minor, "trigger": trigger, "event_id": event_id, "version": snap.version},
    )
    return "applied"
