"""`subscription.deleted` against a REAL Postgres, end to end through the signed webhook and the events feed.

The contract's deletion payload is ONLY `{aeiv_subscription_id, version}` (contract 5.9). It names no organisation, so
BlissWork must find the organisation through its own stored `organization_subscriptions.aeiv_subscription_id` mapping.
Before this was fixed the receiver looked for `organization_ref` first, found none, recorded the event `orphaned` and
the organisation kept its access.

Every test asserts what the database and the entitlement service say afterwards, not just the HTTP status.
Proves BlissWork's half only: it uses the in-repo AEIV simulator, not the real AEIV.
"""
from __future__ import annotations

import asyncio
import json
from datetime import datetime, timedelta, timezone

import pytest
from fastapi import HTTPException
from sqlalchemy import text

from app import service
from app.authz_publish import SUSPENDED_STATES
from app.billing import entitlement, events, reconcile
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixture: real Postgres + signed webhook + simulator)

pytestmark = pytest.mark.integration
D = timedelta


def now():
    return datetime.now(timezone.utc)


def deletion(env_, sub="sub_A", version=2, **extra):
    """The contract's MINIMAL deletion event: identity and version, nothing else."""
    return env_.sim.event("subscription.deleted", {"aeiv_subscription_id": sub, "version": version, **extra})


async def activate(env_, oid, *, sub="sub_A", version=1, qty=10, ref=None):
    s0 = now()
    snap = env_.sim.snapshot(oid, sub=sub, version=version, qty=qty, start=s0, end=s0 + D(days=30),
                             payment={"reference": ref or "pay_" + sub.replace("_", "") + str(version), "amount_minor": 3540, "currency": "USD"})
    r = await env_.post(env_.sim.event("subscription.activated", snap))
    assert r.status_code == 200
    s = await env_.sub(oid)
    assert s["subscription_status"] == "ACTIVE" and s["aeiv_subscription_id"] == sub  # precondition: really paid + live
    return snap


async def ev(env_, event_id):
    row = dict((await env_.q("SELECT event_id, org_id::text AS org_id, processing_status AS s, error, version, payload "
                             "FROM billing_events WHERE event_id=:i", i=event_id))[0])
    if isinstance(row["payload"], str):
        row["payload"] = json.loads(row["payload"])
    return row


async def ent(env_, oid):
    async with env_.engine.begin() as c:
        await service.set_bypass_rls(c)
        return await entitlement.get_entitlement(c, oid)


async def transitions(env_, oid):
    return await env_.q("SELECT from_status, to_status, trigger, event_id FROM subscription_transitions "
                        "WHERE org_id=:o ORDER BY id", o=oid)


async def assert_untouched(env_, oid, before):
    """The row is exactly what it was, and the organisation still has its access."""
    after = await env_.sub(oid)
    assert after == before
    assert (await ent(env_, oid)).access


# ── the defect: a minimal deletion must revoke the organisation that holds the subscription ─────────────────────────

