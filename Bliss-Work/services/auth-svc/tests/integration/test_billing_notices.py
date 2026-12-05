"""Subscription notices to owners/admins: each exactly once, to the right people.

A notice is one `billing.notice` outbox row per recipient (email-worker and
notification-svc consume it). Exactly-once rests on the (org, kind, key) ledger
being written in the SAME transaction as the outbox rows."""
from __future__ import annotations

import uuid
from datetime import datetime, timedelta, timezone
from types import SimpleNamespace

import pytest
from sqlalchemy import text

from app import service
from app.billing import events, notify, scheduler
from app.config import settings
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixture)

pytestmark = pytest.mark.integration
U = lambda *a: datetime(*a, tzinfo=timezone.utc)  # noqa: E731
D = timedelta


@pytest.fixture(autouse=True)
def _emails(monkeypatch):
    async def fake_dto(conn, uid, **k):
        return SimpleNamespace(email=f"{str(uid)[:8]}@acme.test")

    monkeypatch.setattr(service, "user_dto", fake_dto)


async def add_user(env, oid, role="org_admin"):
    uid = str(uuid.uuid4())
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("INSERT INTO users (id, org_id, username, password_hash) VALUES (:i,:o,:u,'x')"),
                        {"i": uid, "o": oid, "u": f"u-{uid[:8]}"})
        rid = (await c.execute(text("SELECT id FROM roles WHERE name=:n"), {"n": role})).scalar()
        await c.execute(text("INSERT INTO user_roles (user_id, role_id, org_id) VALUES (:u,:r,:o)"), {"u": uid, "r": rid, "o": oid})
    return uid


async def org_with_admins(env, admins=2, members=1):
    oid = await env.org()
    ids = [await add_user(env, oid) for _ in range(admins)]
    for _ in range(members):
        await add_user(env, oid, "member")
    return oid, ids


async def notices(env, oid=None):
    rows = await env.q("SELECT payload FROM outbox WHERE payload->>'type'='billing.notice' ORDER BY created_at")
    out = [r["payload"] for r in rows]
    return [p for p in out if oid is None or p["orgId"] == oid]


def kinds(ns):
    return sorted({p["kind"] for p in ns})


async def facts(env, oid, **cols):
    if cols.get("aeiv_subscription_id") and "payment_verified_subscription_id" not in cols:
        cols = cols | {"payment_verified_subscription_id": cols["aeiv_subscription_id"]}  # a paid-for subscription
    sets = ", ".join(f"{k}=:{k}" for k in cols)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text(f"UPDATE organization_subscriptions SET {sets} WHERE org_id=:o"), cols | {"o": oid})


async def paid(env, oid, end, **kw):
    await facts(env, oid, aeiv_subscription_id="sub_A", aeiv_status="active", grants_access=True, plan_type="monthly",
                member_limit=10, current_period_start=end - D(days=30), current_period_end=end, last_event_version=1,
                trial_ends_at=U(2026, 11, 8), **kw)


async def test_trial_started_goes_to_owner_and_every_admin_but_not_members_and_only_once(env):
    oid, admins = await org_with_admins(env, admins=2, members=3)
    t0 = U(2026, 11, 12, 9)
    await facts(env, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(hours=1))
    await scheduler.tick(t0 + D(hours=2))               # repeated tick
    ns = await notices(env, oid)
    assert kinds(ns) == ["TRIAL_STARTED"] and sorted(p["recipientUserId"] for p in ns) == sorted(admins)
    assert all(p["recipientEmail"].endswith("@acme.test") and p["trialEndsAt"] for p in ns)


async def test_final_day_reminder_once_in_the_last_24_hours(env):
    oid, _ = await org_with_admins(env, admins=1)
    t0 = U(2026, 11, 12, 9)
    await facts(env, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(days=5))
    assert "TRIAL_FINAL_DAY" not in kinds(await notices(env, oid))
    await scheduler.tick(t0 + D(days=6, hours=2))
    await scheduler.tick(t0 + D(days=6, hours=20))
    assert [p["kind"] for p in await notices(env, oid)].count("TRIAL_FINAL_DAY") == 1


