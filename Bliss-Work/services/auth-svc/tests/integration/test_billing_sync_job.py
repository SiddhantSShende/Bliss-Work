"""The billing sync JOB (app.jobs.billing_sync) end to end against a REAL Postgres at the
RLS-scoped role, driving the REAL state machine, lifecycle and scheduler (nothing about
the business rules is mocked). Local integration tests: AEIV is the in-repo simulator.

Time-driven rules are exercised with a fake clock through `scheduler.tick(now)`;
whole-job behaviour (lock, run ledger, flags, exit codes, health) with `billing_sync.run()`.
"""
from __future__ import annotations

import asyncio
import os
from datetime import datetime, timedelta, timezone

import httpx
import pytest
import pytest_asyncio
from redis import asyncio as aioredis
from sqlalchemy import text

from app import authz_publish, service
from app.billing import aeiv_client, lifecycle, scheduler
from app.config import settings
from app.jobs import billing_sync
from tests.integration.test_aeiv_billing import _grant_comp, _principal, env  # noqa: F401  (shared fixtures)

pytestmark = pytest.mark.integration
U = lambda *a: datetime(*a, tzinfo=timezone.utc)  # noqa: E731
D = timedelta
REDIS_URL = os.environ.get("AUTHZ_TEST_REDIS_URL", "redis://127.0.0.1:55445/0")


@pytest_asyncio.fixture
async def job(env, monkeypatch):  # noqa: F811
    monkeypatch.setattr(billing_sync, "engine", env.engine)
    monkeypatch.setattr(authz_publish, "engine", env.engine)
    from app.billing import aeiv_deletion_notice  # billing-sync also delivers the durable AEIV deletion notices
    monkeypatch.setattr(aeiv_deletion_notice, "engine", env.engine)
    monkeypatch.setattr(billing_sync, "_push_metrics", lambda *a, **k: None)  # no Pushgateway in tests
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("DELETE FROM billing_sync_runs"))
        await c.execute(text("DELETE FROM organization_subscriptions WHERE org_id NOT IN (SELECT id FROM orgs)"))
    yield env
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("DELETE FROM billing_sync_runs"))
        await c.execute(text("DELETE FROM organization_subscriptions"))  # a SUSPENDED row must not leak into other files
        await c.execute(text("DELETE FROM complimentary_grants"))


async def facts(e, oid, **cols):
    if cols.get("aeiv_subscription_id") and "payment_verified_subscription_id" not in cols:
        cols = cols | {"payment_verified_subscription_id": cols["aeiv_subscription_id"]}  # a paid-for subscription
    sets = ", ".join(f"{k}=:{k}" for k in cols)
    await e.q(f"UPDATE organization_subscriptions SET {sets} WHERE org_id=:o RETURNING 1", **cols, o=oid)


async def status(e, oid):
    return (await e.sub(oid))["subscription_status"]


async def counts(e, oid):
    q = lambda sql: e.q(sql, o=oid)  # noqa: E731
    return {
        "transitions": len(await q("SELECT 1 FROM subscription_transitions WHERE org_id=:o")),
        "ledger": len(await q("SELECT 1 FROM billing_notifications WHERE org_id=:o")),
        "deletion_jobs": len(await q("SELECT 1 FROM organization_deletion_jobs WHERE org_id=:o")),
        "notices": len(await q("SELECT 1 FROM outbox WHERE payload->>'type'='billing.notice' AND payload->>'orgId'=CAST(:o AS text)")),
    }


# ── time-driven transitions (fake clock) ─────────────────────────────────────

async def test_an_active_subscription_stays_active_and_nothing_is_written(job):
    oid = await job.org()
    end = U(2027, 1, 1)
    await facts(job, oid, aeiv_subscription_id="sub_A", aeiv_status="active", grants_access=True, plan_type="annual",
                member_limit=10, current_period_start=end - D(days=365), current_period_end=end,
                last_event_version=1, trial_ends_at=U(2026, 11, 8), subscription_status="ACTIVE")
    before = await job.sub(oid)
    res = await scheduler.tick(U(2026, 11, 23))
    assert await status(job, oid) == "ACTIVE" and not res.transitions
    after = await job.sub(oid)
    assert (after["member_limit"], after["current_period_end"]) == (before["member_limit"], before["current_period_end"])
    assert (await counts(job, oid))["transitions"] == 0