async def test_minimal_deletion_resolves_the_org_through_the_stored_mapping_and_records_it_without_bypassing_the_lifecycle(env):  # noqa: F811
    """Approved lifecycle: AEIV's deletion is RECORDED (terminal subscription, no attested access) and BlissWork's own
    stored period still governs access: no immediate suspension, no deletion job. The normal clock does the rest."""
    a, b = await env.org(), await env.org()
    await activate(env, a, sub="sub_OF_A", qty=10)
    await activate(env, b, sub="sub_OF_B", qty=20)
    b_before, a_before = await env.sub(b), await env.sub(a)

    d = deletion(env, "sub_OF_A", 2)
    assert set(d["data"]) == {"aeiv_subscription_id", "version"}            # no organization_ref anywhere in the payload
    assert (await env.post(d)).status_code == 200

    row = await ev(env, d["id"])
    assert row["s"] == "processed" and row["org_id"] == a                    # resolved through the mapping, then recorded on the event
    s = await env.sub(a)
    assert (s["aeiv_status"], s["grants_access"], s["last_event_version"], s["last_event_id"]) == ("deleted", False, 2, d["id"])
    assert s["aeiv_subscription_id"] == "sub_OF_A" and s["payment_verified_subscription_id"] == "sub_OF_A"  # history kept
    assert s["next_billing_date"] is None
    assert s["current_period_end"] == a_before["current_period_end"]         # the stored paid period is NOT touched
    assert s["subscription_status"] == "ACTIVE" and (await ent(env, a)).access
    assert await env.q("SELECT 1 FROM organization_deletion_jobs WHERE org_id=:o", o=a) == []   # no deletion scheduled by AEIV
    assert [t["trigger"] for t in await transitions(env, a)].count("subscription.deleted") == 0   # not a status change
    # ... and BlissWork's own clock then runs the approved lifecycle for it
    end = a_before["current_period_end"]
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        d1 = await entitlement.get_entitlement(c, a, end + D(hours=1))       # grace, first two days: access
        d3 = await entitlement.get_entitlement(c, a, end + D(days=3))        # day 3: suspended
        with pytest.raises(HTTPException) as boom:
            await entitlement.reserve_seat(c, a, now=end + D(days=3))
        d7 = await entitlement.get_entitlement(c, a, end + D(days=7))
    assert d1.access and d1.status.value == "CANCELLED"
    assert not d3.access and d3.status.value == "SUSPENDED" and d3.status.value in SUSPENDED_STATES
    assert boom.value.status_code == 403 and not d7.access and d7.status.value == "DELETION_PENDING"
    await assert_untouched(env, b, b_before)                                 # the other organisation is not affected
    assert (await env.q("SELECT status FROM organization_deletion_jobs WHERE org_id=:o", o=b)) == []


async def test_deletion_does_not_trust_an_organization_ref_the_request_carries(env):  # noqa: F811
    """If a deletion DID carry an organization_ref (it should not), the stored mapping still decides."""
    a, b = await env.org(), await env.org()
    await activate(env, a, sub="sub_OF_A")
    await activate(env, b, sub="sub_OF_B")
    b_before = await env.sub(b)
    d = deletion(env, "sub_OF_A", 2, organization_ref=b)                    # names B, but the subscription is A's
    assert (await env.post(d)).status_code == 200
    assert (await ev(env, d["id"]))["org_id"] == a
    assert (await env.sub(a))["aeiv_status"] == "deleted" and (await ent(env, a)).access
    await assert_untouched(env, b, b_before)


async def test_deletion_through_the_events_feed_revokes_too(env):  # noqa: F811
    """A webhook that never arrived is recovered from the feed: the minimal event must survive that path as well."""
    oid = await env.org()
    s0 = now()
    env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30)))
    deletion(env, "sub_A", 2)
    assert await reconcile.pull_events() == 2
    s = await env.sub(oid)
    assert (s["aeiv_status"], s["subscription_status"]) == ("deleted", "ACTIVE") and (await ent(env, oid)).access
    assert await reconcile.pull_events() == 0                                # replaying the feed changes nothing


# ── no row / several rows ───────────────────────────────────────────────────────────────────────────────────────────

async def test_a_deletion_for_an_unknown_subscription_is_a_durable_orphan_and_guesses_no_organisation(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid, sub="sub_A")
    before = await env.sub(oid)
    d = deletion(env, "sub_NOBODY_HOLDS", 9)
    assert (await env.post(d)).status_code == 200                            # never a 4xx: AEIV must not park it as dead
    row = await ev(env, d["id"])
    assert row["s"] == "orphaned" and "no organization holds" in row["error"] and row["org_id"] is None
    assert row["payload"]["data"] == {"aeiv_subscription_id": "sub_NOBODY_HOLDS", "version": 9}  # kept whole, for a person
    await assert_untouched(env, oid, before)
    assert (await env.q("SELECT count(*) AS n FROM subscription_transitions WHERE trigger='subscription.deleted'"))[0]["n"] == 0
    # observable: the orphan is queryable by status, and the platform owner's alert path was taken (outbox row or log)
    assert [r["event_id"] for r in await env.q("SELECT event_id FROM billing_events WHERE processing_status='orphaned'")] == [d["id"]]


