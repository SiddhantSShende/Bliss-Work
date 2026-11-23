"""Owner-authorized complimentary subscriptions against a REAL Postgres, through
the real entitlement service, the real state machine and the real RLS role.

Scenario under test is the production one: an organization on its 9-seat free trial
with 8 active members, given exactly 10 seats for one year, free.

Everything here is a LOCAL INTEGRATION test (scratch Postgres, no network). Nothing
talks to AEIV: the AEIV pull transport used in the scheduler test is the in-repo
simulator, and the assertions prove it is never called.
"""
from __future__ import annotations

import argparse
import asyncio
import json
import uuid
from datetime import datetime, timedelta, timezone

import pytest
import pytest_asyncio
from fastapi import HTTPException
from sqlalchemy import text
from sqlalchemy.exc import IntegrityError

from app import service
from app.billing import aeiv_client, complimentary, entitlement, scheduler
from app.billing.state_machine import Status
from tests.aeiv_sim import AeivSim

pytestmark = pytest.mark.integration

NOW = datetime(2026, 11, 23, 9, 0, tzinfo=timezone.utc)
REASON = "Owner-authorized complimentary annual subscription."
NAME = "RNR GRC Dev team"


@pytest_asyncio.fixture(autouse=True)
async def _leave_no_billing_rows(sa_engine):
    """conftest clears orgs/users between tests but not the billing tables, and the
    suspension publisher flags EVERY blocked row it finds — so a test that runs an
    org into SUSPENDED must not leave that row behind for another test file."""
    yield
    async with sa_engine.begin() as c:
        await service.set_bypass_rls(c)
        for t in ("organization_deletion_jobs", "subscription_transitions", "billing_notifications",
                  "organization_subscriptions", "complimentary_grants"):
            await c.execute(text(f"DELETE FROM {t}"))


async def _org(engine, *, active: int = 8, name: str = NAME, trial_ended: bool = True) -> str:
    """An org like the production one: trial limit 9, `active` members, trial over."""
    oid = str(uuid.uuid4())
    async with engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("INSERT INTO orgs (id,name,slug) VALUES (:i,:n,:s)"),
                        {"i": oid, "n": name, "s": f"o-{oid}"})
        for _ in range(active):
            uid = str(uuid.uuid4())
            await c.execute(text("INSERT INTO users (id,org_id,username,password_hash) VALUES (:i,:o,:u,'x')"),
                            {"i": uid, "o": oid, "u": f"u-{uid[:8]}"})
        await entitlement.create_trial(c, oid, NOW - timedelta(days=7 if trial_ended else 0))
    return oid


async def _grant(engine, oid, *, seats=10, now=NOW, **kw):
    async with engine.begin() as c:
        await service.set_bypass_rls(c)
        return await complimentary.grant(c, org_id=oid, seats=seats, granted_by="platform-owner-cli:test",
                                         reason=REASON, now=now, **kw)


async def _ent(engine, oid, now=NOW):
    async with engine.begin() as c:
        await service.set_org_guc(c, oid)
        return await entitlement.get_entitlement(c, oid, now)


async def _q(engine, sql, **p):
    async with engine.begin() as c:
        await service.set_bypass_rls(c)
        return (await c.execute(text(sql), p)).mappings().all()


async def _reserve(engine, oid, now=NOW, count=1):
    async with engine.begin() as c:
        await service.set_org_guc(c, oid)
        await entitlement.reserve_seat(c, oid, count=count, now=now)


async def _add_members(engine, oid, n):
    async with engine.begin() as c:
        await service.set_bypass_rls(c)
        for _ in range(n):
            uid = str(uuid.uuid4())
            await c.execute(text("INSERT INTO users (id,org_id,username,password_hash) VALUES (:i,:o,:u,'x')"),
                            {"i": uid, "o": oid, "u": f"u-{uid[:8]}"})


# ── the production scenario ──────────────────────────────────────────────────