async def test_trial_expiry_grace_suspension_and_deletion_scheduling_follow_the_policy(job):
    oid = await job.org()
    t0 = U(2026, 11, 12, 9)
    await facts(job, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    assert (await scheduler.tick(t0 + D(days=7, minutes=1))).counts()["expirations"] == 1
    assert await status(job, oid) == "TRIAL_EXPIRED"
    await scheduler.tick(t0 + D(days=8, hours=23))                      # inside the 48 h recovery window
    assert await status(job, oid) == "TRIAL_EXPIRED"
    res = await scheduler.tick(t0 + D(days=9, minutes=1))               # recovery over
    assert await status(job, oid) == "SUSPENDED" and res.counts()["suspensions"] == 1
    jobs = await job.q("SELECT status, scheduled_at FROM organization_deletion_jobs WHERE org_id=:o", o=oid)
    assert [(j["status"], j["scheduled_at"]) for j in jobs] == [("scheduled", t0 + D(days=14))]


async def test_a_renewal_restores_the_organization_and_cancels_the_scheduled_deletion(job):
    oid = await job.org()
    # Anchored to the real clock: the renewal event below is processed with the REAL "now", so a hard-coded period (the old
    # 2026-11-22 + 30 days) silently expires and this test starts failing the day that period ends. Everything else is relative.
    t0 = datetime.now(timezone.utc).replace(minute=0, second=0, microsecond=0) - D(days=10)
    await facts(job, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(days=10))
    assert await status(job, oid) == "SUSPENDED"
    s0 = t0 + D(days=10)
    snap = job.sim.snapshot(oid, qty=12, start=s0, end=s0 + D(days=30))
    r = await job.post(job.sim.event("subscription.activated", snap))
    assert r.status_code == 200
    assert await status(job, oid) == "ACTIVE" and (await job.sub(oid))["member_limit"] == 12
    assert [j["status"] for j in await job.q("SELECT status FROM organization_deletion_jobs WHERE org_id=:o", o=oid)] == ["cancelled"]


async def test_a_run_that_was_missed_is_fully_recovered_by_the_next_one(job):
    oid = await job.org()
    t0 = U(2026, 11, 1, 9)
    await facts(job, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(days=3))                                # last tick before the outage
    res = await scheduler.tick(t0 + D(days=14))                         # nothing ran for 11 days
    assert await status(job, oid) == "DELETION_PENDING"                 # straight to where the clock says it is
    assert len(res.transitions) == 1 and (res.transitions[0].old, res.transitions[0].new) == ("TRIAL_ACTIVE", "DELETION_PENDING")
    assert (await scheduler.tick(t0 + D(days=14, minutes=15))).transitions == []


async def test_the_job_schedules_deletion_but_never_deletes_anything(job):
    oid = await job.org()
    await facts(job, oid, trial_ends_at=U(2026, 11, 1))
    uid = (await _principal(job, oid, admin=True)).user_id
    await scheduler.tick(U(2027, 6, 1))                                 # far past every grace period
    assert await status(job, oid) == "DELETION_PENDING"
    assert (await job.q("SELECT status FROM organization_deletion_jobs WHERE org_id=:o", o=oid))[0]["status"] == "scheduled"
    assert (await job.q("SELECT deleted_at FROM orgs WHERE id=:o", o=oid))[0]["deleted_at"] is None
    assert len(await job.q("SELECT 1 FROM users WHERE id=:u", u=uid)) == 1


# ── complimentary grants ─────────────────────────────────────────────────────

async def test_a_complimentary_grant_beats_an_expired_trial_and_pays_nothing(job):
    oid = await job.org()
    await facts(job, oid, trial_started_at=U(2026, 1, 1), trial_ends_at=U(2026, 1, 8))   # trial ended long ago
    gid = await _grant_comp(job, oid, seats=10)
    grant = (await job.q("SELECT activated_at, expires_at FROM complimentary_grants WHERE id=:g", g=gid))[0]
    # the stored row is deliberately stale: only the grant keeps it alive
    await facts(job, oid, subscription_status="TRIAL_EXPIRED")
    res = await scheduler.tick(grant["activated_at"] + D(days=40))
    assert await status(job, oid) == "ACTIVE" and res.complimentary_protected == 1       # healed from the grant
    s = await job.sub(oid)
    assert (s["member_limit"], s["plan_type"], s["next_billing_date"], s["cancel_at_period_end"]) == (10, "annual", None, False)
    assert s["aeiv_subscription_id"] is None and s["last_payment_reference"] is None
    for d in (1, 90, 200, 364):                                                          # never before its real expiry
        await scheduler.tick(grant["activated_at"] + D(days=d))
        assert await status(job, oid) == "ACTIVE", d
    assert job.sim.pull_calls == []                                                       # AEIV never asked...
    assert not await job.q("SELECT 1 FROM billing_events") and not await job.q("SELECT 1 FROM billing_handover_tokens")
    assert (await job.sub(oid))["member_limit"] == 10                                    # ...and seats never touched


async def test_a_complimentary_grant_expires_on_time_then_the_normal_policy_applies(job):
    oid = await job.org()
    gid = await _grant_comp(job, oid)
    end = (await job.q("SELECT expires_at FROM complimentary_grants WHERE id=:g", g=gid))[0]["expires_at"]
    assert await status(job, oid) == "ACTIVE"
    await scheduler.tick(end - D(minutes=1))
    assert await status(job, oid) == "ACTIVE"
    await scheduler.tick(end)
    assert await status(job, oid) == "CANCELLED"                                         # ended, 48 h recovery
    res = await scheduler.tick(end + D(hours=49))
    assert await status(job, oid) == "SUSPENDED" and res.counts()["suspensions"] == 1
    assert job.sim.pull_calls == []                                                       # no AEIV "did it renew?" check
    jobs = await job.q("SELECT scheduled_at FROM organization_deletion_jobs WHERE org_id=:o", o=oid)
    assert [j["scheduled_at"] for j in jobs] == [end + D(days=7)]
    assert (await job.q("SELECT status FROM complimentary_grants WHERE id=:g", g=gid))[0]["status"] == "active"  # history kept


async def test_a_live_grant_survives_aeiv_being_unreachable(job):
    oid = await job.org()
    await _grant_comp(job, oid)
    aeiv_client.set_transport(httpx.MockTransport(lambda r: (_ for _ in ()).throw(httpx.ConnectError("down"))))
    res = await scheduler.tick(datetime.now(timezone.utc) + D(days=30))
    assert await status(job, oid) == "ACTIVE" and res.errors == 0 and res.complimentary_protected == 1


# ── idempotency, locking, failure handling ───────────────────────────────────

async def test_repeating_a_run_changes_and_duplicates_nothing(job, monkeypatch):
    t0 = datetime.now(timezone.utc) - D(days=10)
    oid = await job.org()
    await _principal(job, oid, admin=True)                                # someone to notify
    await facts(job, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    comp = await job.org()
    await _grant_comp(job, comp)
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)         # flags are tested separately
    assert await billing_sync.run() == 0
    first = (await counts(job, oid), await counts(job, comp), await job.sub(oid), await job.sub(comp))
    assert await status(job, oid) == "SUSPENDED" and first[0]["deletion_jobs"] == 1 and first[0]["transitions"] == 1
    assert first[0]["ledger"] >= 1
    for _ in range(3):
        assert await billing_sync.run() == 0
    again = (await counts(job, oid), await counts(job, comp), await job.sub(oid), await job.sub(comp))
    assert again[0] == first[0] and again[1] == first[1]                 # no duplicate audit / notices / deletion rows
    for a, b in ((first[2], again[2]), (first[3], again[3])):            # no expiry or seat drift
        assert (a["current_period_end"], a["member_limit"], a["subscription_status"]) == \
               (b["current_period_end"], b["member_limit"], b["subscription_status"])
    runs = await job.q("SELECT status, stats FROM billing_sync_runs ORDER BY started_at")
    assert [r["status"] for r in runs] == ["ok"] * 4
    assert runs[0]["stats"]["suspensions"] == 1 and runs[0]["stats"]["complimentary_protected"] == 1
    assert runs[1]["stats"]["updated"] == 0 and runs[0]["stats"]["aeiv"] == "ok"


async def test_a_second_concurrent_run_is_refused_by_the_database_lock(job, monkeypatch):
    called = []

    async def tick(*a, **k):
        called.append(1)
        await asyncio.sleep(0.6)                                          # hold the lock so the racers overlap
        return scheduler.TickResult()

    monkeypatch.setattr(scheduler, "tick", tick)
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)
    results = await asyncio.gather(*[billing_sync.run() for _ in range(4)])
    assert results == [0, 0, 0, 0] and len(called) == 1                  # exactly one ran the tick
    assert len(await job.q("SELECT 1 FROM billing_sync_runs")) == 1
    await billing_sync.run()                                             # the lock is free again afterwards
    assert len(called) == 2