async def test_worked_example_sends_each_notice_once_in_order(env):
    oid, _ = await org_with_admins(env, admins=1)
    await paid(env, oid, U(2026, 12, 1))
    for when in [U(2026, 11, 28), U(2026, 11, 28, 6), U(2026, 12, 1), U(2026, 12, 1, 6), U(2026, 12, 3), U(2026, 12, 3, 6),
                 U(2026, 12, 7), U(2026, 12, 7, 6)]:
        await scheduler.tick(when)
    seq = [p["kind"] for p in await notices(env, oid) if p["kind"] != "TRIAL_STARTED"]
    assert seq == ["RENEWAL_REMINDER", "RENEWAL_DUE", "SUSPENDED", "DELETION_WARNING"]
    susp = [p for p in await notices(env, oid) if p["kind"] == "SUSPENDED"][0]
    assert susp["deleteAt"].startswith("2026-12-08") and susp["suspendAt"].startswith("2026-12-03")


async def test_trial_expiry_notice_and_next_periods_reminder_is_a_new_notice(env):
    oid, _ = await org_with_admins(env, admins=1)
    t0 = U(2026, 11, 12, 9)
    await facts(env, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(days=7, hours=1))
    assert "TRIAL_EXPIRED" in kinds(await notices(env, oid))
    # the next billing period gets its own reminder (ledger key = the period's anchor date)
    await paid(env, oid, U(2027, 1, 1), subscription_status="ACTIVE")
    await scheduler.tick(U(2026, 12, 29))
    await paid(env, oid, U(2027, 2, 1), subscription_status="ACTIVE")
    await scheduler.tick(U(2027, 1, 29))
    assert [p["kind"] for p in await notices(env, oid)].count("RENEWAL_REMINDER") == 2


async def test_payment_events_notify_once_even_when_the_webhook_is_retried_or_replayed(env):
    oid, admins = await org_with_admins(env, admins=2)
    s0 = datetime.now(timezone.utc)
    act = env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30),
                                                                    payment={"reference": "pay_1", "invoice_number": "INV-1"}))
    for _ in range(3):
        assert (await env.post(act)).status_code == 200      # AEIV retries
    ren = env.sim.event("subscription.renewed", env.sim.snapshot(oid, version=2, start=s0 + D(days=30), end=s0 + D(days=60)))
    await env.post(ren)
    from app.billing import reconcile
    await reconcile.pull_events()                            # reconciliation replays both: harmless
    ns = [p for p in await notices(env, oid) if p["kind"] == "PAYMENT_SUCCEEDED"]
    assert len(ns) == 4 and sorted({p["renewal"] for p in ns}) == [False, True]       # 2 admins x (activated + renewed)


async def test_failed_payment_cancellation_scheduled_and_reactivation(env):
    oid, _ = await org_with_admins(env, admins=1)
    s0 = datetime.now(timezone.utc)
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30))))
    await env.post(env.sim.event("subscription.payment_failed", env.sim.snapshot(oid, version=2, status="past_due", start=s0, end=s0 + D(days=30))))
    await env.post(env.sim.event("subscription.reactivated", env.sim.snapshot(oid, version=3, start=s0, end=s0 + D(days=30))))
    upd = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=4, start=s0, end=s0 + D(days=30), cancel=True))
    await env.post(upd)
    await env.post(upd)
    await env.post(env.sim.event("subscription.updated", env.sim.snapshot(oid, version=5, qty=10, start=s0, end=s0 + D(days=30), cancel=True)))
    ks = [p["kind"] for p in await notices(env, oid)]
    assert ks.count("PAYMENT_FAILED") == 1 and ks.count("REACTIVATED") == 1
    assert ks.count("CANCELLATION_SCHEDULED") == 1            # only when the flag FLIPS on


async def test_seat_reduction_below_membership_notifies_over_limit_once(env):
    oid, _ = await org_with_admins(env, admins=1, members=4)          # 5 active members
    s0 = datetime.now(timezone.utc)
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, qty=10, start=s0, end=s0 + D(days=30))))
    await env.post(env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=3, start=s0, end=s0 + D(days=30))))
    await env.post(env.sim.event("subscription.updated", env.sim.snapshot(oid, version=3, qty=2, start=s0, end=s0 + D(days=30))))
    assert [p["kind"] for p in await notices(env, oid)].count("OVER_LIMIT") == 1
    assert (await env.sub(oid))["over_limit"] is True


