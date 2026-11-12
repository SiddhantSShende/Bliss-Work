"""Seat / trial enforcement against a REAL Postgres (the whole point is what
concurrent transactions can do): active + pending invitations <= member_limit.

Marked `integration` (needs Docker); excluded from the unit gate.
"""
from __future__ import annotations

import asyncio
import uuid
from datetime import datetime, timedelta, timezone

import pytest
from fastapi import HTTPException
from sqlalchemy import text

from app import service
from app.billing import entitlement

pytestmark = pytest.mark.integration

NOW = datetime(2026, 11, 12, 9, 0, tzinfo=timezone.utc)


async def _org(engine, *, active: int, pending: int = 0, limit: int | None = None) -> str:
    org_id = str(uuid.uuid4())
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(
            text("INSERT INTO orgs (id, name, slug) VALUES (:i, 'Seats Co', :s)"),
            {"i": org_id, "s": f"seats-{org_id}"},
        )
        for _ in range(active):
            uid = str(uuid.uuid4())
            await conn.execute(
                text("INSERT INTO users (id, org_id, username, password_hash) VALUES (:i, :o, :u, 'x')"),
                {"i": uid, "o": org_id, "u": f"u-{uid[:8]}"},
            )
        for _ in range(pending):
            await _invite(conn, org_id)
        await entitlement.create_trial(conn, org_id, NOW)
        if limit is not None:
            await conn.execute(
                text("UPDATE organization_subscriptions SET member_limit=:l WHERE org_id=:o"),
                {"l": limit, "o": org_id},
            )
    return org_id


async def _invite(conn, org_id: str) -> str:
    iid = str(uuid.uuid4())
    rid = (await conn.execute(text("SELECT id FROM roles WHERE name='member'"))).scalar()
    await conn.execute(
        text(
            "INSERT INTO invites (id, org_id, email, role_id, token_hash, expires_at) "
            "VALUES (:i, :o, :e, :r, :h, now() + interval '72 hours')"
        ),
        {"i": iid, "o": org_id, "e": f"{iid}@x.test", "r": rid, "h": iid.encode()},
    )
    return iid


async def _reserve(engine, org_id: str, **kw) -> None:
    async with engine.begin() as conn:
        await service.set_org_guc(conn, org_id)
        await entitlement.reserve_seat(conn, org_id, now=NOW, **kw)


async def test_new_org_gets_a_seven_day_trial_with_nine_seats(sa_engine):
    org = await _org(sa_engine, active=1)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        e = await entitlement.get_entitlement(conn, org, NOW)
        row = (await conn.execute(text(
            "SELECT trial_ends_at - trial_started_at FROM organization_subscriptions WHERE org_id=:o"
        ), {"o": org})).scalar()
    assert e.status.value == "TRIAL_ACTIVE" and e.member_limit == 9 and e.access
    assert row == timedelta(days=7) and e.available_seats == 8


async def test_tenth_member_is_rejected_in_trial(sa_engine):
    org = await _org(sa_engine, active=9)
    with pytest.raises(HTTPException) as ei:
        await _reserve(sa_engine, org)
    assert ei.value.status_code == 402


async def test_pending_invitations_reserve_seats_and_revocation_releases(sa_engine):
    org = await _org(sa_engine, active=7, pending=2)
    with pytest.raises(HTTPException):
        await _reserve(sa_engine, org)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        await conn.execute(text(
            "UPDATE invites SET status='revoked' WHERE id=(SELECT id FROM invites WHERE org_id=:o LIMIT 1)"
        ), {"o": org})
    await _reserve(sa_engine, org)  # one seat freed


async def test_acceptance_does_not_double_count_its_own_invite(sa_engine):
    org = await _org(sa_engine, active=8)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        iid = await _invite(conn, org)
    with pytest.raises(HTTPException):
        await _reserve(sa_engine, org)  # a NEW invite would be the 10th
    await _reserve(sa_engine, org, exclude_invite_id=iid)  # accepting the existing one is fine


async def test_concurrent_invitations_never_exceed_the_limit(sa_engine):
    org = await _org(sa_engine, active=6)  # 3 seats left

    async def attempt() -> bool:
        try:
            async with sa_engine.begin() as conn:
                await service.set_org_guc(conn, org)
                await entitlement.reserve_seat(conn, org, now=NOW)
                await _invite(conn, org)
                await asyncio.sleep(0.05)  # hold the lock so racers really overlap
            return True
        except HTTPException:
            return False

    results = await asyncio.gather(*[attempt() for _ in range(12)])
    assert sum(results) == 3
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        e = await entitlement.get_entitlement(conn, org, NOW)
    assert e.active_members + e.reserved_invitations == 9


async def test_seat_increase_allows_the_tenth_and_decrease_sets_over_limit(sa_engine):
    org = await _org(sa_engine, active=9)
    with pytest.raises(HTTPException):
        await _reserve(sa_engine, org)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        await conn.execute(text("UPDATE organization_subscriptions SET member_limit=10 WHERE org_id=:o"), {"o": org})
    await _reserve(sa_engine, org)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        await conn.execute(text("UPDATE organization_subscriptions SET member_limit=5 WHERE org_id=:o"), {"o": org})
        assert await entitlement.refresh_over_limit(conn, org, NOW) is True
        e = await entitlement.get_entitlement(conn, org, NOW)
    assert e.over_limit and e.access and e.active_members == 9  # nobody removed, still working
    with pytest.raises(HTTPException) as ei:
        await _reserve(sa_engine, org)
    assert ei.value.status_code == 402


async def test_suspended_org_cannot_add_members(sa_engine):
    org = await _org(sa_engine, active=2)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        await conn.execute(text(
            "UPDATE organization_subscriptions SET trial_ends_at = :t WHERE org_id=:o"
        ), {"t": NOW - timedelta(days=3), "o": org})
    with pytest.raises(HTTPException) as ei:
        await _reserve(sa_engine, org)
    assert ei.value.status_code == 403
