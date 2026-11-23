"""Owner-authorized complimentary subscriptions (no payment, no AEIV checkout).

A grant turns an organization's entitlement row into an ACTIVE subscription with
`seats` members and a fixed end date. It is the SAME entitlement row and the SAME
state machine every other plan uses: the grant adds one fact
(`organization_subscriptions.complimentary_grant_id`), the resolver reads it, and
seat enforcement (`entitlement.reserve_seat`) therefore needs no special case.

What a grant is NOT: it creates no AEIV subscription, no Razorpay reference, no
invoice and no renewal. Nothing here talks to AEIV.

There is intentionally no HTTP route for this. Granting free service is a platform
owner decision, so it is reachable only through `app/jobs/grant_complimentary.py`
on the host, never as an endpoint an organization's own admins could call.

Every function takes a caller-owned transaction on a bypass-RLS connection and
serialises on the organization's subscription row lock, so two concurrent grants
for one organization cannot both succeed.
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .. import service
from . import entitlement, lifecycle

PRODUCT = "blisswork"
PLANS = ("monthly", "annual")
MAX_SEATS = 10_000


class ComplimentaryError(Exception):
    """A refused grant/revoke. The message is safe to show the operator."""


@dataclass(frozen=True)
class Grant:
    id: str
    org_id: str
    plan_type: str
    seats: int
    status: str
    activated_at: datetime
    expires_at: datetime
    reason: str
    granted_by: str


def add_years(dt: datetime, years: int) -> datetime:
    """The same calendar instant `years` later ("exactly one year after activation").
    29 February maps to 28 February rather than raising."""
    try:
        return dt.replace(year=dt.year + years)
    except ValueError:
        return dt.replace(year=dt.year + years, day=28)


def _grant(row) -> Grant:
    return Grant(id=str(row["id"]), org_id=str(row["org_id"]), plan_type=row["plan_type"], seats=row["seats"],
                 status=row["status"], activated_at=row["activated_at"], expires_at=row["expires_at"],
                 reason=row["reason"], granted_by=row["granted_by"])


async def _active_grant(conn: AsyncConnection, org_id: str):
    return (await conn.execute(
        text("SELECT * FROM complimentary_grants WHERE org_id=:o AND product=:p AND status='active' FOR UPDATE"),
        {"o": org_id, "p": PRODUCT})).mappings().first()


async def _audit(conn: AsyncConnection, org_id: str, action: str, grant_id: str, meta: dict) -> None:
    await service.write_audit(conn, org_id=org_id, actor_id=None, action=action, target=grant_id, meta=meta)


async def grant(conn: AsyncConnection, *, org_id: str, seats: int, granted_by: str, reason: str,
                plan_type: str = "annual", years: int = 1, expect_org_name: str | None = None,
                now: datetime | None = None) -> tuple[Grant, bool]:
    """Provision (or re-confirm) a grant. Returns (grant, created).

    Idempotent: asking again for the same organization/plan/seats while the grant is
    live returns it unchanged. A request that DIFFERS from the live grant is
    refused rather than silently changing someone's subscription."""
    if plan_type not in PLANS:
        raise ComplimentaryError(f"plan must be one of {PLANS}")
    if not 1 <= seats <= MAX_SEATS:
        raise ComplimentaryError(f"seats must be between 1 and {MAX_SEATS}")
    if not 1 <= years <= 10:
        raise ComplimentaryError("years must be between 1 and 10")
    if not reason.strip():
        raise ComplimentaryError("a reason is required for the audit trail")
    n = now or datetime.now(timezone.utc)
    oid = str(org_id)

    org = (await conn.execute(text("SELECT name FROM orgs WHERE id=:o AND deleted_at IS NULL"), {"o": oid})).first()
    if org is None:
        raise ComplimentaryError("organization not found (or deleted)")
    if expect_org_name is not None and org[0].strip().casefold() != expect_org_name.strip().casefold():
        raise ComplimentaryError(f"organization name mismatch: expected {expect_org_name!r}, found {org[0]!r}")

    sub = await entitlement.lock_row(conn, oid, n)  # serialises concurrent grants for this org
    existing = await _active_grant(conn, oid)
    if existing is not None:
        if existing["expires_at"] > n:
            if existing["plan_type"] == plan_type and existing["seats"] == seats:
                return _grant(existing), False
            raise ComplimentaryError(
                f"organization already has an active complimentary grant {existing['id']} "
                f"({existing['seats']} seats, {existing['plan_type']}); revoke it first to change the terms")
        await conn.execute(text("UPDATE complimentary_grants SET status='expired' WHERE id=:g"), {"g": existing["id"]})
    if sub["aeiv_subscription_id"]:
        raise ComplimentaryError(
            "organization has an AEIV subscription on record; resolve that before granting a complimentary one")

    gid = service.new_uuid()
    expires = add_years(n, years)
    await conn.execute(
        text("INSERT INTO complimentary_grants (id, org_id, product, plan_type, seats, activated_at, expires_at, "
             "granted_by, reason) VALUES (:i, :o, :p, :plan, :s, :a, :e, :by, :r)"),
        {"i": gid, "o": oid, "p": PRODUCT, "plan": plan_type, "s": seats, "a": n, "e": expires,
         "by": granted_by[:200], "r": reason.strip()[:1000]})
    await conn.execute(
        text("UPDATE organization_subscriptions SET complimentary_grant_id=:g, plan_type=:plan, member_limit=:s, "
             "grants_access=true, aeiv_status=NULL, current_period_start=:a, current_period_end=:e, "
             "next_billing_date=NULL, cancel_at_period_end=false, updated_at=now() WHERE org_id=:o"),
        {"g": gid, "plan": plan_type, "s": seats, "a": n, "e": expires, "o": oid})
    tr = await lifecycle.recompute(conn, oid, n, trigger="complimentary_grant")
    created = _grant((await conn.execute(text("SELECT * FROM complimentary_grants WHERE id=:g"), {"g": gid}))
                     .mappings().one())
    await _audit(conn, oid, "billing.complimentary_granted", gid, {
        "product": PRODUCT, "plan": plan_type, "subscriptionType": "COMPLIMENTARY", "seats": seats,
        "paymentAmountMinor": 0, "paymentStatus": "NOT_REQUIRED", "autoRenew": False,
        "activatedAt": n.isoformat(), "expiresAt": expires.isoformat(), "grantedBy": granted_by[:200],
        "reason": reason.strip()[:1000], "statusBefore": tr.old, "statusAfter": tr.new})
    return created, True