async def test_a_database_failure_rolls_the_whole_organization_back_and_the_rest_continue(job, monkeypatch):
    t0 = U(2026, 11, 1, 9)
    bad, good = await job.org(), await job.org()
    for o in (bad, good):
        await facts(job, o, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    real = lifecycle._notify_transition

    async def boom(conn, org_id, *a, **k):
        if org_id == bad:
            raise RuntimeError("simulated failure after the status was written")
        return await real(conn, org_id, *a, **k)

    monkeypatch.setattr(lifecycle, "_notify_transition", boom)
    res = await scheduler.tick(t0 + D(days=10))
    assert res.errors == 1
    assert await status(job, bad) == "TRIAL_ACTIVE"                       # status, transition, deletion job: all undone
    assert (await counts(job, bad)) == {"transitions": 0, "ledger": 0, "deletion_jobs": 0, "notices": 0}
    assert await status(job, good) == "SUSPENDED"                         # one bad org does not stop the rest
    monkeypatch.setattr(lifecycle, "_notify_transition", real)
    assert (await scheduler.tick(t0 + D(days=10, minutes=15))).errors == 0
    assert await status(job, bad) == "SUSPENDED"                          # the next run recovers it


async def test_a_failing_tick_is_recorded_and_exits_nonzero(job, monkeypatch):
    async def tick(*a, **k):
        raise RuntimeError("tick exploded")

    monkeypatch.setattr(scheduler, "tick", tick)
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)
    assert await billing_sync.run() == 1
    row = (await job.q("SELECT status, error FROM billing_sync_runs"))[0]
    assert row["status"] == "failed" and "tick exploded" in row["error"]
    assert await billing_sync.check(45) == 1                              # a failed run is not "healthy"