async def test_grant_makes_the_org_active_complimentary_with_exactly_ten_seats(sa_engine):
    oid = await _org(sa_engine)
    before = await _ent(sa_engine, oid)
    assert before.status == Status.TRIAL_EXPIRED and before.member_limit == 9 and before.available_seats == 1

    g, created = await _grant(sa_engine, oid)
    e = await _ent(sa_engine, oid)

    assert created and g.status == "active"
    assert (e.status, e.access, e.subscription_type) == (Status.ACTIVE, True, "COMPLIMENTARY")
    assert (e.member_limit, e.active_members, e.available_seats) == (10, 8, 2)   # 10 total, NOT 9 + 10
    assert e.plan_type == "annual" and e.cancel_at_period_end is False and e.next_billing_date is None
    assert e.current_period_start == NOW and g.activated_at == NOW
    assert g.expires_at == e.current_period_end == datetime(2027, 11, 23, 9, 0, tzinfo=timezone.utc)

    row = (await _q(sa_engine, "SELECT * FROM complimentary_grants WHERE id=:i", i=g.id))[0]
    assert (row["product"], row["subscription_type"], row["plan_type"]) == ("blisswork", "COMPLIMENTARY", "annual")
    assert (row["payment_amount_minor"], row["payment_status"], row["auto_renew"]) == (0, "NOT_REQUIRED", False)
    assert row["billing_provider"] == "AEIV Global" and row["seats"] == 10 and row["reason"] == REASON
    assert row["granted_by"].startswith("platform-owner-cli:")


async def test_existing_members_keep_access_two_more_join_and_the_eleventh_is_rejected(sa_engine):
    oid = await _org(sa_engine, active=8)
    await _grant(sa_engine, oid)
    await _reserve(sa_engine, oid)                      # 9th
    await _add_members(sa_engine, oid, 1)
    await _reserve(sa_engine, oid)                      # 10th
    await _add_members(sa_engine, oid, 1)
    with pytest.raises(HTTPException) as ei:            # 11th
        await _reserve(sa_engine, oid)
    assert ei.value.status_code == 402 and "10" in ei.value.detail
    e = await _ent(sa_engine, oid)
    assert (e.active_members, e.available_seats, e.access) == (10, 0, True)
    active = (await _q(sa_engine, "SELECT count(*) AS n FROM users WHERE org_id=:o AND status='active'", o=oid))[0]["n"]
    assert active == 10                                  # nobody was removed or locked out


async def test_the_expired_free_trial_cannot_deactivate_the_annual_subscription(sa_engine):
    oid = await _org(sa_engine)
    await _grant(sa_engine, oid)
    for days in (1, 5, 30, 200, 364):
        e = await _ent(sa_engine, oid, NOW + timedelta(days=days))
        assert (e.status, e.access) == (Status.ACTIVE, True), days
    # a lifecycle tick long after the trial's own suspension/deletion dates changes nothing
    async with sa_engine.begin() as c:
        await service.set_bypass_rls(c)
        await scheduler.lifecycle.recompute(c, oid, NOW + timedelta(days=30), trigger="schedule")
    assert (await _q(sa_engine, "SELECT subscription_status s FROM organization_subscriptions WHERE org_id=:o", o=oid)
            )[0]["s"] == "ACTIVE"
    assert not await _q(sa_engine, "SELECT 1 FROM organization_deletion_jobs WHERE org_id=:o", o=oid)


async def test_it_never_renews_and_expiry_is_enforced(sa_engine):
    oid = await _org(sa_engine)
    await _grant(sa_engine, oid)
    near = await _ent(sa_engine, oid, NOW + timedelta(days=362))
    assert near.status == Status.ACTIVE and near.subscription_type == "COMPLIMENTARY"  # no RENEWAL_DUE nag
    ended = await _ent(sa_engine, oid, NOW + timedelta(days=366))
    assert ended.status == Status.CANCELLED and ended.access                           # 48 h recovery window
    gone = await _ent(sa_engine, oid, NOW + timedelta(days=368))
    assert gone.status == Status.SUSPENDED and not gone.access
    with pytest.raises(HTTPException) as ei:
        await _reserve(sa_engine, oid, NOW + timedelta(days=368))
    assert ei.value.status_code == 403
    row = (await _q(sa_engine, "SELECT next_billing_date, cancel_at_period_end FROM organization_subscriptions "
                               "WHERE org_id=:o", o=oid))[0]
    assert row["next_billing_date"] is None                                            # nothing scheduled to charge


