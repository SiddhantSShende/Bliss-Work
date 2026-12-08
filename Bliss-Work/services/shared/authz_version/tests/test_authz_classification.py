"""Why the authorization check could not reach a verdict, and what that does NOT change.

Uses a scripted fake Redis (no server needed) so the exception type and the apparent latency of the
call are exactly controlled. The security properties asserted here are the ones that must survive any
refinement of the *reason*:

  * an admin / write that cannot be verified is refused (fail closed) for EVERY reason;
  * a member read is allowed only in the documented degraded mode;
  * a refusal caused by this process's own overload is distinguishable from a Redis outage, never
    reported as "redis_unreachable", and does not poison the fail-fast window for other requests;
  * a failure of Redis itself still arms the window, and steady traffic never re-arms it.
"""
import asyncio

import pytest
from redis import exceptions as rexc

from authz_version import AuthzGuard, AuthzUnavailable

pytestmark = pytest.mark.asyncio(loop_scope="function")


class FakeRedis:
    def __init__(self, exc=None, clock=None, take=0.0):
        self.exc, self.clock, self.take, self.calls = exc, clock, take, 0

    async def mget(self, *keys):
        self.calls += 1
        if self.clock is not None:
            self.clock[0] += self.take  # how long the call "took" as the guard sees it
        if self.exc is not None:
            raise self.exc
        return ("1", None, None)


def claims(roles=("member",)):
    return {"sub": "u1", "roles": list(roles), "av": 1, "org_id": "o1"}


def guard(redis, t, **kw):
    return AuthzGuard(redis, fail_fast_seconds=5.0, clock=lambda: t[0], **kw)


async def reason_of(g, roles=("org_admin",), method="GET"):
    with pytest.raises(AuthzUnavailable) as ei:
        await g.check(claims(roles), method)
    return ei.value.reason


async def test_connection_error_is_redis_unreachable_and_fails_closed():
    t = [0.0]
    g = guard(FakeRedis(rexc.ConnectionError("refused"), t), t)
    assert await reason_of(g) == "redis_unreachable"


async def test_prompt_timeout_is_redis_timeout():
    t = [0.0]
    g = guard(FakeRedis(rexc.TimeoutError("slow redis"), t, take=0.25), t)
    assert await reason_of(g) == "redis_timeout"


async def test_asyncio_timeout_is_also_a_timeout():
    t = [0.0]
    g = guard(FakeRedis(asyncio.TimeoutError(), t, take=0.25), t)
    assert await reason_of(g) == "redis_timeout"


async def test_a_timer_that_fires_far_too_late_is_overload_not_redis():
    # The timeout was due at 0.25 s but the event loop only got to it after 1.5 s.
    t = [0.0]
    g = guard(FakeRedis(rexc.TimeoutError("late"), t, take=1.5), t)
    assert await reason_of(g) == "service_overloaded"


async def test_overload_probe_attributes_a_timeout_to_overload():
    t = [0.0]
    g = guard(FakeRedis(rexc.TimeoutError("x"), t, take=0.25), t, overload_probe=lambda: True)
    assert await reason_of(g) == "service_overloaded"


async def test_a_broken_probe_never_changes_the_decision_or_grants_access():
    t = [0.0]

    def boom():
        raise RuntimeError("probe bug")

    g = guard(FakeRedis(rexc.TimeoutError("x"), t, take=0.25), t, overload_probe=boom)
    assert await reason_of(g) == "redis_timeout"  # still refused; just not reclassified


@pytest.mark.parametrize("exc,take", [
    (rexc.ConnectionError("x"), 0.0),
    (rexc.TimeoutError("x"), 0.25),
    (rexc.TimeoutError("x"), 2.0),
])
async def test_every_reason_fails_closed_for_admins_and_writes(exc, take):
    t = [0.0]
    g = guard(FakeRedis(exc, t, take=take), t)
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(("org_admin",)), "GET")
    t[0] += 100  # leave any window so the next call reaches Redis again
    with pytest.raises(AuthzUnavailable):
        await g.check(claims(("member",)), "PATCH")


async def test_member_read_is_allowed_only_as_documented_degraded_mode():
    t = [0.0]
    g = guard(FakeRedis(rexc.TimeoutError("x"), t, take=2.0), t)
    assert await g.check(claims(("member",)), "GET") is None  # degraded-allow, not an exception


async def test_unavailable_carries_a_retry_hint_and_a_stable_http_contract():
    t = [0.0]
    g = guard(FakeRedis(rexc.ConnectionError("x"), t), t)
    with pytest.raises(AuthzUnavailable) as ei:
        await g.check(claims(("org_admin",)), "GET")
    assert ei.value.status_code == 503
    assert ei.value.code == "authorization_unavailable"  # shared with the Go and Rust twins
    assert ei.value.retry_after == 1


async def test_redis_failure_arms_the_window_and_requests_inside_it_do_not_touch_redis():
    t = [0.0]
    fake = FakeRedis(rexc.ConnectionError("x"), t)
    g = guard(fake, t)
    await reason_of(g)
    assert fake.calls == 1
    t[0] = 1.0
    assert await reason_of(g) == "redis_unreachable"  # remembered reason, same classification
    assert fake.calls == 1


async def test_steady_traffic_does_not_rearm_the_window():
    t = [0.0]
    fake = FakeRedis(rexc.ConnectionError("x"), t)
    g = guard(fake, t)
    await reason_of(g)  # arms until t=5
    for step in (1.0, 2.0, 3.0, 4.0, 4.9):  # constant traffic inside the window
        t[0] = step
        await reason_of(g)
    assert fake.calls == 1
    t[0] = 5.1  # the window was NOT extended by the traffic above, so Redis is asked again now
    await reason_of(g)
    assert fake.calls == 2


async def test_recovery_after_the_window_without_any_restart():
    t = [0.0]
    fake = FakeRedis(rexc.ConnectionError("x"), t)
    g = guard(fake, t)
    await reason_of(g)
    fake.exc = None
    t[0] = 6.0
    assert await g.check(claims(("org_admin",)), "GET") is None


async def test_overload_does_not_open_the_window_for_other_requests():
    t = [0.0]
    fake = FakeRedis(rexc.TimeoutError("late"), t, take=2.0)
    g = guard(fake, t)
    assert await reason_of(g) == "service_overloaded"
    fake.exc, fake.take = None, 0.0  # the very next request finds a healthy Redis
    assert await g.check(claims(("org_admin",)), "GET") is None
    assert fake.calls == 2  # it really asked Redis again instead of being refused from memory
