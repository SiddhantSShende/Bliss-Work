"""The approved BlissWork subscription lifecycle, end to end against a REAL Postgres (+ real Redis for the flags).

Purchase -> three-day reminder -> expiry (7-day grace starts, access for the first 2 days) -> suspension (days 3-7) ->
permanent deletion at the end of day 7, with payment recovery at any point before that cancelling the deletion.

Every clock is FROZEN: events and jobs take an explicit `now`, so nothing waits for real days.
Boundaries asserted here (BLISSWORK_SUBSCRIPTION_LIFECYCLE_SPEC.md section 4), with E = the stored expiry:
    now <  E          paid access                       (RENEWAL_DUE from E-3d: the reminder)
    E <= now < E+48h  grace, access still on            (PAYMENT_PENDING / CANCELLED)
    E+48h <= now      suspended, no access              (SUSPENDED; DELETION_PENDING from E+6d)
    now >= E+7d       deletion eligible (job re-checks everything first)
Proves BlissWork's half only: the AEIV side is the in-repo simulator."""
from __future__ import annotations

import asyncio
import json
import os
from datetime import datetime, timedelta, timezone
from types import SimpleNamespace

import httpx
import pytest
import pytest_asyncio
from fastapi import HTTPException
from redis import asyncio as aioredis
from sqlalchemy import text

from app import authz_publish, service
from app.billing import aeiv_client, aeiv_deletion_notice, backup_verification, deletion, entitlement, events, scheduler
from app.billing.snapshot_rules import add_interval
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixture: real Postgres + signed webhook + simulator)
from tests.integration.test_billing_notices import add_user, kinds, notices, org_with_admins, paid

pytestmark = pytest.mark.integration
D = timedelta
U = lambda *a: datetime(*a, tzinfo=timezone.utc)  # noqa: E731
T0 = U(2026, 6, 1, 12)
E = add_interval(T0, "monthly")                      # 2026-07-01 12:00 UTC: the stored expiry of a purchase made at T0
REDIS_URL = os.environ.get("AUTHZ_TEST_REDIS_URL", "redis://127.0.0.1:55445/0")


@pytest.fixture(autouse=True)
def _wiring(monkeypatch, env):  # noqa: F811
    async def fake_dto(conn, uid, **k):
        return SimpleNamespace(email=f"{str(uid)[:8]}@acme.test")

    monkeypatch.setattr(service, "user_dto", fake_dto)
    monkeypatch.setattr(deletion, "engine", env.engine)
    monkeypatch.setattr(aeiv_deletion_notice, "engine", env.engine)
    monkeypatch.setattr(authz_publish, "engine", env.engine)


class GoodBackup:
    """TEST DOUBLE ONLY (never importable from app/): a verifier that vouches for a backup taken 'now'. Production has no such thing:
    the default verifier refuses everything (test_deletion_safety.py proves that)."""

    def __init__(self):
        self.verified, self.revalidated = 0, 0

    async def verify(self, org_id, *, suspended_at, now):
        self.verified += 1
        return backup_verification.BackupEvidence(org_id=org_id, backup_id="test-backup", source="test-double", scope="full_cluster",
                                                  completed_at=now, verified_at=now, artifacts=9, manifest_sha256="0" * 64)

    async def revalidate(self, evidence, *, now):
        self.revalidated += 1


GOOD = GoodBackup()


async def run_deletion(now, **kw):
    kw.setdefault("verifier", GOOD)
    return await deletion.run(now, **kw)


def pay(ref, amount=3540):
    return {"reference": ref, "amount_minor": amount, "currency": "USD"}


def snap(env_, oid, version, start, *, qty=10, plan="monthly", ref=None, sub="sub_A", **kw):
    kw.setdefault("payment", pay(ref or "pay_" + sub.replace("_", "") + str(version)))
    return env_.sim.snapshot(oid, sub=sub, version=version, qty=qty, plan=plan, start=start, end=add_interval(start, plan), **kw)


async def apply(env_, envelope, now):
    async with env_.engine.begin() as c:
        await service.set_bypass_rls(c)
        await events.store_event(c, envelope)
    return await events.process_event(envelope["id"], now)


async def buy(env_, oid, now=T0, *, qty=10, plan="monthly", sub="sub_A"):
    out = await apply(env_, env_.sim.event("subscription.activated", snap(env_, oid, 1, now, qty=qty, plan=plan, sub=sub)), now)
    assert out.status == "processed", out
    return out