async def test_state_survives_a_restart_and_the_scheduler_never_asks_aeiv(sa_engine):
    oid = await _org(sa_engine)
    await _grant(sa_engine, oid)
    sim = AeivSim()
    aeiv_client.set_transport(sim.transport())
    try:
        from app.billing import scheduler as sched
        sched.engine = sa_engine
        # a fresh process = a fresh pool: new engine, same database
        from sqlalchemy.ext.asyncio import create_async_engine
        from sqlalchemy import event as sa_event
        fresh = create_async_engine(sa_engine.url.render_as_string(hide_password=False))

        @sa_event.listens_for(fresh.sync_engine, "connect")
        def _role(dbapi_conn, _r):
            cur = dbapi_conn.cursor()
            cur.execute("SET ROLE rls_test")
            cur.close()

        try:
            e = await _ent(fresh, oid, NOW + timedelta(days=100))
            assert (e.status, e.member_limit, e.subscription_type) == (Status.ACTIVE, 10, "COMPLIMENTARY")
        finally:
            await fresh.dispose()
        # the grant ends; the tick moves it into suspension WITHOUT a snapshot pull
        for d in (366, 368):
            await sched.tick(NOW + timedelta(days=d))
        st = (await _q(sa_engine, "SELECT subscription_status s FROM organization_subscriptions WHERE org_id=:o",
                       o=oid))[0]["s"]
        assert st == "SUSPENDED" and sim.pull_calls == []
    finally:
        aeiv_client.set_transport(None)


# ── duplicates, concurrency, refusals ────────────────────────────────────────

async def test_repeating_the_grant_is_a_noop_not_a_second_subscription(sa_engine):
    oid = await _org(sa_engine)
    g1, c1 = await _grant(sa_engine, oid)
    transitions = len(await _q(sa_engine, "SELECT 1 FROM subscription_transitions WHERE org_id=:o", o=oid))
    g2, c2 = await _grant(sa_engine, oid, now=NOW + timedelta(hours=3))
    assert (c1, c2) == (True, False) and g1.id == g2.id and g2.expires_at == g1.expires_at
    assert len(await _q(sa_engine, "SELECT 1 FROM complimentary_grants WHERE org_id=:o", o=oid)) == 1
    assert len(await _q(sa_engine, "SELECT 1 FROM subscription_transitions WHERE org_id=:o", o=oid)) == transitions
    assert len(await _q(sa_engine, "SELECT 1 FROM audit_log WHERE org_id=:o AND action='billing.complimentary_granted'",
                        o=oid)) == 1


async def test_concurrent_grant_requests_create_exactly_one_subscription(sa_engine):
    oid = await _org(sa_engine)
    results = await asyncio.gather(*[_grant(sa_engine, oid) for _ in range(6)])
    assert sorted(c for _, c in results) == [False] * 5 + [True]
    assert len({g.id for g, _ in results}) == 1
    assert len(await _q(sa_engine, "SELECT 1 FROM complimentary_grants WHERE org_id=:o AND status='active'", o=oid)) == 1


async def test_a_different_request_is_refused_not_silently_applied(sa_engine):
    oid = await _org(sa_engine)
    await _grant(sa_engine, oid)
    with pytest.raises(complimentary.ComplimentaryError, match="revoke it first"):
        await _grant(sa_engine, oid, seats=25)
    assert (await _ent(sa_engine, oid)).member_limit == 10


@pytest.mark.parametrize("kw,match", [
    ({"expect_org_name": "Some Other Org"}, "name mismatch"),
    ({"seats": 0}, "seats"),
    ({"plan_type": "lifetime"}, "plan"),
    ({"years": 0}, "years"),
])
async def test_bad_requests_are_refused_and_change_nothing(sa_engine, kw, match):
    oid = await _org(sa_engine)
    with pytest.raises(complimentary.ComplimentaryError, match=match):
        await _grant(sa_engine, oid, **kw)
    assert (await _ent(sa_engine, oid)).subscription_type == "TRIAL"
    assert not await _q(sa_engine, "SELECT 1 FROM complimentary_grants WHERE org_id=:o", o=oid)


