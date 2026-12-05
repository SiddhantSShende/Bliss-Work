"""Lifecycle tick: apply every time-driven transition that has come due.

Idempotent by construction — it only calls `lifecycle.recompute`, which derives
status from stored facts + the clock, so running twice (or two replicas at once,
the row lock serialises them) changes nothing the second time. Every actual
change is audited in `subscription_transitions` by recompute.

Safety rule (spec Phase 4/8): before moving an organization INTO `SUSPENDED` we
ask AEIV for its current snapshot, because a `renewed` event may simply not have
reached us. If AEIV cannot be asked, we do NOT suspend this tick — wrongly
locking out a paying customer is worse than a delay of one tick.
"""
from __future__ import annotations

import asyncio
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.exc import InterfaceError, OperationalError

from .. import service
from ..db import engine
from ..logging_config import log
from . import aeiv_client, entitlement, lifecycle, notify, reconcile
from .policy import current_policy
from .state_machine import BLOCKED_STATES, Status


@dataclass
class TickResult:
    checked: int = 0
    transitions: list[lifecycle.Transition] = field(default_factory=list)
    held_back: list[str] = field(default_factory=list)  # suspension postponed (AEIV unreachable)
    trial_notices: int = 0
    complimentary_protected: int = 0  # live grants this tick confirmed stay ACTIVE
    errors: int = 0

    def counts(self) -> dict[str, int]:
        """What the tick did, for the run ledger / logs. Derived from the transitions
        themselves, so it cannot drift from what was actually written."""
        n = {"inspected": self.checked, "updated": len(self.transitions), "expirations": 0, "suspensions": 0,
             "deletions_scheduled": 0, "reactivations": 0, "held_back": len(self.held_back),
             "trial_notices": self.trial_notices, "complimentary_protected": self.complimentary_protected,
             "errors": self.errors}
        for t in self.transitions:
            new, old = Status(t.new), Status(t.old)
            if new in _EXPIRED:
                n["expirations"] += 1
            elif new == Status.SUSPENDED:
                n["suspensions"] += 1
            elif new == Status.DELETION_PENDING:
                n["deletions_scheduled"] += 1  # only SCHEDULES (organization_deletion_jobs); never deletes
            elif old in _LAPSED and new in (Status.ACTIVE, Status.TRIAL_ACTIVE, Status.RENEWAL_DUE):
                n["reactivations"] += 1
        return n


_EXPIRED = frozenset({Status.TRIAL_EXPIRED, Status.CANCELLED, Status.PAYMENT_PENDING, Status.PAST_DUE})
_LAPSED = _EXPIRED | BLOCKED_STATES


_CANDIDATES = """
SELECT s.org_id FROM organization_subscriptions s
JOIN orgs o ON o.id = s.org_id AND o.deleted_at IS NULL
WHERE s.subscription_status <> 'DELETED'
  AND (s.complimentary_grant_id IS NOT NULL  -- always re-confirmed: a grant must never drift
       OR COALESCE(CASE WHEN s.aeiv_subscription_id IS NOT NULL THEN s.current_period_end END,
                   s.trial_ends_at) <= :horizon)
ORDER BY s.org_id LIMIT :lim"""


async def tick(now: datetime | None = None, *, limit: int = 1000) -> TickResult:
    n = now or datetime.now(timezone.utc)
    p = current_policy()
    horizon = n + timedelta(days=p.renewal_reminder_days, hours=1)
    result = TickResult()
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        org_ids = [str(r[0]) for r in (await conn.execute(text(_CANDIDATES), {"horizon": horizon, "lim": limit})).all()]
    for org_id in org_ids:
        result.checked += 1
        try:
            await _with_retry(lambda: _one(org_id, n, result))
            await _with_retry(lambda: expiry_notice(org_id, n))
        except Exception as exc:  # noqa: BLE001 — one bad org must not stop the rest
            result.errors += 1  # its own transaction rolled back; the next run picks it up again
            log.error("billing_tick_org_failed", org_id=org_id, error=type(exc).__name__)
    result.trial_notices = await trial_notices(n)
    return result