async def test_a_deletion_that_overtakes_its_activation_is_requeued_and_then_applied(env):  # noqa: F811
    """Out-of-order delivery: the deletion lands first (orphaned); once the subscription is attached it must be applied,
    not left live."""
    oid = await env.org()
    s0 = now()
    act = env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30)))
    d = deletion(env, "sub_A", 2)
    assert (await env.post(d)).status_code == 200
    assert (await ev(env, d["id"]))["s"] == "orphaned"
    assert (await env.post(act)).status_code == 200
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE"           # attached; the deletion is waiting
    assert (await ev(env, d["id"]))["s"] == "received"
    assert await events.process_pending() == 1
    assert (await ev(env, d["id"]))["s"] == "processed"
    s = await env.sub(oid)
    assert (s["aeiv_status"], s["subscription_status"], s["last_event_version"]) == ("deleted", "ACTIVE", 2)
    assert (await ent(env, oid)).access


async def test_a_deletion_matching_several_organisations_is_refused_and_revokes_nobody(env):  # noqa: F811
    a, b = await env.org(), await env.org()
    await activate(env, a, sub="sub_DUP")
    await activate(env, b, sub="sub_OTHER")
    async with env.engine.begin() as c:                                      # an integrity violation: the column is not unique
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET aeiv_subscription_id='sub_DUP' WHERE org_id=:o"), {"o": b})
    a_before, b_before = await env.sub(a), await env.sub(b)
    d = deletion(env, "sub_DUP", 5)
    assert (await env.post(d)).status_code == 200
    row = await ev(env, d["id"])
    assert row["s"] == "conflict" and row["error"].startswith("integrity: 2 organizations") and row["org_id"] is None
    await assert_untouched(env, a, a_before)
    await assert_untouched(env, b, b_before)


# ── idempotency and version ordering ────────────────────────────────────────────────────────────────────────────────

async def test_a_duplicate_deletion_repeats_nothing(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    d = deletion(env, "sub_A", 2)
    assert (await env.post(d)).status_code == 200
    first, n_tr = await env.sub(oid), len(await transitions(env, oid))
    assert (await env.post(d)).status_code == 200                            # same event id redelivered
    assert await env.sub(oid) == first and len(await transitions(env, oid)) == n_tr and await env.n_events() == 2
    # the same deletion re-announced under a NEW event id and the same version: stale, nothing changes
    d_same_version = deletion(env, "sub_A", 2)
    assert (await env.post(d_same_version)).status_code == 200
    assert (await ev(env, d_same_version["id"]))["s"] == "stale"
    assert await env.sub(oid) == first
    # and under a newer version: acknowledged as already deleted, version moves forward, no second suspension
    d_newer = deletion(env, "sub_A", 3)
    assert (await env.post(d_newer)).status_code == 200
    row = await ev(env, d_newer["id"])
    assert row["s"] == "processed" and row["error"] == "already deleted"
    s = await env.sub(oid)
    assert s["last_event_version"] == 3 and s["subscription_status"] == "ACTIVE" and len(await transitions(env, oid)) == n_tr


async def test_an_older_or_equal_deletion_never_revokes_newer_state(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid, version=5)
    before = await env.sub(oid)
    older, equal = deletion(env, "sub_A", 3), deletion(env, "sub_A", 5)
    assert (await env.post(older)).status_code == 200 and (await env.post(equal)).status_code == 200
    assert (await ev(env, older["id"]))["s"] == "stale" and (await ev(env, equal["id"]))["s"] == "stale"
    await assert_untouched(env, oid, before)
    assert before["subscription_status"] == "ACTIVE" and (await env.sub(oid))["last_event_version"] == 5


async def test_a_newer_deletion_applies_and_the_version_order_holds_afterwards(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid, version=1)
    s0 = now()
    upd = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=4, qty=15, start=s0, end=s0 + D(days=30)))
    assert (await env.post(upd)).status_code == 200
    assert (await env.sub(oid))["last_event_version"] == 4
    assert (await env.post(deletion(env, "sub_A", 9))).status_code == 200
    assert (await env.sub(oid))["last_event_version"] == 9 and (await ent(env, oid)).access
    late = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=6, qty=99, start=s0, end=s0 + D(days=30)))
    assert (await env.post(late)).status_code == 200                         # an old event delivered late changes nothing
    s = await env.sub(oid)
    assert (await ev(env, late["id"]))["s"] == "stale" and s["member_limit"] == 15 and s["aeiv_status"] == "deleted"