async def test_name_check_is_case_insensitive_and_the_grant_lands_on_that_org_only(sa_engine):
    target = await _org(sa_engine, name=NAME)
    other = await _org(sa_engine, name="RNR Consulting Pvt Ltd")
    await _grant(sa_engine, target, expect_org_name="rnr grc dev TEAM")
    assert (await _ent(sa_engine, target)).subscription_type == "COMPLIMENTARY"
    assert (await _ent(sa_engine, other)).subscription_type == "TRIAL"
    assert (await _ent(sa_engine, other)).member_limit == 9


async def test_unknown_orgs_and_orgs_with_an_aeiv_subscription_are_refused(sa_engine):
    with pytest.raises(complimentary.ComplimentaryError, match="not found"):
        await _grant(sa_engine, str(uuid.uuid4()))
    paid = await _org(sa_engine)
    await _q(sa_engine, "UPDATE organization_subscriptions SET aeiv_subscription_id='sub_X' WHERE org_id=:o RETURNING 1",
             o=paid)
    with pytest.raises(complimentary.ComplimentaryError, match="AEIV subscription on record"):
        await _grant(sa_engine, paid)


async def test_the_database_itself_refuses_a_grant_with_a_price_or_auto_renewal(sa_engine):
    oid = await _org(sa_engine)
    for col, val in (("payment_amount_minor", 100), ("payment_status", "'PAID'"), ("auto_renew", "true")):
        with pytest.raises(IntegrityError):
            async with sa_engine.begin() as c:
                await service.set_bypass_rls(c)
                await c.execute(text(
                    f"INSERT INTO complimentary_grants (id,org_id,plan_type,seats,activated_at,expires_at,granted_by,"
                    f"reason,{col}) VALUES (:i,:o,'annual',10,now(),now()+interval '1 year','t','r',{val})"),
                    {"i": str(uuid.uuid4()), "o": oid})


# ── isolation, audit, revoke ─────────────────────────────────────────────────

async def test_row_level_security_hides_another_orgs_grant(sa_engine):
    a, b = await _org(sa_engine, active=1), await _org(sa_engine, active=1)
    ga, _ = await _grant(sa_engine, a, seats=3)
    gb, _ = await _grant(sa_engine, b, seats=4)
    async with sa_engine.begin() as c:                  # org context WITHOUT bypass, as an org admin's request has
        await service.set_org_guc(c, a)
        seen = {str(r[0]) for r in (await c.execute(text("SELECT id FROM complimentary_grants"))).all()}
        subs = (await c.execute(text("SELECT count(*) FROM organization_subscriptions"))).scalar()
    assert seen == {ga.id} and gb.id not in seen and subs == 1


async def test_the_grant_is_recorded_in_the_tamper_evident_audit_log(sa_engine):
    oid = await _org(sa_engine)
    g, _ = await _grant(sa_engine, oid)
    rows = await _q(sa_engine, "SELECT target, meta FROM audit_log WHERE org_id=:o AND action='billing.complimentary_granted'",
                    o=oid)
    assert len(rows) == 1 and rows[0]["target"] == g.id
    meta = rows[0]["meta"] if isinstance(rows[0]["meta"], dict) else json.loads(rows[0]["meta"])
    assert meta["seats"] == 10 and meta["paymentAmountMinor"] == 0 and meta["paymentStatus"] == "NOT_REQUIRED"
    assert meta["reason"] == REASON and meta["expiresAt"].startswith("2027-11-23") and meta["autoRenew"] is False
    async with sa_engine.begin() as c:
        await service.set_org_guc(c, oid)
        assert (await service.verify_audit_chain(c, oid))["ok"] is True
    tr = await _q(sa_engine, "SELECT from_status, to_status, trigger FROM subscription_transitions WHERE org_id=:o", o=oid)
    assert [(t["from_status"], t["to_status"], t["trigger"]) for t in tr] == [
        ("TRIAL_ACTIVE", "ACTIVE", "complimentary_grant")]


