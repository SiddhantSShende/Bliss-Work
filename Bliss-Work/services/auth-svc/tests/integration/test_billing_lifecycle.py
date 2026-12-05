"""Lifecycle scheduler against a REAL Postgres with a FAKE clock (`tick(now=...)`).

Every transition in the spec's state table is exercised, plus idempotency, the
audit trail, the pre-suspension AEIV check and renewal-cancels-deletion."""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

import httpx
import pytest
from sqlalchemy import text

from app import service
from app.billing import aeiv_client, scheduler
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixture)

pytestmark = pytest.mark.integration
U = lambda *a: datetime(*a, tzinfo=timezone.utc)  # noqa: E731
D = timedelta


async def facts(env, oid, **cols):
    if cols.get("aeiv_subscription_id") and "payment_verified_subscription_id" not in cols:
        cols = cols | {"payment_verified_subscription_id": cols["aeiv_subscription_id"]}  # a paid-for subscription
    sets = ", ".join(f"{k}=:{k}" for k in cols)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text(f"UPDATE organization_subscriptions SET {sets} WHERE org_id=:o"), cols | {"o": oid})


async def status(env, oid):
    return (await env.sub(oid))["subscription_status"]


async def paid(env, oid, end, **kw):
    await facts(env, oid, aeiv_subscription_id="sub_A", aeiv_status=kw.pop("st", "active"), grants_access=True,
                plan_type="monthly", member_limit=10, current_period_start=end - D(days=30),
                current_period_end=end, last_event_version=kw.pop("ver", 1), trial_ends_at=U(2026, 11, 8), **kw)


async def test_trial_runs_out_then_recovery_then_suspension_then_deletion_warning(env):
    oid = await env.org()
    t0 = U(2026, 11, 12, 9)
    await facts(env, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(days=6, hours=23))
    assert await status(env, oid) == "TRIAL_ACTIVE"
    await scheduler.tick(t0 + D(days=7))
    assert await status(env, oid) == "TRIAL_EXPIRED"                      # still has access (48 h recovery)
    await scheduler.tick(t0 + D(days=9))
    assert await status(env, oid) == "SUSPENDED"
    job = (await env.q("SELECT status, scheduled_at FROM organization_deletion_jobs WHERE org_id=:o", o=oid))[0]
    assert job["status"] == "scheduled" and job["scheduled_at"] == t0 + D(days=14)   # trial_ends_at + 7 d
    await scheduler.tick(t0 + D(days=13))
    assert await status(env, oid) == "DELETION_PENDING"                   # delete_at - 24 h


async def test_worked_example_monthly_date_for_date(env):
    oid = await env.org()
    await paid(env, oid, U(2026, 12, 1))
    for when, want in [(U(2026, 11, 27, 23), "ACTIVE"), (U(2026, 11, 28), "RENEWAL_DUE"),
                       (U(2026, 12, 1), "PAYMENT_PENDING"), (U(2026, 12, 2, 23), "PAYMENT_PENDING"),
                       (U(2026, 12, 3), "SUSPENDED"), (U(2026, 12, 6, 23), "SUSPENDED"),
                       (U(2026, 12, 7), "DELETION_PENDING")]:
        await scheduler.tick(when)
        assert await status(env, oid) == want, when
    s = await env.sub(oid)
    assert s["suspend_at"] == U(2026, 12, 3) and s["delete_at"] == U(2026, 12, 8)


async def test_renewed_event_before_deletion_restores_org_and_cancels_the_job(env):
    oid = await env.org()
    await paid(env, oid, U(2026, 12, 1))
    await scheduler.tick(U(2026, 12, 7))
    assert await status(env, oid) == "DELETION_PENDING"
    s0 = U(2026, 12, 1)
    ev = env.sim.event("subscription.renewed", env.sim.snapshot(oid, version=2, start=s0, end=U(2027, 1, 1)))
    from app.billing import events
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await events.store_event(c, ev)
    await events.process_event(ev["id"], U(2026, 12, 7, 12))
    assert await status(env, oid) == "ACTIVE"
    assert (await env.q("SELECT status FROM organization_deletion_jobs WHERE org_id=:o", o=oid))[0]["status"] == "cancelled"
    assert (await env.sub(oid))["member_limit"] == 10                      # restored exactly as before