async def renew(env_, oid, now, *, start=E, version=2, qty=10, ref=None, etype="subscription.renewed"):
    return await apply(env_, env_.sim.event(etype, snap(env_, oid, version, start, qty=qty, ref=ref or f"pay_RENEW{version}")), now)


async def tick(now):
    r = await scheduler.tick(now)
    assert r.errors == 0, r
    return r


async def ent(env_, oid, now):
    async with env_.engine.begin() as c:
        await service.set_bypass_rls(c)
        return await entitlement.get_entitlement(c, oid, now)


async def job(env_, oid):
    rows = await env_.q("SELECT status, scheduled_at, attempts, last_error, steps FROM organization_deletion_jobs WHERE org_id=:o ORDER BY created_at", o=oid)
    return rows[-1] if rows else None


async def org_row(env_, oid):
    return (await env_.q("SELECT deleted_at, name FROM orgs WHERE id=:o", o=oid))[0]


async def sub_row(env_, oid):
    return await env_.sub(oid)


# ── Stage 1: initial purchase ──────────────────────────────────────────────────────────────────────────────────────

@pytest.mark.parametrize("plan,start,expiry,seats", [
    ("monthly", U(2026, 6, 1, 12), U(2026, 7, 1, 12), 12),
    ("monthly", U(2026, 1, 31, 8), U(2026, 2, 28, 8), 3),
    ("annual", U(2026, 6, 1, 12), U(2027, 6, 1, 12), 40),
])
async def test_stage1_a_verified_purchase_stores_the_seats_and_the_expiry_blissworks_calculates(env, plan, start, expiry, seats):  # noqa: F811
    oid = await env.org()
    await buy(env, oid, start, qty=seats, plan=plan)
    s = await env.sub(oid)
    assert (s["plan_type"], s["member_limit"], s["current_period_start"], s["current_period_end"]) == (plan, seats, start, expiry)
    assert s["aeiv_subscription_id"] == "sub_A" and s["payment_verified_subscription_id"] == "sub_A" and s["last_event_version"] == 1
    assert s["last_payment_reference"] == "pay_subA1"
    assert (await ent(env, oid, start)).access and (await ent(env, oid, start)).paid


async def test_stage1_aeivs_period_end_must_agree_with_the_calculated_expiry(env):  # noqa: F811
    oid = await env.org()
    bad = env.sim.snapshot(oid, version=1, start=T0, end=T0 + D(days=35), payment=pay("pay_X1"))   # 5 days off the calendar month
    out = await apply(env, env.sim.event("subscription.activated", bad), T0)
    assert out.status == "conflict"
    assert (await env.sub(oid))["aeiv_subscription_id"] is None


async def test_stage1_a_duplicate_activation_changes_nothing(env):  # noqa: F811
    oid = await env.org()
    ev = env.sim.event("subscription.activated", snap(env, oid, 1, T0))
    await apply(env, ev, T0)
    before = await env.sub(oid)
    again = await apply(env, ev, T0 + D(days=1))
    assert again.status == "processed" and await env.sub(oid) == before
    dup = env.sim.event("subscription.activated", snap(env, oid, 1, T0))           # same facts, a new event id
    assert (await apply(env, dup, T0 + D(days=1))).status == "stale"
    assert await env.sub(oid) == before


async def test_stage1_an_activation_for_the_wrong_organisation_applies_to_nobody_else(env):  # noqa: F811
    a, b = await env.org(), await env.org()
    await buy(env, a)
    stolen = env.sim.event("subscription.activated", snap(env, b, 1, T0, ref="pay_STEAL"))   # same sub_A, organisation B
    assert (await apply(env, stolen, T0)).status == "conflict"
    s = await env.sub(b)
    assert s["aeiv_subscription_id"] is None and s["member_limit"] == 9


# ── Stage 2: the three-day reminder ────────────────────────────────────────────────────────────────────────────────

async def reminders(env_, oid):
    return [p for p in await notices(env_, oid) if p["kind"] == "RENEWAL_REMINDER"]