async def revoke(conn: AsyncConnection, *, org_id: str, revoked_by: str, reason: str,
                 now: datetime | None = None) -> Grant:
    """End the live grant now. The subscription then ends like any other: the usual
    short recovery window, then suspension. Nobody is removed and the seat limit is
    left as it was, so nothing is lost by revoking by mistake and granting again."""
    if not reason.strip():
        raise ComplimentaryError("a reason is required for the audit trail")
    n = now or datetime.now(timezone.utc)
    oid = str(org_id)
    await entitlement.lock_row(conn, oid, n)
    existing = await _active_grant(conn, oid)
    if existing is None:
        raise ComplimentaryError("organization has no active complimentary grant")
    await conn.execute(
        text("UPDATE complimentary_grants SET status='revoked', revoked_at=:n, revoked_by=:by, revoked_reason=:r "
             "WHERE id=:g"), {"n": n, "by": revoked_by[:200], "r": reason.strip()[:1000], "g": existing["id"]})
    await conn.execute(
        text("UPDATE organization_subscriptions SET current_period_end=LEAST(current_period_end, :n), "
             "updated_at=now() WHERE org_id=:o AND complimentary_grant_id=:g"),
        {"n": n, "o": oid, "g": existing["id"]})
    tr = await lifecycle.recompute(conn, oid, n, trigger="complimentary_revoke")
    await _audit(conn, oid, "billing.complimentary_revoked", str(existing["id"]), {
        "revokedBy": revoked_by[:200], "reason": reason.strip()[:1000], "statusBefore": tr.old, "statusAfter": tr.new})
    return _grant((await conn.execute(text("SELECT * FROM complimentary_grants WHERE id=:g"),
                                      {"g": existing["id"]})).mappings().one())
