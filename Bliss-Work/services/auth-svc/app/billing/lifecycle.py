"""Recompute an organization's stored status from its stored facts + the clock.

The ONE place `subscription_status`, `suspend_at`, `delete_at` are written after
creation. Called by (a) the event applier, (b) the scheduled lifecycle job,
(c) reconciliation. Idempotent: running it twice changes nothing the second
time. Callers must hold an org-scoped (or bypass) transaction.
"""
from __future__ import annotations

import uuid
from dataclasses import dataclass
from datetime import datetime

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from ..logging_config import log
from . import entitlement, notify
from .state_machine import ACCESS_STATES, Status


@dataclass(frozen=True)
class Transition:
    org_id: str
    old: str
    new: str

    @property
    def changed(self) -> bool:
        return self.old != self.new


async def recompute(conn: AsyncConnection, org_id: str, now: datetime | None = None, *,
                    trigger: str, event_id: str | None = None) -> Transition:
    n = now or datetime.now(tz=__import__("datetime").timezone.utc)
    row = await entitlement.lock_row(conn, org_id, n)
    res = entitlement._resolution(row, n)
    old, new = row["subscription_status"], res.status.value
    await conn.execute(
        text("UPDATE organization_subscriptions SET subscription_status=:s, suspend_at=:sa, "
             "grace_ends_at=:sa, delete_at=:da, updated_at=now() WHERE org_id=:o"),
        {"s": new, "sa": res.suspend_at, "da": res.delete_at, "o": str(org_id)})
    if old != new:
        await conn.execute(
            text("INSERT INTO subscription_transitions (org_id, from_status, to_status, trigger, event_id) "
                 "VALUES (:o, :f, :t, :g, :e)"),
            {"o": str(org_id), "f": old, "t": new, "g": trigger, "e": event_id})
        log.info("subscription_transition", org_id=str(org_id), old=old, new=new, trigger=trigger)
        await _notify_transition(conn, str(org_id), Status(new), row, res)
    await _sync_deletion_job(conn, org_id, res.status, res.delete_at)
    await entitlement.refresh_over_limit(conn, org_id, n)
    return Transition(str(org_id), old, new)


async def _sync_deletion_job(conn: AsyncConnection, org_id: str, status: Status,
                             delete_at: datetime | None) -> None:
    if status in ACCESS_STATES:
        # Access restored (renewal/activation) or never lost: cancel pending deletion.
        await conn.execute(
            text("UPDATE organization_deletion_jobs SET status='cancelled', cancelled_at=now() "
                 "WHERE org_id=:o AND status IN ('scheduled','failed')"), {"o": str(org_id)})
        return
    if status in (Status.SUSPENDED, Status.DELETION_PENDING) and delete_at is not None:
        await conn.execute(
            text("INSERT INTO organization_deletion_jobs (id, org_id, scheduled_at, reason) "
                 "VALUES (:i, :o, :d, 'subscription_unpaid') "
                 "ON CONFLICT (org_id) WHERE status IN ('scheduled','running','failed') DO UPDATE "
                 "SET scheduled_at = EXCLUDED.scheduled_at WHERE organization_deletion_jobs.status = 'scheduled'"),
            {"i": str(uuid.uuid4()), "o": str(org_id), "d": delete_at})


async def _notify_transition(conn: AsyncConnection, org_id: str, new: Status, row, res) -> None:
    """Notices tied to a status change. Exactly-once is the ledger's job (keyed on
    the anchor date, so a re-entered state for the SAME period never re-sends,
    while the next period's reminder does)."""
    end = res.ends_at
    key = end.isoformat() if end else "none"
    facts = dict(periodEnd=row["current_period_end"], trialEndsAt=row["trial_ends_at"],
                 suspendAt=res.suspend_at, deleteAt=res.delete_at, memberLimit=row["member_limit"])
    if new == Status.TRIAL_EXPIRED:
        await notify.notify(conn, org_id, notify.TRIAL_EXPIRED, key, **facts)
    elif new == Status.RENEWAL_DUE:
        await notify.notify(conn, org_id, notify.RENEWAL_REMINDER, key, **facts)
    elif new == Status.PAYMENT_PENDING:
        await notify.notify(conn, org_id, notify.RENEWAL_DUE, key, **facts)
    elif new == Status.SUSPENDED:
        await notify.notify(conn, org_id, notify.SUSPENDED, key, **facts)
    elif new == Status.DELETION_PENDING:
        await notify.notify(conn, org_id, notify.DELETION_WARNING, key, **facts)