async def expiry_notice(org_id: str, n: datetime) -> bool:
    """The administrator's three-days-before-expiry notice (BILLING_RENEWAL_REMINDER_DAYS).

    Sent from the STORED, current period end, whatever status the organisation is in (an organisation set to stop at
    period end, or one AEIV has deleted, is also ending). Never after expiry (late is obsolete), never for a renewed
    organisation (its period end moved out of the window), and never twice: the ledger key is the expiry timestamp, so a
    changed expiry re-arms the notice for the new date while a repeated tick sends nothing."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await service.set_org_guc(conn, org_id)
        row = await entitlement.lock_row(conn, org_id, n)
        end = row["current_period_end"]
        paid = bool(row["aeiv_subscription_id"]) and row["payment_verified_subscription_id"] == row["aeiv_subscription_id"] \
            and row["complimentary_grant_id"] is None
        if not (paid and end is not None and end - timedelta(days=current_policy().renewal_reminder_days) <= n < end):
            return False
        return await notify.notify(conn, org_id, notify.RENEWAL_REMINDER, end.isoformat(), periodEnd=end,
                                   memberLimit=row["member_limit"], planType=row["plan_type"])


async def _with_retry(fn, attempts: int = 3):
    """Bounded retry for TRANSIENT database trouble (a dropped connection, a failover).
    Each attempt is a whole transaction, so a failed one has left nothing behind."""
    for i in range(attempts):
        try:
            return await fn()
        except (OperationalError, InterfaceError):
            if i == attempts - 1:
                raise
            await asyncio.sleep(0.5 * 2 ** i)


async def trial_notices(n: datetime) -> int:
    """"Your trial has started (ends in 7 days)" once per org, and a final-day
    reminder in the last 24 h. Ledger-keyed, so each is sent once however often
    this runs. Covers organizations that predate billing too (their trial starts
    at deployment)."""
    sent = 0
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rows = (await conn.execute(text(
            "SELECT s.org_id, s.trial_ends_at, s.member_limit FROM organization_subscriptions s "
            "JOIN orgs o ON o.id = s.org_id AND o.deleted_at IS NULL "
            "WHERE s.subscription_status = 'TRIAL_ACTIVE' AND s.aeiv_subscription_id IS NULL "
            "ORDER BY s.org_id LIMIT 2000"))).mappings().all()
    for r in rows:
        org_id, ends = str(r["org_id"]), r["trial_ends_at"]
        try:
            async with engine.begin() as conn:
                await service.set_bypass_rls(conn)
                if await notify.notify(conn, org_id, notify.TRIAL_STARTED, "trial", trialEndsAt=ends,
                                       memberLimit=r["member_limit"]):
                    sent += 1
                if ends - timedelta(hours=24) <= n < ends:
                    if await notify.notify(conn, org_id, notify.TRIAL_FINAL_DAY, ends.isoformat(), trialEndsAt=ends,
                                           memberLimit=r["member_limit"]):
                        sent += 1
        except Exception as exc:  # noqa: BLE001
            log.error("billing_trial_notice_failed", org_id=org_id, error=type(exc).__name__)
    return sent


async def _one(org_id: str, n: datetime, result: TickResult) -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        row = (await conn.execute(text(
            "SELECT * FROM organization_subscriptions WHERE org_id=:o"), {"o": org_id})).mappings().first()
        if row is None:
            return
        predicted = entitlement._resolution(row, n).status
        old = row["subscription_status"]
    if row["complimentary_grant_id"] is not None and predicted == Status.ACTIVE:
        result.complimentary_protected += 1  # the grant, not the lapsed trial, decides — see state_machine
    if predicted.value == old:
        await _recompute(org_id, n, result)  # dates may still need refreshing; no status change expected
        return
    # A complimentary grant was never billed by AEIV, so there is no renewal that
    # "may have slipped past us" to ask about; the grant's own end date is final. Nor
    # is there one to ask about while BlissWork holds no AEIV credentials: no hand-over
    # can have been minted, so AEIV cannot know the organization. (Once credentials
    # are configured, an unreachable AEIV holds suspension back again, as before.)
    ask_aeiv = row["complimentary_grant_id"] is None and aeiv_client.is_configured()
    if predicted == Status.SUSPENDED and Status(old) not in BLOCKED_STATES and ask_aeiv:
        try:
            await reconcile.pull_snapshot(org_id, n)  # did a renewal slip past us?
        except aeiv_client.AeivError as exc:
            log.error("billing_suspend_held_back", org_id=org_id, status=exc.status)
            result.held_back.append(org_id)
            # Hold back the SUSPENSION, not the truth: an ended trial/period must not stay stored as
            # ACTIVE meanwhile. Record the state as of the last instant before suspension (the
            # recovery state, access intact); the next tick that can ask AEIV does the rest.
            before = entitlement._resolution(row, n).suspend_at
            if before is not None:
                await _recompute(org_id, min(n, before - timedelta(seconds=1)), result)
            return
    await _recompute(org_id, n, result)


async def _recompute(org_id: str, n: datetime, result: TickResult) -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        tr = await lifecycle.recompute(conn, org_id, n, trigger="schedule")
    if tr.changed:
        result.transitions.append(tr)