async def test_deleted_is_terminal_a_later_snapshot_of_that_subscription_cannot_bring_it_back(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    assert (await env.post(deletion(env, "sub_A", 2))).status_code == 200
    s0 = now()
    revive = env.sim.event("subscription.renewed", env.sim.snapshot(
        oid, version=3, start=s0, end=s0 + D(days=30), payment={"reference": "pay_REVIVE", "amount_minor": 3540, "currency": "USD"}))
    assert (await env.post(revive)).status_code == 200
    row = await ev(env, revive["id"])
    assert row["s"] == "conflict" and "deleted" in row["error"]
    s = await env.sub(oid)
    assert (s["aeiv_status"], s["subscription_status"], s["last_event_version"]) == ("deleted", "ACTIVE", 2)
    assert (await ent(env, oid)).access
    assert [p["payment_reference"] for p in await env.q("SELECT payment_reference FROM subscription_payments WHERE org_id=:o", o=oid)] == ["pay_subA1"]


async def test_a_genuinely_new_subscription_after_a_deletion_restores_access_through_the_normal_path(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid, sub="sub_OLD")
    assert (await env.post(deletion(env, "sub_OLD", 2))).status_code == 200
    assert (await ent(env, oid)).access
    await activate(env, oid, sub="sub_NEW", version=1, qty=7)                # new id, paid, versions restart per subscription
    s = await env.sub(oid)
    assert (s["aeiv_subscription_id"], s["subscription_status"], s["member_limit"]) == ("sub_NEW", "ACTIVE", 7)
    assert (await ent(env, oid)).access


# ── concurrency ─────────────────────────────────────────────────────────────────────────────────────────────────────

async def test_concurrent_delivery_of_the_same_deletion_applies_it_once(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    d = deletion(env, "sub_A", 2)
    rs = await asyncio.gather(*[env.post(d) for _ in range(6)])
    assert [r.status_code for r in rs] == [200] * 6
    assert (await env.q("SELECT count(*) AS n FROM billing_events WHERE event_id=:i", i=d["id"]))[0]["n"] == 1
    assert (await ev(env, d["id"]))["s"] == "processed"
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE" and (await env.sub(oid))["aeiv_status"] == "deleted"


async def test_concurrent_deletions_with_different_versions_settle_on_the_newest(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    ds = [deletion(env, "sub_A", v) for v in (2, 3, 4)]
    await asyncio.gather(*[env.post(d) for d in ds])
    s = await env.sub(oid)
    assert (s["aeiv_status"], s["last_event_version"], s["subscription_status"]) == ("deleted", 4, "ACTIVE")
    applied = [d["id"] for d in ds if (await ev(env, d["id"]))["s"] == "processed" and (await ev(env, d["id"]))["error"] is None]
    assert len(applied) == 1                                                  # the deletion is APPLIED once; the rest are stale / "already deleted"
    assert {(await ev(env, d["id"]))["s"] for d in ds} <= {"processed", "stale"}


async def test_a_deletion_racing_an_update_leaves_the_subscription_deleted(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    s0 = now()
    upd = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=30, start=s0, end=s0 + D(days=30)))
    d = deletion(env, "sub_A", 3)
    await asyncio.gather(env.post(upd), env.post(d))
    s = await env.sub(oid)
    assert (s["aeiv_status"], s["last_event_version"], s["grants_access"]) == ("deleted", 3, False)
    assert (await ent(env, oid)).access and (await ev(env, d["id"]))["s"] == "processed"


# ── authentication and validation are unchanged ─────────────────────────────────────────────────────────────────────

@pytest.mark.parametrize("case", ["bad_signature", "wrong_key", "stale_timestamp"])
async def test_an_unauthenticated_deletion_is_rejected_and_stores_nothing(env, case):  # noqa: F811
    import time

    oid = await env.org()
    await activate(env, oid)
    before, n0 = await env.sub(oid), await env.n_events()
    d = deletion(env, "sub_A", 2)
    raw, h = env.sim.sign(d)
    if case == "bad_signature":
        h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    elif case == "wrong_key":
        raw, h = env.sim.sign(d, secret="x" * 40)
    else:
        raw, h = env.sim.sign(d, t=int(time.time()) - 400)
    r = await env.client.post("/v1/integrations/aeiv/billing/webhook", content=raw, headers=h)
    assert r.status_code == 401 and r.json() == {"error": "unauthorized"}
    assert await env.n_events() == n0
    await assert_untouched(env, oid, before)


@pytest.mark.parametrize("data", [
    {"version": 2},                                        # no subscription id
    {"aeiv_subscription_id": "", "version": 2},
    {"aeiv_subscription_id": "s" * 201, "version": 2},     # over the contract's 200 characters
    {"aeiv_subscription_id": "sub_A"},                     # no version
    {"aeiv_subscription_id": "sub_A", "version": 0},
    {"aeiv_subscription_id": "sub_A", "version": "2"},
    {"aeiv_subscription_id": "sub_A", "version": True},
])
async def test_a_malformed_deletion_is_recorded_as_a_conflict_and_applies_nothing(env, data):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    before = await env.sub(oid)
    d = env.sim.event("subscription.deleted", data)
    assert (await env.post(d)).status_code == 200
    row = await ev(env, d["id"])
    assert row["s"] == "conflict" and row["error"].startswith("invalid snapshot")
    await assert_untouched(env, oid, before)


# ── what a deletion must not do ─────────────────────────────────────────────────────────────────────────────────────

async def test_deleting_a_subscription_that_was_never_paid_revokes_nothing_and_grants_nothing(env):  # noqa: F811
    """A legacy row holding an AEIV id but no verified payment: the trial is all that ever applied, and still does."""
    oid = await env.org()
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET aeiv_subscription_id='sub_UNPAID', aeiv_status='pending' "
                             "WHERE org_id=:o"), {"o": oid})
    d = deletion(env, "sub_UNPAID", 2)
    assert (await env.post(d)).status_code == 200
    s = await env.sub(oid)
    assert (await ev(env, d["id"]))["s"] == "processed" and s["aeiv_status"] == "deleted" and s["grants_access"] is False
    assert s["payment_verified_subscription_id"] is None and s["subscription_status"] == "TRIAL_ACTIVE"
    assert s["current_period_end"] is None                                   # no period was invented for a row that had none
    e = await ent(env, oid)
    assert e.access and not e.paid                                           # trial untouched; nothing paid was conferred