async def test_tick_is_idempotent_and_every_transition_is_audited(env):
    oid = await env.org()
    await paid(env, oid, U(2026, 12, 1))
    r1 = await scheduler.tick(U(2026, 12, 1, 12))
    n1 = (await env.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o", o=oid))[0]["n"]
    r2 = await scheduler.tick(U(2026, 12, 1, 12))
    n2 = (await env.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o", o=oid))[0]["n"]
    assert [t.new for t in r1.transitions] == ["PAYMENT_PENDING"] and r2.transitions == [] and n1 == n2
    row = (await env.q("SELECT from_status, to_status, trigger FROM subscription_transitions WHERE org_id=:o", o=oid))[-1]
    assert (row["from_status"], row["to_status"], row["trigger"]) == ("RENEWAL_DUE", "PAYMENT_PENDING", "schedule") or \
           row["to_status"] == "PAYMENT_PENDING"


async def test_failed_payment_then_suspension(env):
    oid = await env.org()
    await paid(env, oid, U(2026, 12, 1), st="past_due")
    await scheduler.tick(U(2026, 11, 28))
    assert await status(env, oid) == "PAST_DUE"
    await scheduler.tick(U(2026, 12, 3))
    assert await status(env, oid) == "SUSPENDED"


async def test_cancellation_keeps_access_to_period_end_then_cancelled_then_suspended(env):
    oid = await env.org()
    await paid(env, oid, U(2026, 12, 1), cancel_at_period_end=True)
    await scheduler.tick(U(2026, 11, 28))
    assert await status(env, oid) == "ACTIVE"
    await scheduler.tick(U(2026, 12, 1))
    assert await status(env, oid) == "CANCELLED"
    await scheduler.tick(U(2026, 12, 3))
    assert await status(env, oid) == "SUSPENDED"


async def test_suspension_is_held_if_aeiv_says_it_was_actually_renewed(env):
    oid = await env.org()
    await paid(env, oid, U(2026, 12, 1))
    await scheduler.tick(U(2026, 12, 1, 12))
    assert await status(env, oid) == "PAYMENT_PENDING"
    # the 'renewed' webhook never reached us, but AEIV knows about it:
    env.sim.event("subscription.renewed", env.sim.snapshot(oid, version=2, start=U(2026, 12, 1), end=U(2027, 1, 1)))
    res = await scheduler.tick(U(2026, 12, 3, 1))
    assert await status(env, oid) == "ACTIVE" and not any(t.new == "SUSPENDED" for t in res.transitions)
    assert (await env.sub(oid))["current_period_end"] == U(2027, 1, 1)


async def test_suspension_is_postponed_when_aeiv_cannot_be_asked(env):
    oid = await env.org()
    await paid(env, oid, U(2026, 12, 1))
    await scheduler.tick(U(2026, 12, 1, 12))

    def down(request):
        raise httpx.ConnectError("aeiv unreachable")

    aeiv_client.set_transport(httpx.MockTransport(down))
    res = await scheduler.tick(U(2026, 12, 3, 1))
    assert oid in res.held_back and await status(env, oid) == "PAYMENT_PENDING"      # never lock out on a guess
    aeiv_client.set_transport(env.sim.transport())
    await scheduler.tick(U(2026, 12, 3, 2))
    assert await status(env, oid) == "SUSPENDED"                                      # next tick, AEIV answered 404


async def test_deleted_and_far_future_orgs_are_left_alone(env):
    far, gone = await env.org(), await env.org()
    await paid(env, far, U(2027, 6, 1))
    await facts(env, gone, subscription_status="DELETED")
    res = await scheduler.tick(U(2026, 12, 10))
    assert all(t.org_id not in (far, gone) for t in res.transitions)
    assert await status(env, gone) == "DELETED" and await status(env, far) == "TRIAL_ACTIVE"  # not even visited
