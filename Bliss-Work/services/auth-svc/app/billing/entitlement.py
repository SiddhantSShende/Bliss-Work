"""THE entitlement service. Nothing else in the codebase may compute member
limits or access.

Seat rule (one transaction, under a row lock on the org's subscription row):

    active_members + reserved_pending_invitations <= member_limit

A pending, unexpired invitation IS the reservation, so releasing a seat
(revoke / expire / remove / deactivate) needs no counter to decrement: the next
count simply no longer includes it. `release_seat` therefore only refreshes the
over-limit flag. Callers MUST hold an org-scoped transaction (set_org_guc).
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

from fastapi import HTTPException, status
from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .policy import current_policy
from .state_machine import Facts, Resolution, Status, resolve

_SELECT = """
SELECT org_id, aeiv_subscription_id, aeiv_status, grants_access, member_limit, plan_type,
       trial_started_at, trial_ends_at, current_period_start, current_period_end,
       next_billing_date, cancel_at_period_end, suspend_at, delete_at, over_limit,
       subscription_status, last_event_version, last_event_id, last_payment_reference,
       complimentary_grant_id, payment_verified_subscription_id
FROM organization_subscriptions WHERE org_id = :o"""


@dataclass(frozen=True)
class Entitlement:
    org_id: str
    status: Status
    access: bool
    member_limit: int
    active_members: int
    reserved_invitations: int
    over_limit: bool
    plan_type: str | None
    trial_ends_at: datetime | None
    current_period_start: datetime | None
    current_period_end: datetime | None
    next_billing_date: datetime | None
    cancel_at_period_end: bool
    suspend_at: datetime | None
    delete_at: datetime | None
    resolution: Resolution
    complimentary: bool = False
    paid: bool = False  # an AEIV subscription is on record (as opposed to trial / complimentary)

    @property
    def subscription_type(self) -> str:
        """TRIAL | PAID | COMPLIMENTARY. Derived from the stored facts, never stored
        separately, so it cannot disagree with what the resolver enforces."""
        return "COMPLIMENTARY" if self.complimentary else "PAID" if self.paid else "TRIAL"

    @property
    def available_seats(self) -> int:
        return max(0, self.member_limit - self.active_members - self.reserved_invitations)


def _now(now: datetime | None) -> datetime:
    return now or datetime.now(timezone.utc)


async def create_trial(conn: AsyncConnection, org_id: str, now: datetime | None = None) -> None:
    """Idempotent. Called from the org-creation transaction and as self-healing."""
    p = current_policy()
    started = _now(now)
    await conn.execute(
        text(
            "INSERT INTO organization_subscriptions"
            " (org_id, plan_type, subscription_status, member_limit, trial_started_at, trial_ends_at)"
            " VALUES (:o, 'trial', 'TRIAL_ACTIVE', :lim, :t, :e)"
            " ON CONFLICT (org_id) DO NOTHING"
        ),
        {"o": str(org_id), "lim": p.trial_member_limit, "t": started, "e": started + timedelta(days=p.trial_days)},
    )


async def lock_row(conn: AsyncConnection, org_id: str, now: datetime | None = None):
    """SELECT ... FOR UPDATE the subscription row (creating the trial if the org
    predates billing). Serialises every seat-affecting operation per org."""
    q = text(_SELECT + " FOR UPDATE")
    row = (await conn.execute(q, {"o": str(org_id)})).mappings().first()
    if row is None:
        await create_trial(conn, org_id, now)
        row = (await conn.execute(q, {"o": str(org_id)})).mappings().first()
    return row


async def count_seats(conn: AsyncConnection, org_id: str, now: datetime | None = None,
                      exclude_invite_id: str | None = None) -> tuple[int, int]:
    active = (await conn.execute(
        text("SELECT count(*) FROM users WHERE org_id = :o AND status = 'active'"), {"o": str(org_id)}
    )).scalar_one()
    reserved = (await conn.execute(
        text("SELECT count(*) FROM invites WHERE org_id = :o AND status = 'pending' AND expires_at > :n"
             " AND (CAST(:x AS uuid) IS NULL OR id <> CAST(:x AS uuid))"),
        {"o": str(org_id), "n": _now(now), "x": exclude_invite_id},
    )).scalar_one()
    return int(active), int(reserved)


def _resolution(row, now: datetime) -> Resolution:
    return resolve(Facts(
        trial_ends_at=row["trial_ends_at"], aeiv_subscription_id=row["aeiv_subscription_id"],
        aeiv_status=row["aeiv_status"], period_end=row["current_period_end"],
        cancel_at_period_end=row["cancel_at_period_end"],
        deleted=row["subscription_status"] == Status.DELETED.value,
        complimentary=row["complimentary_grant_id"] is not None,
        verified_payment=bool(row["aeiv_subscription_id"])
        and row["payment_verified_subscription_id"] == row["aeiv_subscription_id"],
        aeiv_grants_access=bool(row["grants_access"]),
    ), now, current_policy())


async def get_entitlement(conn: AsyncConnection, org_id: str, now: datetime | None = None,
                          *, lock: bool = False) -> Entitlement:
    n = _now(now)
    row = await lock_row(conn, org_id, n) if lock else (
        (await conn.execute(text(_SELECT), {"o": str(org_id)})).mappings().first())
    if row is None:
        await create_trial(conn, org_id, n)
        row = (await conn.execute(text(_SELECT), {"o": str(org_id)})).mappings().first()
    r = _resolution(row, n)
    active, reserved = await count_seats(conn, org_id, n)
    return Entitlement(
        org_id=str(org_id), status=r.status, access=r.access, member_limit=row["member_limit"],
        active_members=active, reserved_invitations=reserved, over_limit=active > row["member_limit"],
        plan_type=row["plan_type"], trial_ends_at=row["trial_ends_at"],
        current_period_start=row["current_period_start"],
        current_period_end=row["current_period_end"], next_billing_date=row["next_billing_date"],
        cancel_at_period_end=row["cancel_at_period_end"], suspend_at=r.suspend_at, delete_at=r.delete_at,
        resolution=r, complimentary=row["complimentary_grant_id"] is not None,
        paid=bool(row["aeiv_subscription_id"]) and row["payment_verified_subscription_id"] == row["aeiv_subscription_id"],
    )


async def can_access(conn: AsyncConnection, org_id: str, now: datetime | None = None) -> bool:
    return (await get_entitlement(conn, org_id, now)).access


async def can_write(conn: AsyncConnection, org_id: str, now: datetime | None = None) -> bool:
    return (await get_entitlement(conn, org_id, now)).resolution.writable


async def member_limit(conn: AsyncConnection, org_id: str) -> int:
    return (await get_entitlement(conn, org_id)).member_limit


async def reserve_seat(conn: AsyncConnection, org_id: str, *, count: int = 1,
                       now: datetime | None = None, exclude_invite_id: str | None = None) -> None:
    """Take the org's subscription row lock and verify `count` more seats fit.
    Raises 403 when the org is suspended, 402 when over/at the limit. The lock
    is held until the caller's transaction ends, so the caller must perform the
    insert/activation in the SAME transaction."""
    n = _now(now)
    row = await lock_row(conn, org_id, n)
    r = _resolution(row, n)
    if not r.access:
        raise HTTPException(status.HTTP_403_FORBIDDEN, "organization subscription is suspended")
    active, reserved = await count_seats(conn, org_id, n, exclude_invite_id)
    limit = row["member_limit"]
    if active > limit:
        raise HTTPException(status.HTTP_402_PAYMENT_REQUIRED,
                            "organization is over its member limit; deactivate members or add seats")
    if active + reserved + count > limit:
        raise HTTPException(status.HTTP_402_PAYMENT_REQUIRED,
                            f"member limit reached ({limit}); add seats to invite more people")


async def release_seat(conn: AsyncConnection, org_id: str, now: datetime | None = None) -> None:
    """A removed/deactivated member or revoked/expired invite already stopped
    counting; just refresh the over-limit flag under the lock."""
    await refresh_over_limit(conn, org_id, now)


async def refresh_over_limit(conn: AsyncConnection, org_id: str, now: datetime | None = None) -> bool:
    row = await lock_row(conn, org_id, now)
    active, _ = await count_seats(conn, org_id, now)
    over = active > row["member_limit"]
    if over != row["over_limit"]:
        await conn.execute(
            text("UPDATE organization_subscriptions SET over_limit = :v, updated_at = now() WHERE org_id = :o"),
            {"v": over, "o": str(org_id)})
    return over
