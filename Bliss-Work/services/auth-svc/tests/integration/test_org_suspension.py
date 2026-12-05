"""Suspension, end to end across the pieces auth-svc owns: the published Redis
flag, the shared guard that every service uses to read it, and the refusal to mint
new sessions for members. Real Postgres + real Redis; no mocks of either."""
from __future__ import annotations

import os
import uuid
from datetime import datetime, timedelta, timezone

import pytest
import pytest_asyncio
from redis import asyncio as aioredis
from sqlalchemy import text

from app import authz_publish, service
from authz_version import SENTINEL_KEY, AuthzGuard, OrgSuspended
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixture: org/q/sub helpers)
from tests.integration.test_billing_notices import add_user

pytestmark = pytest.mark.integration
REDIS_URL = os.environ.get("AUTHZ_TEST_REDIS_URL", "redis://127.0.0.1:55445/0")
D = timedelta


@pytest_asyncio.fixture
async def rds(env, monkeypatch):  # noqa: F811
    monkeypatch.setattr(authz_publish, "engine", env.engine)
    r = aioredis.from_url(REDIS_URL, decode_responses=True, socket_timeout=1, socket_connect_timeout=1)
    await r.flushdb()
    yield r
    await r.flushdb()
    await r.aclose()


async def set_status(env, oid, status):
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET subscription_status=:s WHERE org_id=:o"), {"s": status, "o": oid})


def claims(org, roles=("member",), sub="u1"):
    return {"sub": sub, "roles": list(roles), "av": 1, "org_id": org}


async def test_the_publisher_flags_exactly_the_blocked_orgs_and_announces_changes_once(env, rds):
    a, b, c = await env.org(), await env.org(), await env.org()
    await set_status(env, a, "SUSPENDED")
    await set_status(env, b, "DELETION_PENDING")
    pub = authz_publish.AuthzPublisher(rds)
    sub = rds.pubsub()
    await sub.subscribe("orgsusp:changed")
    await sub.get_message(timeout=1)                       # subscribe confirmation
    flagged, cleared = await pub.sync_org_suspensions()
    assert flagged >= 2 and cleared == 0
    assert await rds.get(f"orgsusp:{a}") == "1" and await rds.get(f"orgsusp:{b}") == "1" and await rds.get(f"orgsusp:{c}") is None
    assert 0 < await rds.ttl(f"orgsusp:{a}") <= authz_publish.ORG_FLAG_TTL_SECONDS
    seen = set()
    for _ in range(5):
        m = await sub.get_message(timeout=0.5)
        if m and m["type"] == "message":
            seen.add(m["data"])
    assert {f"{a}:1", f"{b}:1"} <= seen
    await pub.sync_org_suspensions()                       # nothing changed: no new announcement
    assert (await sub.get_message(timeout=0.3)) is None
    await sub.aclose()


async def test_restoring_an_org_clears_its_flag_and_announces_it(env, rds):
    a = await env.org()
    await set_status(env, a, "SUSPENDED")
    pub = authz_publish.AuthzPublisher(rds)
    await pub.sync_org_suspensions()
    sub = rds.pubsub()
    await sub.subscribe("orgsusp:changed")
    await sub.get_message(timeout=1)
    await set_status(env, a, "ACTIVE")
    _, cleared = await pub.sync_org_suspensions()
    assert cleared == 1 and await rds.get(f"orgsusp:{a}") is None
    m = None
    for _ in range(5):
        m = await sub.get_message(timeout=0.5)
        if m and m["type"] == "message":
            break
    assert m and m["data"] == f"{a}:0"
    await sub.aclose()


async def test_a_flushed_redis_is_repopulated_by_the_next_pass(env, rds):
    a = await env.org()
    await set_status(env, a, "SUSPENDED")
    pub = authz_publish.AuthzPublisher(rds)
    await pub.sync_org_suspensions()
    await rds.flushdb()                                    # Redis restarted
    await pub.sync_org_suspensions()
    assert await rds.get(f"orgsusp:{a}") == "1"


async def test_published_flag_is_what_the_shared_guard_every_service_uses_acts_on(env, rds):
    suspended, healthy = await env.org(), await env.org()
    await set_status(env, suspended, "SUSPENDED")
    await authz_publish.AuthzPublisher(rds).reconcile()    # the real reconcile: flags THEN the sentinel
    assert await rds.get(SENTINEL_KEY) is not None
    guard, admin_guard = AuthzGuard(rds), AuthzGuard(rds, allow_admins=True)
    with pytest.raises(OrgSuspended):
        await guard.check(claims(suspended), "GET")
    with pytest.raises(OrgSuspended):
        await guard.check(claims(suspended, ("org_admin",)), "POST")
    await admin_guard.check(claims(suspended, ("org_admin",)), "POST")      # auth-svc / notification-svc
    with pytest.raises(OrgSuspended):
        await admin_guard.check(claims(suspended), "GET")                   # members never
    await guard.check(claims(healthy), "POST")
    # renewal: statuses flip, one sync later the very same token works again
    await set_status(env, suspended, "ACTIVE")
    await authz_publish.AuthzPublisher(rds).sync_org_suspensions()
    await guard.check(claims(suspended), "GET")


async def test_members_cannot_mint_a_session_in_a_suspended_org_but_admins_can(env):
    oid = await env.org()
    member, admin = await add_user(env, oid, "member"), await add_user(env, oid, "org_admin")

    async def blocked(uid):
        async with env.engine.begin() as c:
            await service.set_bypass_rls(c)
            return await service.org_subscription_blocks(c, uid)

    assert await blocked(member) is False                                   # trial: fine
    # The decision is the state machine over the stored FACTS and the live clock — not
    # the stored status column, which can lag a scheduler tick. Make the facts say "suspended":
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET trial_ends_at = now() - interval '10 days' WHERE org_id=:o"), {"o": oid})
    assert await blocked(member) is True
    assert await blocked(admin) is False                                    # owners/admins can still sign in to renew
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET aeiv_subscription_id='sub_A', payment_verified_subscription_id='sub_A', aeiv_status='active', grants_access=true, "
                             "current_period_end = now() + interval '20 days', last_event_version=1 WHERE org_id=:o"), {"o": oid})
    assert await blocked(member) is False                                   # renewed: members straight back in


async def test_session_minting_and_refresh_refuse_blocked_members(env, monkeypatch):
    from fastapi import HTTPException

    async def yes(conn, uid):
        return True

    async def no(conn, uid):
        return False

    async def av(conn, uid):
        return 1

    async def dto(conn, uid, **k):
        return object()

    monkeypatch.setattr(service, "authz_version_of", av)
    monkeypatch.setattr(service, "user_dto", dto)
    monkeypatch.setattr(service, "org_pending_deletion", no)
    monkeypatch.setattr(service, "org_subscription_blocks", yes)
    with pytest.raises(HTTPException) as ei:
        async with env.engine.begin() as c:
            await service.build_session(c, str(uuid.uuid4()))
    assert ei.value.status_code == 403 and "suspended" in ei.value.detail