async def test_without_aeiv_credentials_the_job_is_green_and_still_processes_expiries(job, monkeypatch):
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)
    oid = await job.org()
    t0 = datetime.now(timezone.utc) - D(days=10)
    await facts(job, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    assert await billing_sync.run() == 0
    assert await status(job, oid) == "SUSPENDED"                          # not held back: AEIV cannot know this org
    row = (await job.q("SELECT status, stats FROM billing_sync_runs"))[0]
    assert row["status"] == "ok" and row["stats"]["aeiv"] == "not_configured"


async def test_an_unreachable_configured_aeiv_degrades_the_run_but_the_tick_still_runs(job, monkeypatch):
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)
    oid = await job.org()
    t0 = datetime.now(timezone.utc) - D(days=10)
    await facts(job, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    aeiv_client.set_transport(httpx.MockTransport(lambda r: httpx.Response(503, json={"error": "down"})))
    assert await billing_sync.run() == 1                                  # unit goes red
    row = (await job.q("SELECT status, stats FROM billing_sync_runs"))[0]
    assert row["status"] == "degraded" and row["stats"]["aeiv"] == "unreachable"
    assert await status(job, oid) == "TRIAL_EXPIRED"                      # tick ran; suspension held back (AEIV configured but down)


async def test_a_crashed_run_is_marked_abandoned_by_the_next_one(job, monkeypatch):
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)
    await job.q("INSERT INTO billing_sync_runs (id, started_at) VALUES (gen_random_uuid(), now() - interval '2 hours') RETURNING 1")
    assert await billing_sync.run() == 0
    assert sorted(r["status"] for r in await job.q("SELECT status FROM billing_sync_runs")) == ["abandoned", "ok"]


# ── health check and suspension flags ────────────────────────────────────────

async def test_the_health_check_reports_the_last_completed_run(job, monkeypatch, capsys):
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)
    assert await billing_sync.check(45) == 1                              # never ran
    assert await billing_sync.run() == 0
    assert await billing_sync.check(45) == 0
    await job.q("UPDATE billing_sync_runs SET finished_at = now() - interval '2 hours' RETURNING 1")
    assert await billing_sync.check(45) == 1                              # stale: the timer stopped
    assert await billing_sync.check(180) == 0


async def test_the_job_publishes_suspension_flags_and_a_renewal_clears_them(job, monkeypatch):
    r = aioredis.from_url(REDIS_URL, decode_responses=True, socket_timeout=1, socket_connect_timeout=1)
    await r.flushdb()
    try:
        monkeypatch.setattr(authz_publish, "publisher", authz_publish.AuthzPublisher(r))
        monkeypatch.setattr(billing_sync, "authz_publisher", authz_publish.publisher)
        oid, keep = await job.org(), await job.org()
        t0 = datetime.now(timezone.utc) - D(days=10)
        await facts(job, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
        await _grant_comp(job, keep)
        assert await billing_sync.run() == 0
        assert await r.get(f"orgsusp:{oid}") == "1" and await r.get(f"orgsusp:{keep}") is None
        now = datetime.now(timezone.utc)
        snap = job.sim.snapshot(oid, qty=9, start=now, end=now + D(days=30))
        assert (await job.post(job.sim.event("subscription.activated", snap))).status_code == 200
        assert await billing_sync.run() == 0
        assert await r.get(f"orgsusp:{oid}") is None                      # restored
        assert (await job.q("SELECT status FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1"))[0]["status"] == "ok"
    finally:
        await r.flushdb()
        await r.aclose()