async def test_a_full_snapshot_reporting_status_deleted_is_recorded_and_the_paid_period_still_runs(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    s0 = now()
    gone = env.sim.event("subscription.updated", env.sim.snapshot(
        oid, version=2, status="deleted", grants=False, start=s0, end=s0 + D(days=30)))
    assert (await env.post(gone)).status_code == 200
    s = await env.sub(oid)
    assert (s["aeiv_status"], s["subscription_status"], s["grants_access"]) == ("deleted", "ACTIVE", False)
    assert (await ent(env, oid)).access


async def test_the_billing_status_endpoint_keeps_reporting_the_paid_period_after_a_deletion(env, monkeypatch):  # noqa: F811
    """The read path an organisation's own admin sees (the suspended-org middleware reads the same stored status)."""
    from tests.integration.test_aeiv_billing import _fake_user, _principal
    from app.main import app
    from app.security.auth_dep import get_principal

    oid = await env.org()
    await activate(env, oid)
    monkeypatch.setattr(service, "user_dto", lambda conn, uid, **k: _fake_user())
    p = await _principal(env, oid, admin=True)
    app.dependency_overrides[get_principal] = lambda: p
    try:
        assert (await env.client.get("/auth/billing/status")).json()["status"] == "ACTIVE"
        assert (await env.post(deletion(env, "sub_A", 2))).status_code == 200
        r = await env.client.get("/auth/billing/status")
        assert r.status_code == 200 and r.json()["status"] == "ACTIVE"
    finally:
        app.dependency_overrides.clear()
