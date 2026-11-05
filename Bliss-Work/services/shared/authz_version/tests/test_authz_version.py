"""AuthzGuard against a REAL Redis (AUTHZ_TEST_REDIS_URL), including outages."""
import os

import pytest
import pytest_asyncio
from redis import asyncio as aioredis

from authz_version import (
    SENTINEL_KEY,
    AuthzGuard,
    AuthzUnavailable,
    StaleAuthorization,
    build_guard,
)

URL = os.environ.get("AUTHZ_TEST_REDIS_URL", "redis://127.0.0.1:55445/0")
pytestmark = pytest.mark.asyncio(loop_scope="function")


@pytest_asyncio.fixture
async def r():
    c = aioredis.from_url(URL, decode_responses=True, socket_timeout=0.25, socket_connect_timeout=0.25)
    await c.flushdb()
    yield c
    await c.flushdb()
    await c.aclose()


def claims(av=1, roles=("member",), sub="u1"):
    return {"sub": sub, "roles": list(roles), "av": av}


async def ready(r):
    await r.set(SENTINEL_KEY, "1", ex=90)


async def test_current_version_passes(r):
    await ready(r)
    await r.set("authz:v:u1", 3)
    g = AuthzGuard(r)
    await g.check(claims(av=3), "GET")
    await g.check(claims(av=4), "POST")


async def test_stale_version_is_rejected_for_every_method_and_role(r):
    await ready(r)
    await r.set("authz:v:u1", 3)
    g = AuthzGuard(r)
    for roles in (("member",), ("org_admin",)):
        for m in ("GET", "POST", "DELETE"):
            with pytest.raises(StaleAuthorization):
                await g.check(claims(av=2, roles=roles), m)


async def test_unchanged_user_with_ready_sentinel_passes(r):
    await ready(r)
    await AuthzGuard(r).check(claims(av=1), "POST")


async def test_missing_or_bad_claim_is_rejected(r):
    await ready(r)
    g = AuthzGuard(r)
    for bad in (None, 0, -1, "3", True, 1.5):
        c = claims()
        c["av"] = bad
        with pytest.raises(StaleAuthorization):
            await g.check(c, "GET")
    c = claims()
    del c["av"]
    with pytest.raises(StaleAuthorization):
        await g.check(c, "GET")


async def test_super_admin_has_no_version_and_passes(r):
    await AuthzGuard(r).check({"sub": "x", "roles": ["super_admin"]}, "POST")


async def test_flushed_redis_fails_closed_for_admins_and_writes_but_not_member_reads(r):
    g = AuthzGuard(r)  # sentinel absent: Redis was flushed / replaced
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(roles=("org_admin",)), "GET")
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(), "POST")
    await g.check(claims(), "GET")  # the one documented fallback


async def test_stale_cache_value_is_never_trusted_without_the_sentinel(r):
    await r.set("authz:v:u1", 9)  # key present, sentinel gone
    g = AuthzGuard(r)
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(av=1, roles=("org_admin",)), "GET")


async def test_redis_outage_fails_closed_then_recovers():
    dead = aioredis.from_url("redis://127.0.0.1:1/0", decode_responses=True, socket_timeout=0.2, socket_connect_timeout=0.2)
    t = [0.0]
    g = AuthzGuard(dead, fail_fast_seconds=1.0, clock=lambda: t[0])
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(roles=("org_admin",)), "GET")
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(), "PATCH")
    await g.check(claims(), "GET")  # member read: documented fallback
    # recovery: point at a live Redis and let the fail-fast window pass
    live = aioredis.from_url(URL, decode_responses=True)
    await live.flushdb()
    await live.set(SENTINEL_KEY, "1", ex=90)
    await live.set("authz:v:u1", 5)
    g._redis, t[0] = live, 10.0
    with pytest.raises(StaleAuthorization):
        await g.check(claims(av=2, roles=("org_admin",)), "GET")
    await g.check(claims(av=5, roles=("org_admin",)), "POST")
    await live.flushdb()
    await live.aclose()


async def test_fail_fast_window_avoids_hammering_a_down_redis():
    dead = aioredis.from_url("redis://127.0.0.1:1/0", decode_responses=True, socket_timeout=0.2, socket_connect_timeout=0.2)
    t = [0.0]
    g = AuthzGuard(dead, fail_fast_seconds=5.0, clock=lambda: t[0])
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(), "POST")
    calls = []
    real = dead.mget

    async def spy(*a, **k):
        calls.append(1)
        return await real(*a, **k)

    dead.mget = spy
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(), "POST")
    assert calls == []  # inside the window nothing is sent


async def test_a_corrupt_stored_version_is_treated_as_unavailable_for_privileged(r):
    await ready(r)
    await r.set("authz:v:u1", "not-a-number")
    with pytest.raises(AuthzUnavailable):
        await AuthzGuard(r).check(claims(roles=("org_admin",)), "GET")


def test_build_guard_refuses_to_start_in_production_without_redis():
    with pytest.raises(RuntimeError):
        build_guard("", environment="production", service="x")
    assert not build_guard("", environment="development", service="x").enabled
    assert build_guard("redis://127.0.0.1:55445/0", environment="production", service="x").enabled