async def test_refund_notifies_admins_and_alerts_the_platform_owner(env, monkeypatch):
    monkeypatch.setattr(settings, "super_admin_email", "owner@platform.test")
    oid, _ = await org_with_admins(env, admins=1)
    s0 = datetime.now(timezone.utc)
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30))))
    ref = env.sim.event("subscription.refunded", env.sim.snapshot(oid, version=2, start=s0, end=s0 + D(days=30)))
    await env.post(ref)
    await env.post(ref)
    ns = await notices(env, oid)
    assert [p["kind"] for p in ns].count("REFUNDED") == 1
    plat = [p for p in ns if p["kind"] == "PLATFORM_REFUND"]
    assert len(plat) == 1 and plat[0]["recipientEmail"] == "owner@platform.test" and "recipientUserId" not in plat[0]
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE"        # state untouched


async def test_conflict_and_orphan_alert_the_platform_owner_only(env, monkeypatch):
    monkeypatch.setattr(settings, "super_admin_email", "owner@platform.test")
    oid, _ = await org_with_admins(env, admins=1)
    s0 = datetime.now(timezone.utc)
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30))))
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, sub="sub_B", version=1, start=s0, end=s0 + D(days=30))))
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(str(uuid.uuid4()), start=s0, end=s0 + D(days=30))))
    ns = await notices(env)
    plat = [p for p in ns if p["kind"].startswith("PLATFORM_")]
    assert sorted(p["kind"] for p in plat) == ["PLATFORM_CONFLICT", "PLATFORM_ORPHAN"]
    assert all(p["recipientEmail"] == "owner@platform.test" for p in plat)


async def test_nobody_to_tell_writes_no_ledger_row_so_a_later_admin_is_not_cheated(env):
    oid = await env.org()                                              # no admins at all
    t0 = U(2026, 11, 12, 9)
    await facts(env, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(hours=1))
    assert await notices(env, oid) == []
    assert (await env.q("SELECT count(*) AS n FROM billing_notifications WHERE org_id=:o", o=oid))[0]["n"] == 0
    await add_user(env, oid)
    await scheduler.tick(t0 + D(hours=2))
    assert kinds(await notices(env, oid)) == ["TRIAL_STARTED"]


async def test_a_failure_mid_apply_rolls_back_the_notice_and_the_retry_sends_it_once(env, monkeypatch):
    oid, admins = await org_with_admins(env, admins=2)
    s0 = datetime.now(timezone.utc)
    ev = env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30)))
    real, calls = notify.enqueue_event, {"n": 0}

    async def flaky(*a, **k):
        calls["n"] += 1
        if calls["n"] == 2:                      # first recipient queued, second blows up
            raise RuntimeError("outbox down")
        return await real(*a, **k)

    monkeypatch.setattr(notify, "enqueue_event", flaky)
    assert (await env.post(ev)).status_code == 200                          # stored; processing failed
    assert [p for p in await notices(env, oid) if p["kind"] == "PAYMENT_SUCCEEDED"] == []   # nothing half-sent
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE billing_events SET next_retry_at = now() - interval '1 minute'"))
    monkeypatch.setattr(notify, "enqueue_event", real)
    assert await events.process_pending() == 1
    got = [p for p in await notices(env, oid) if p["kind"] == "PAYMENT_SUCCEEDED"]
    assert sorted(p["recipientUserId"] for p in got) == sorted(admins)


async def test_recipient_email_is_stripped_before_kafka_and_only_the_outbox_row_keeps_it(env):
    from app.events.poller import _redact_for_publish
    from app.events.outbox import SECRET_EVENT_TYPES

    oid, _ = await org_with_admins(env, admins=1)
    t0 = U(2026, 11, 12, 9)
    await facts(env, oid, trial_started_at=t0, trial_ends_at=t0 + D(days=7))
    await scheduler.tick(t0 + D(hours=1))
    [stored] = await notices(env, oid)
    assert "billing.notice" in SECRET_EVENT_TYPES and stored["recipientEmail"]
    published = _redact_for_publish(uuid.uuid4(), stored)
    assert "recipientEmail" not in published and "outboxId" in published and published["recipientUserId"] == stored["recipientUserId"]