async def test_stage2_the_reminder_goes_out_exactly_three_days_before_expiry_once(env):  # noqa: F811
    oid, admins = await org_with_admins(env, admins=2)
    await buy(env, oid)
    await tick(E - D(days=3, minutes=1))
    assert await reminders(env, oid) == []                                        # not yet
    await tick(E - D(days=3))
    got = await reminders(env, oid)
    assert len(got) == 2 and {p["recipientUserId"] for p in got} == set(admins)    # every administrator, once each
    assert got[0]["periodEnd"].startswith("2026-07-01T12:00:00")                   # names the expiry date
    for t in (E - D(days=2), E - D(hours=1), E - D(days=3)):                       # repeated and delayed runs
        await tick(t)
    assert len(await reminders(env, oid)) == 2
    assert len(await env.q("SELECT 1 FROM billing_notifications WHERE kind='RENEWAL_REMINDER' AND org_id=:o", o=oid)) == 1


async def test_stage2_a_delayed_scheduler_never_sends_an_obsolete_reminder_after_expiry(env):  # noqa: F811
    oid, _ = await org_with_admins(env)
    await buy(env, oid)
    await tick(E + D(minutes=1))
    assert await reminders(env, oid) == []


async def test_stage2_a_renewal_before_the_reminder_prevents_it_and_rearms_it_for_the_new_expiry(env):  # noqa: F811
    oid, _ = await org_with_admins(env, admins=1)
    await buy(env, oid)
    assert (await renew(env, oid, E - D(days=5))).status == "processed"           # renewed early
    e2 = add_interval(E, "monthly")
    assert (await env.sub(oid))["current_period_end"] == e2
    await tick(E - D(days=3))                                                      # the OLD expiry's reminder moment
    assert await reminders(env, oid) == []
    await tick(e2 - D(days=3))                                                     # the NEW expiry's
    got = await reminders(env, oid)
    assert len(got) == 1 and got[0]["periodEnd"].startswith(e2.strftime("%Y-%m-%dT%H:%M"))


async def test_stage2_a_changed_expiry_reschedules_the_reminder(env):  # noqa: F811
    oid, _ = await org_with_admins(env, admins=1)
    await buy(env, oid)
    await tick(E - D(days=3))
    assert len(await reminders(env, oid)) == 1
    async with env.engine.begin() as c:                                           # the stored expiry moves (e.g. corrected)
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET current_period_end=:e WHERE org_id=:o"), {"e": E + D(days=10), "o": oid})
    await tick(E + D(days=7))
    assert len(await reminders(env, oid)) == 2


# ── Stage 3 + 4: expiry, the 7-day grace period, suspension after two days ─────────────────────────────────────────

async def test_stages3_4_expiry_starts_grace_two_days_of_access_then_suspension_with_the_data_intact(env):  # noqa: F811
    oid, _ = await org_with_admins(env, admins=1, members=2)
    await buy(env, oid)
    await tick(E - D(seconds=1))
    assert (await env.sub(oid))["subscription_status"] == "RENEWAL_DUE" and (await ent(env, oid, E - D(seconds=1))).access
    await tick(E)                                                                  # the stored expiry: grace begins
    s = await env.sub(oid)
    assert s["subscription_status"] == "PAYMENT_PENDING" and (await ent(env, oid, E)).access
    assert s["current_period_end"] == E and s["suspend_at"] == E + D(hours=48) and s["delete_at"] == E + D(days=7)
    await tick(E + D(hours=48) - D(seconds=1))
    assert (await ent(env, oid, E + D(hours=48) - D(seconds=1))).access            # last second of day 2
    await tick(E + D(hours=48))                                                    # day 3 begins
    s = await env.sub(oid)
    assert s["subscription_status"] == "SUSPENDED" and not (await ent(env, oid, E + D(hours=48))).access
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        with pytest.raises(HTTPException) as boom:
            await entitlement.reserve_seat(c, oid, now=E + D(days=3))
    assert boom.value.status_code == 403
    # everything is preserved while suspended
    assert (await org_row(env, oid))["deleted_at"] is None and s["aeiv_subscription_id"] == "sub_A" and s["member_limit"] == 10
    assert (await env.q("SELECT count(*) AS n FROM users WHERE org_id=:o", o=oid))[0]["n"] == 3
    assert len(await env.q("SELECT 1 FROM subscription_payments WHERE org_id=:o", o=oid)) == 1
    j = await job(env, oid)
    assert j["status"] == "scheduled" and j["scheduled_at"] == E + D(days=7)       # deletion only SCHEDULED, for the end of day 7
    await tick(E + D(days=6))
    assert (await env.sub(oid))["subscription_status"] == "DELETION_PENDING" and not (await ent(env, oid, E + D(days=6))).access
    assert "SUSPENDED" in kinds(await notices(env, oid))