async def test_granting_makes_no_aeiv_call_and_records_no_payment_artifacts(sa_engine):
    oid = await _org(sa_engine)
    sim = AeivSim()
    aeiv_client.set_transport(sim.transport())
    try:
        await _grant(sa_engine, oid)
    finally:
        aeiv_client.set_transport(None)
    assert sim.pull_calls == []
    assert not await _q(sa_engine, "SELECT 1 FROM billing_events WHERE org_id=:o", o=oid)
    assert not await _q(sa_engine, "SELECT 1 FROM billing_handover_tokens WHERE org_id=:o", o=oid)
    row = (await _q(sa_engine, "SELECT aeiv_customer_id, aeiv_subscription_id, last_payment_reference, aeiv_status "
                               "FROM organization_subscriptions WHERE org_id=:o", o=oid))[0]
    assert all(v is None for v in row.values())          # nothing fabricated


async def test_revoke_ends_it_now_keeps_everyone_and_allows_a_fresh_grant(sa_engine):
    oid = await _org(sa_engine)
    g, _ = await _grant(sa_engine, oid)
    later = NOW + timedelta(days=10)
    async with sa_engine.begin() as c:
        await service.set_bypass_rls(c)
        r = await complimentary.revoke(c, org_id=oid, revoked_by="platform-owner-cli:test", reason="test", now=later)
    assert r.status == "revoked"
    e = await _ent(sa_engine, oid, later + timedelta(hours=1))
    assert e.status == Status.CANCELLED and e.access and e.active_members == 8 and e.member_limit == 10
    assert (await _ent(sa_engine, oid, later + timedelta(days=3))).status == Status.SUSPENDED
    g2, created = await _grant(sa_engine, oid, now=later + timedelta(minutes=5))
    assert created and g2.id != g.id
    assert (await _ent(sa_engine, oid, later + timedelta(days=3))).status == Status.ACTIVE
    states = {r["status"] for r in await _q(sa_engine, "SELECT status FROM complimentary_grants WHERE org_id=:o", o=oid)}
    assert states == {"revoked", "active"}


async def test_an_expired_grant_can_be_replaced(sa_engine):
    oid = await _org(sa_engine)
    g1, _ = await _grant(sa_engine, oid)
    g2, created = await _grant(sa_engine, oid, now=g1.expires_at + timedelta(days=1))
    assert created and g2.id != g1.id
    assert {r["status"] for r in await _q(sa_engine, "SELECT status FROM complimentary_grants WHERE org_id=:o", o=oid)
            } == {"expired", "active"}


# ── the operator CLI ─────────────────────────────────────────────────────────

def _json_out(capsys) -> dict:
    """The CLI's result is the JSON block; the service's own log lines share stdout."""
    out = capsys.readouterr().out
    start = out.rfind("\n{\n") + 1 if "\n{\n" in out else out.index("{\n")
    return json.loads(out[start:])


async def test_cli_dry_run_changes_nothing_and_a_real_run_is_idempotent(sa_engine, monkeypatch, capsys):
    from app.jobs import grant_complimentary as cli

    monkeypatch.setattr(cli, "engine", sa_engine)
    oid = await _org(sa_engine)
    ns = dict(cmd="grant", org_id=oid, expect_org_name=NAME, seats=10, plan="annual", years=1, reason=REASON,
              authority="BlissWork repository owner")

    assert await cli.run(argparse.Namespace(**ns, dry_run=True)) == 0
    assert _json_out(capsys)["dryRun"] is True
    assert (await _ent(sa_engine, oid)).subscription_type == "TRIAL"

    assert await cli.run(argparse.Namespace(**ns, dry_run=False)) == 0
    first = _json_out(capsys)
    assert first["created"] is True and first["seats"] == 10 and first["paymentStatus"] == "NOT_REQUIRED"
    assert first["grantedBy"].startswith("platform-owner-cli:") and "authority: BlissWork repository owner" in first["grantedBy"]
    assert await cli.run(argparse.Namespace(**ns, dry_run=False)) == 0
    again = _json_out(capsys)
    assert again["created"] is False and again["grantId"] == first["grantId"]

    assert await cli.run(argparse.Namespace(**{**ns, "expect_org_name": "Wrong Org"}, dry_run=False)) == 2
    assert await cli.run(argparse.Namespace(cmd="show", org_id=oid)) == 0
    shown = _json_out(capsys)
    assert shown["subscriptionType"] == "COMPLIMENTARY" and shown["availableSeats"] == 2 and len(shown["grants"]) == 1