# ── Stage 5: permanent deletion ────────────────────────────────────────────────────────────────────────────────────

async def suspended_org(env_, admins=1, sub="sub_A"):
    oid, _ = await org_with_admins(env_, admins=admins)
    await buy(env_, oid, sub=sub)
    await tick(E + D(days=3))
    await tick(E + D(days=6))
    return oid


async def test_stage5_nothing_is_deleted_before_day_seven_and_a_dry_run_deletes_nothing_ever(env):  # noqa: F811
    oid = await suspended_org(env)
    assert (await run_deletion(E + D(days=7) - D(seconds=1), execute=True)).outcomes == {}          # not due: not even looked at
    dry = await run_deletion(E + D(days=7))                                                          # default is a dry run
    assert dry.outcomes[oid] == deletion.WOULD_DELETE
    assert (await org_row(env, oid))["deleted_at"] is None and (await job(env, oid))["status"] == "scheduled"


async def test_stage5_at_the_end_of_day_seven_only_that_organisation_is_deleted_once(env):  # noqa: F811
    victim = await suspended_org(env)
    other, _ = await org_with_admins(env, admins=1)
    await buy(env, other, sub="sub_B")
    other_before = await env.sub(other)
    other_users = (await env.q("SELECT count(*) AS n FROM users WHERE org_id=:o", o=other))[0]["n"]
    res = await run_deletion(E + D(days=7), execute=True)
    assert res.outcomes == {victim: deletion.DELETED}
    r = await org_row(env, victim)
    assert r["deleted_at"] is not None and r["name"] == "(deleted)"
    assert (await env.q("SELECT 1 FROM deleted_orgs WHERE org_id=:o", o=victim)) != []             # tombstone
    assert (await env.q("SELECT count(*) AS n FROM users WHERE org_id=:o", o=victim))[0]["n"] == 0
    assert (await env.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='org.deleted' AND payload->>'orgId'=:o", o=victim))[0]["n"] == 1
    s = await env.sub(victim)
    assert s["subscription_status"] == "DELETED" and s["aeiv_subscription_id"] == "sub_A"          # the subscription history stays
    j = await job(env, victim)
    steps = json.loads(j["steps"]) if isinstance(j["steps"], str) else j["steps"]
    assert j["status"] == "completed" and steps["purged"] is True
    assert [t["to_status"] for t in await env.q("SELECT to_status FROM subscription_transitions WHERE org_id=:o AND trigger='billing_deletion'", o=victim)] == ["DELETED"]
    # the other organisation is exactly as it was
    assert (await org_row(env, other))["deleted_at"] is None and await env.sub(other) == other_before
    assert (await env.q("SELECT count(*) AS n FROM users WHERE org_id=:o", o=other))[0]["n"] == other_users
    # a second run (duplicate job execution) repeats nothing
    assert (await run_deletion(E + D(days=8), execute=True)).outcomes == {}
    assert (await env.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='org.deleted' AND payload->>'orgId'=:o", o=victim))[0]["n"] == 1


async def test_stage5_a_stale_job_never_deletes_a_renewed_organisation(env):  # noqa: F811
    oid = await suspended_org(env)
    # the organisation was renewed, but the old job row is still queued (e.g. a crash between the two steps)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET current_period_end=:e WHERE org_id=:o"), {"e": E + D(days=40), "o": oid})
    assert (await job(env, oid))["status"] == "scheduled"
    res = await run_deletion(E + D(days=7), execute=True)
    assert res.outcomes[oid].startswith(deletion.CANCELLED)
    assert (await org_row(env, oid))["deleted_at"] is None and (await job(env, oid))["status"] == "cancelled"


async def test_stage5_the_job_is_re_aimed_if_the_dates_moved_and_never_deletes_early(env):  # noqa: F811
    oid = await suspended_org(env)
    async with env.engine.begin() as c:                                    # the expiry moved 3 days LATER: not yet due at the old time
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET current_period_end=:e WHERE org_id=:o"), {"e": E + D(days=3), "o": oid})
    assert (await run_deletion(E + D(days=7), execute=True)).outcomes[oid].startswith(deletion.RESCHEDULED)
    assert (await org_row(env, oid))["deleted_at"] is None


async def test_stage5_a_trial_only_organisation_is_not_deleted_by_this_lifecycle(env):  # noqa: F811
    oid = await env.org()
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET trial_ends_at=:t WHERE org_id=:o"), {"t": T0, "o": oid})
    await tick(T0 + D(days=6))
    assert (await job(env, oid)) is not None
    res = await run_deletion(T0 + D(days=8), execute=True)
    assert res.outcomes[oid].startswith(deletion.SKIPPED) and (await org_row(env, oid))["deleted_at"] is None


async def test_stage5_an_unapplied_aeiv_event_holds_the_deletion_back(env):  # noqa: F811
    oid = await suspended_org(env)
    ev = env.sim.event("subscription.renewed", snap(env, oid, 2, E, ref="pay_LATE1"))
    async with env.engine.begin() as c:                                    # a renewal is sitting in the inbox, not yet applied
        await service.set_bypass_rls(c)
        await events.store_event(c, ev)
    env.sim.subs.pop(oid)                                                  # (and AEIV has nothing newer to pull)
    assert (await run_deletion(E + D(days=7), execute=True)).outcomes[oid].startswith(deletion.BLOCKED)
    assert (await org_row(env, oid))["deleted_at"] is None
    assert (await events.process_event(ev["id"], E + D(days=7) - D(hours=1))).status == "processed"   # applied: recovered
    assert (await ent(env, oid, E + D(days=7) - D(hours=1))).access


async def test_stage5_when_aeiv_cannot_be_asked_the_deletion_is_held_back_never_done_blind(env):  # noqa: F811
    oid = await suspended_org(env)
    aeiv_client.set_transport(httpx.MockTransport(lambda req: httpx.Response(503)))
    assert (await run_deletion(E + D(days=7), execute=True)).outcomes[oid].startswith(deletion.BLOCKED)
    assert (await org_row(env, oid))["deleted_at"] is None


async def test_stage5_a_renewal_that_slipped_past_us_is_pulled_first_and_ends_the_deletion(env):  # noqa: F811
    oid = await suspended_org(env)
    env.sim.event("subscription.renewed", snap(env, oid, 2, E, ref="pay_SLIPPED"))   # AEIV has it; BlissWork never got the webhook
    res = await run_deletion(E + D(days=7), execute=True)
    assert res.outcomes[oid].split(":")[0] in (deletion.CANCELLED, deletion.SKIPPED)      # the pulled renewal already cancelled the job
    assert (await org_row(env, oid))["deleted_at"] is None and (await env.sub(oid))["last_payment_reference"] == "pay_SLIPPED"
    assert (await job(env, oid))["status"] == "cancelled"


async def test_stage5_a_failed_deletion_rolls_back_is_alertable_and_is_retried_safely(env, monkeypatch):  # noqa: F811
    from app.jobs import purge_orgs

    oid = await suspended_org(env)
    real, state = purge_orgs.purge_one, {"fail": True}

    async def flaky(conn, org_id, slug, by):
        if state["fail"]:
            await conn.execute(text("DELETE FROM org_keys WHERE org_id=:o"), {"o": org_id})   # partial work, then a crash
            raise RuntimeError("boom")
        return await real(conn, org_id, slug, by)

    monkeypatch.setattr(purge_orgs, "purge_one", flaky)
    res = await run_deletion(E + D(days=7), execute=True)
    assert res.outcomes[oid].startswith(deletion.FAILED) and res.failed == 1
    j = await job(env, oid)
    assert j["status"] == "failed" and j["attempts"] == 1 and "RuntimeError" in j["last_error"]
    assert (await org_row(env, oid))["deleted_at"] is None                                         # nothing half-done survived
    assert (await env.sub(oid))["subscription_status"] == "DELETION_PENDING"
    state["fail"] = False                                                                           # the next run retries
    assert (await run_deletion(E + D(days=7, hours=1), execute=True)).outcomes[oid] == deletion.DELETED
    assert (await job(env, oid))["status"] == "completed" and (await org_row(env, oid))["deleted_at"] is not None


# ── Payment recovery ───────────────────────────────────────────────────────────────────────────────────────────────

@pytest.mark.parametrize("label,when,had_access", [
    ("grace day 1", E + D(days=1), True),
    ("grace day 2 (last second)", E + D(days=2) - D(seconds=1), True),
    ("grace day 3 after suspension", E + D(days=3), False),
    ("grace day 7, before the deadline", E + D(days=7) - D(minutes=1), False),
    ("exactly at the deadline, deletion not yet run", E + D(days=7), False),
])
async def test_recovery_a_verified_payment_restores_the_existing_organisation_and_cancels_the_deletion(env, label, when, had_access):  # noqa: F811
    oid, _ = await org_with_admins(env, admins=1)
    await buy(env, oid)
    await tick(when)
    assert (await ent(env, oid, when)).access is had_access, label
    orgs_before = (await env.q("SELECT count(*) AS n FROM orgs"))[0]["n"]
    out = await renew(env, oid, when, qty=15, ref="pay_RECOVERED")
    assert out.status == "processed", out
    s = await env.sub(oid)
    e2 = add_interval(E, "monthly")
    assert (s["subscription_status"], s["member_limit"], s["current_period_end"], s["last_payment_reference"]) == ("ACTIVE", 15, e2, "pay_RECOVERED")
    assert (s["current_period_start"], s["last_event_version"]) == (E, 2)
    e_ = await ent(env, oid, when)
    assert e_.access and e_.status.value in ("ACTIVE", "RENEWAL_DUE") and e_.member_limit == 15       # access restored immediately
    j = await job(env, oid)
    assert j is None or j["status"] == "cancelled"                                                    # the pending deletion is cancelled
    assert (await env.q("SELECT count(*) AS n FROM orgs"))[0]["n"] == orgs_before                      # the SAME organisation, no new one
    assert (await org_row(env, oid))["deleted_at"] is None
    assert [p["payment_reference"] for p in await env.q("SELECT payment_reference FROM subscription_payments WHERE org_id=:o ORDER BY id", o=oid)] == ["pay_subA1", "pay_RECOVERED"]
    assert "payment_recovery" in [t["trigger"] for t in await env.q("SELECT trigger FROM subscription_transitions WHERE org_id=:o", o=oid)]
    # the old deletion job, if it were run anyway, finds nothing pending and deletes nothing
    assert (await run_deletion(E + D(days=8), execute=True)).outcomes == {}
    assert (await org_row(env, oid))["deleted_at"] is None


async def test_recovery_after_the_deletion_has_run_cannot_resurrect_the_organisation(env):  # noqa: F811
    oid = await suspended_org(env)
    assert (await run_deletion(E + D(days=7), execute=True)).outcomes[oid] == deletion.DELETED
    ev = env.sim.event("subscription.renewed", snap(env, oid, 2, E, ref="pay_TOOLATE"))
    out = await apply(env, ev, E + D(days=7, minutes=1))
    assert out.status == "orphaned"                                                                  # recorded for a person, nothing applied
    assert (await org_row(env, oid))["deleted_at"] is not None and len(await env.q("SELECT 1 FROM subscription_payments WHERE org_id=:o", o=oid)) == 1


async def test_race_a_payment_holding_the_row_lock_wins_over_a_deletion_that_started_first(env):  # noqa: F811
    """Deterministic: the payment transaction holds the subscription row lock when the deletion run starts. The run must
    wait for it, then see the renewed state and cancel; the organisation survives."""
    oid = await suspended_org(env)
    now = E + D(days=7)
    orig = env.sim.subs[oid]
    ev = env.sim.event("subscription.renewed", snap(env, oid, 2, E, ref="pay_RACE"))
    env.sim.subs[oid] = orig                                                    # AEIV still "answers" v1: no pull applies the renewal; isolates the row-lock arbitration
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await events.store_event(c, ev)
    holder = await env.engine.connect()
    tx = await holder.begin()
    await service.set_bypass_rls(holder)
    await entitlement.lock_row(holder, oid, now)                                # the payment path takes this lock first
    deleter = asyncio.create_task(run_deletion(now, execute=True))
    await asyncio.sleep(0.8)
    assert not deleter.done()                                                   # the deletion is blocked on the row lock
    out = await events._apply(holder, ev["id"], now)                            # the payment is applied INSIDE the lock holder's transaction
    assert out.status == "processed"
    await tx.commit()
    await holder.close()
    res = await deleter
    assert res.outcomes[oid].split(":")[0] in (deletion.CANCELLED, deletion.SKIPPED)
    assert (await org_row(env, oid))["deleted_at"] is None
    s = await env.sub(oid)
    assert s["subscription_status"] == "ACTIVE" and s["last_payment_reference"] == "pay_RACE" and (await ent(env, oid, now)).access


async def test_race_many_concurrent_payment_and_deletion_pairs_never_corrupt_state(env):  # noqa: F811
    orgs = [await suspended_org(env, sub=f"sub_C{i}") for i in range(6)]
    now = E + D(days=7)
    origs = {o: env.sim.subs[o] for o in orgs}
    evs = {o: env.sim.event("subscription.renewed", snap(env, o, 2, E, ref=f"pay_C{i}", sub=f"sub_C{i}")) for i, o in enumerate(orgs)}
    env.sim.subs.update(origs)
    await asyncio.gather(run_deletion(now, execute=True), *[apply(env, evs[o], now) for o in orgs])
    await run_deletion(now + D(minutes=5), execute=True)
    wins = {"paid": 0, "deleted": 0}
    for o in orgs:
        org, s = await org_row(env, o), await env.sub(o)
        if org["deleted_at"] is None:
            wins["paid"] += 1
            assert s["subscription_status"] == "ACTIVE" and s["last_payment_reference"].startswith("pay_C") and (await ent(env, o, now)).access
            assert (await job(env, o))["status"] == "cancelled"
        else:
            wins["deleted"] += 1
            assert s["subscription_status"] == "DELETED"
            assert (await env.q("SELECT processing_status AS p FROM billing_events WHERE event_id=:i", i=evs[o]["id"]))[0]["p"] in ("orphaned", "processed")
    assert wins["paid"] + wins["deleted"] == 6


# ── AEIV deletion cannot bypass the lifecycle ──────────────────────────────────────────────────────────────────────

async def test_an_aeiv_deletion_neither_deletes_nor_suspends_nor_schedules_anything(env):  # noqa: F811
    oid, _ = await org_with_admins(env, admins=1)
    await buy(env, oid)
    d = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_A", "version": 2})
    assert (await apply(env, d, T0 + D(days=1))).status == "processed"
    s = await env.sub(oid)
    assert (s["aeiv_status"], s["current_period_end"], s["subscription_status"]) == ("deleted", E, "ACTIVE")
    assert await job(env, oid) is None and (await org_row(env, oid))["deleted_at"] is None
    assert (await ent(env, oid, E - D(days=1))).access                                         # still inside the paid period
    # the run on the deletion date finds nothing to do; the lifecycle follows BlissWork's own dates
    assert (await run_deletion(E + D(days=30), execute=True)).outcomes == {}
    await tick(E + D(days=3))
    assert not (await ent(env, oid, E + D(days=3))).access and (await job(env, oid))["scheduled_at"] == E + D(days=7)
    assert (await org_row(env, oid))["deleted_at"] is None


# ── payment and entitlement security ───────────────────────────────────────────────────────────────────────────────

async def test_security_seats_never_rise_from_a_plain_snapshot_or_a_bare_new_payment_reference(env):  # noqa: F811
    oid = await env.org()
    await buy(env, oid, qty=10)
    free = env.sim.event("subscription.updated", snap(env, oid, 2, T0, qty=50, payment=None))
    assert (await apply(env, free, T0 + D(days=1))).status == "conflict"
    assert (await env.sub(oid))["member_limit"] == 10
    reused = env.sim.event("subscription.updated", snap(env, oid, 3, T0, qty=50, ref="pay_subA1"))       # the first purchase's payment again
    assert (await apply(env, reused, T0 + D(days=1))).status == "conflict" and (await env.sub(oid))["member_limit"] == 10
    # a NEW payment reference alone no longer buys seats (the payment-reference-only path was removed): only a correlated seat purchase
    # (`change_payment`, tests/integration/test_aeiv_seat_purchase.py) or a renewal that extends the period can raise capacity
    paid_ev = env.sim.event("subscription.updated", snap(env, oid, 4, T0, qty=50, ref="pay_EXTRASEATS"))
    assert (await apply(env, paid_ev, T0 + D(days=1))).status == "conflict" and (await env.sub(oid))["member_limit"] == 10
    down = env.sim.event("subscription.updated", snap(env, oid, 5, T0, qty=5, payment=None))              # shrinking needs no payment
    assert (await apply(env, down, T0 + D(days=1))).status == "processed" and (await env.sub(oid))["member_limit"] == 5


async def test_security_a_reused_payment_reference_cannot_renew_twice(env):  # noqa: F811
    oid = await env.org()
    await buy(env, oid)
    assert (await renew(env, oid, E, version=2, ref="pay_ONCE")).status == "processed"
    e2 = (await env.sub(oid))["current_period_end"]
    again = await renew(env, oid, e2, start=e2, version=3, ref="pay_ONCE")                                 # the same payment, a month later
    assert again.status == "conflict" and (await env.sub(oid))["current_period_end"] == e2


async def test_security_a_complimentary_grant_is_never_created_or_overwritten_by_an_aeiv_snapshot(env):  # noqa: F811
    from app.billing import complimentary

    oid, _ = await org_with_admins(env, admins=1)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await complimentary.grant(c, org_id=oid, plan_type="annual", seats=25, granted_by="owner@platform", reason="partner programme", now=T0)
    before = await env.sub(oid)
    ev = env.sim.event("subscription.activated", snap(env, oid, 1, T0))
    assert (await apply(env, ev, T0 + D(days=1))).status == "conflict"
    assert await env.sub(oid) == before and before["complimentary_grant_id"] is not None


# ── access control paths ───────────────────────────────────────────────────────────────────────────────────────────

@pytest_asyncio.fixture
async def rds(env):  # noqa: F811
    r = aioredis.from_url(REDIS_URL, decode_responses=True, socket_timeout=1, socket_connect_timeout=1)
    await r.flushdb()
    yield r
    await r.flushdb()
    await r.aclose()


async def test_access_suspension_follows_the_clock_not_the_job_and_recovery_clears_every_cached_flag(env, rds):  # noqa: F811
    """Real clock here: the publisher and the login guard read it. The organisation's grace window ran out three days ago
    and NO lifecycle job has run, yet every path already refuses it; a verified payment lifts all of them at once."""
    real_now = datetime.now(timezone.utc)
    oid, _ = await org_with_admins(env, admins=1)
    member = await add_user(env, oid, "member")
    end = real_now - D(days=3)
    await paid(env, oid, end)                                                  # stored status stays ACTIVE: the job never ran
    assert (await env.sub(oid))["subscription_status"] in ("TRIAL_ACTIVE", "ACTIVE")
    pub = authz_publish.AuthzPublisher(rds)
    await pub.sync_org_suspensions()
    assert await rds.get(f"orgsusp:{oid}") == "1"                              # the Redis flag (ws-gateway + every guard) says suspended
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        assert await service.org_subscription_blocks(c, member) is True        # no new session for a member
        with pytest.raises(HTTPException):
            await entitlement.reserve_seat(c, oid)                             # no seat reservation
    ent_now = await ent(env, oid, real_now)
    assert not ent_now.access and ent_now.status.value == "SUSPENDED"
    # payment recovery, applied now
    out = await apply(env, env.sim.event("subscription.renewed", snap(env, oid, 2, end, ref="pay_REVIVE")), real_now)
    assert out.status == "processed"
    flagged, cleared = await pub.sync_org_suspensions()
    assert await rds.get(f"orgsusp:{oid}") is None and cleared >= 1            # the stale flag is gone
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        assert await service.org_subscription_blocks(c, member) is False
        await entitlement.reserve_seat(c, oid)                                 # seats can be reserved again
    assert (await ent(env, oid, real_now)).access


async def test_access_the_internal_entitlement_answer_follows_the_clock_too(env, monkeypatch):  # noqa: F811
    from app.routes import internal

    real_now = datetime.now(timezone.utc)
    oid, _ = await org_with_admins(env, admins=1)
    await paid(env, oid, real_now - D(days=4))
    monkeypatch.setattr(internal, "engine", env.engine)
    monkeypatch.setattr(internal, "_INTERNAL_TOKEN", "t" * 40, raising=False)
    monkeypatch.setattr(internal, "internal_token_matches", lambda a, b: True)
    body = await internal.internal_org_entitlement(oid, x_internal_token="x")
    assert body["suspended"] is True
