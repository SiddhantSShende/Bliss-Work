"""Subscription confirmation from AEIV, end to end through the signed webhook against a REAL Postgres.

Authentic is not the same as paid. An event that is correctly signed can still describe a subscription nobody paid
for, an inconsistent one, or one that belongs to someone else. These tests pin that BlissWork activates, extends and
enforces access only from verified payment evidence, validates organisation / plan / seats / interval / period /
amount / currency, and that no browser redirect, pending, unpaid, failed or incomplete state ever grants access.
"""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

import pytest

from tests.integration.test_aeiv_billing import _principal, as_user, env  # noqa: F401  (shared fixtures)

pytestmark = pytest.mark.integration
D = timedelta


def now():
    return datetime.now(timezone.utc)


async def send(e, oid, etype="subscription.activated", *, version=1, start=None, end=None, **kw):
    s0 = start or now()
    snap = e.sim.snapshot(oid, version=version, start=s0, end=end or s0 + D(days=30), **kw)
    return snap, await e.post(e.sim.event(etype, snap))


async def event_status(e, event_id):
    return (await e.q("SELECT processing_status AS s, error FROM billing_events WHERE event_id=:i", i=event_id))[0]


async def ledger(e, oid):
    return await e.q("SELECT * FROM subscription_payments WHERE org_id=:o ORDER BY id", o=oid)


async def pristine(e, oid):
    s = await e.sub(oid)
    assert s["aeiv_subscription_id"] is None and s["payment_verified_subscription_id"] is None
    assert s["subscription_status"] == "TRIAL_ACTIVE" and s["member_limit"] == 9 and s["grants_access"] is False
    assert await ledger(e, oid) == []


# ── a valid, paid confirmation activates ───────────────────────────────────────────────────────────

async def test_a_valid_signed_payment_confirmation_activates_and_records_the_payment(env):  # noqa: F811
    oid = await env.org()
    snap, r = await send(env, oid, qty=12, payment={"reference": "pay_X1", "amount_minor": 3540, "currency": "USD", "invoice_number": "INV-7"})
    assert r.status_code == 200
    s = await env.sub(oid)
    assert (s["subscription_status"], s["member_limit"], s["plan_type"]) == ("ACTIVE", 12, "monthly")
    assert s["payment_verified_subscription_id"] == "sub_A" and s["last_payment_reference"] == "pay_X1"
    (p,) = await ledger(env, oid)
    assert (p["payment_reference"], p["quantity"], p["plan_type"], p["currency"], p["amount_minor"], p["invoice_number"]) == \
        ("pay_X1", 12, "monthly", "USD", 3540, "INV-7")


async def test_annual_confirmation_sets_a_year_and_the_seat_count(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    await send(env, oid, plan="annual", qty=25, start=s0, end=s0 + D(days=365))
    s = await env.sub(oid)
    assert (s["plan_type"], s["member_limit"], s["subscription_status"]) == ("annual", 25, "ACTIVE")
    assert s["current_period_end"] > s0 + D(days=364)


# ── pending / unpaid / failed / incomplete never grant access, whatever period they carry ───────────

@pytest.mark.parametrize("status", ["pending", "created", "incomplete", "unpaid", "payment_failed", "failed", "authenticated"])
async def test_an_unpaid_state_with_a_future_period_end_grants_nothing(env, status):  # noqa: F811
    oid = await env.org()
    snap, r = await send(env, oid, status=status, grants=False, qty=50, payment={"reference": "pay_Z"})
    assert r.status_code == 200
    await pristine(env, oid)                                       # nothing about it reached the subscription record
    got = await event_status(env, (await env.q("SELECT event_id FROM billing_events"))[0]["event_id"])
    assert got["s"] == "processed" and "not entitled" in got["error"]


async def test_grants_access_without_payment_evidence_grants_nothing(env):  # noqa: F811
    oid = await env.org()
    snap = env.sim.snapshot(oid, start=now(), end=now() + D(days=30)) | {}
    snap.pop("payment")                                            # AEIV says "active, grants access" but sends no payment
    assert (await env.post(env.sim.event("subscription.activated", snap))).status_code == 200
    await pristine(env, oid)


async def test_an_active_snapshot_whose_grants_access_is_false_grants_nothing(env):  # noqa: F811
    oid = await env.org()
    await send(env, oid, grants=False)
    await pristine(env, oid)


async def test_a_contradiction_between_status_and_grants_access_is_a_conflict_nobody_applies(env):  # noqa: F811
    oid = await env.org()
    _, r = await send(env, oid, status="pending", grants=True)
    assert r.status_code == 200
    ev = (await env.q("SELECT event_id, processing_status, error FROM billing_events"))[0]
    assert ev["processing_status"] == "conflict" and "contradictory" in ev["error"]
    await pristine(env, oid)


async def test_a_pending_checkout_never_blocks_the_real_subscription_that_follows(env):  # noqa: F811
    oid = await env.org()
    await send(env, oid, status="pending", grants=False, sub="sub_PENDING")
    await send(env, oid, sub="sub_REAL", version=1, qty=15)
    s = await env.sub(oid)
    assert (s["aeiv_subscription_id"], s["subscription_status"], s["member_limit"]) == ("sub_REAL", "ACTIVE", 15)


async def test_a_failed_first_renewal_never_creates_access_for_an_unknown_subscription(env):  # noqa: F811
    oid = await env.org()
    await send(env, oid, "subscription.payment_failed", status="past_due", sub="sub_UNKNOWN")
    await pristine(env, oid)


# ── invalid payloads: authentic but inconsistent ───────────────────────────────────────────────────

@pytest.mark.parametrize("bad", [
    {"qty": 0}, {"qty": 10_001}, {"plan": "weekly"}, {"plan": "trial"},
    {"end": ...},   # placeholder, replaced below
])
async def test_inconsistent_snapshots_are_refused_and_change_nothing(env, bad):  # noqa: F811
    if "end" in bad:
        bad = {"end": now() + D(days=3)}                          # a 3-day "monthly" period
    oid = await env.org()
    snap, r = await send(env, oid, **bad)
    assert r.status_code == 200                                    # never a 4xx: AEIV must not park it as dead
    ev = (await env.q("SELECT processing_status AS s, error FROM billing_events"))[0]
    assert ev["s"] == "conflict" and ev["error"].startswith("invalid snapshot")
    await pristine(env, oid)


async def test_the_sku_must_agree_with_the_plan_and_the_currency_must_be_iso(env):  # noqa: F811
    oid = await env.org()
    await send(env, oid, sku="BLISS_SEAT_ANNUAL")                  # sku says annual, plan says monthly
    await send(env, oid, version=2, currency="dollars")
    assert {r["s"] for r in await env.q("SELECT processing_status AS s FROM billing_events")} == {"conflict"}
    await pristine(env, oid)


async def test_a_payment_whose_amount_or_currency_disagrees_with_the_subscription_is_refused(env):  # noqa: F811
    oid = await env.org()
    await send(env, oid, payment={"reference": "pay_Q", "amount_minor": 1, "currency": "USD"})
    await send(env, oid, version=2, payment={"reference": "pay_R", "amount_minor": 3540, "currency": "EUR"})
    assert {r["s"] for r in await env.q("SELECT processing_status AS s FROM billing_events")} == {"conflict"}
    await pristine(env, oid)


# ── idempotency / replay ───────────────────────────────────────────────────────────────────────────

async def test_a_duplicate_confirmation_records_one_payment_and_changes_nothing_twice(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    snap = env.sim.snapshot(oid, qty=10, start=s0, end=s0 + D(days=30))
    ev = env.sim.event("subscription.activated", snap)
    assert (await env.post(ev)).status_code == 200
    before = await env.sub(oid)
    assert (await env.post(ev)).status_code == 200
    assert await env.sub(oid) == before and len(await ledger(env, oid)) == 1 and await env.n_events() == 1


async def test_the_same_payment_delivered_under_a_new_event_id_is_recorded_once(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    await send(env, oid, start=s0, payment={"reference": "pay_SAME", "amount_minor": 3540, "currency": "USD"})
    await send(env, oid, "subscription.updated", version=2, start=s0, payment={"reference": "pay_SAME", "amount_minor": 3540, "currency": "USD"})
    assert [p["payment_reference"] for p in await ledger(env, oid)] == ["pay_SAME"]
    assert (await env.sub(oid))["last_event_version"] == 2


async def test_an_older_version_never_overwrites_a_newer_one(env):  # noqa: F811
    oid = await env.org()
    await send(env, oid, version=2, qty=20)
    await send(env, oid, "subscription.updated", version=1, qty=5)
    assert (await env.sub(oid))["member_limit"] == 20


# ── time can only be added against fresh payment evidence ──────────────────────────────────────────

async def test_a_verified_subscription_cannot_be_extended_by_an_event_without_a_new_payment(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    await send(env, oid, start=s0)
    before = (await env.sub(oid))["current_period_end"]
    snap = env.sim.snapshot(oid, version=2, start=s0 + D(days=30), end=s0 + D(days=60)) | {}
    snap.pop("payment")
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    assert (await env.sub(oid))["current_period_end"] == before
    ev = (await env.q("SELECT processing_status AS s FROM billing_events ORDER BY received_at DESC LIMIT 1"))[0]
    assert ev["s"] == "conflict"


async def test_a_renewal_with_a_new_payment_extends_the_period_and_adds_a_ledger_row(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    await send(env, oid, start=s0, payment={"reference": "pay_1", "amount_minor": 3540, "currency": "USD"})
    await send(env, oid, "subscription.renewed", version=2, start=s0 + D(days=30), end=s0 + D(days=60),
               payment={"reference": "pay_2", "amount_minor": 3540, "currency": "USD"})
    s = await env.sub(oid)
    assert s["current_period_end"] > s0 + D(days=59) and s["last_payment_reference"] == "pay_2"
    assert [p["payment_reference"] for p in await ledger(env, oid)] == ["pay_1", "pay_2"]


# ── seats ──────────────────────────────────────────────────────────────────────────────────────────

async def test_seats_come_only_from_a_verified_snapshot_and_can_shrink_without_removing_anyone(env):  # noqa: F811
    oid = await env.org()
    await send(env, oid, qty=30)
    await send(env, oid, "subscription.updated", version=2, qty=12)
    s = await env.sub(oid)
    assert s["member_limit"] == 12 and s["subscription_status"] == "ACTIVE"


# ── expiry: the paid period is enforced from stored facts and the clock ────────────────────────────

async def test_access_ends_after_the_paid_period_and_recovery_window_if_nothing_renews_it(env):  # noqa: F811
    from app.billing import entitlement

    oid = await env.org()
    s0 = now()
    await send(env, oid, start=s0, end=s0 + D(days=30))
    async with env.engine.begin() as c:
        from app import service
        await service.set_bypass_rls(c)
        within = await entitlement.get_entitlement(c, oid, s0 + D(days=20))
        due = await entitlement.get_entitlement(c, oid, s0 + D(days=31))
        late = await entitlement.get_entitlement(c, oid, s0 + D(days=33))
    assert within.access and within.status.value in ("ACTIVE", "RENEWAL_DUE")
    assert due.access and due.status.value == "PAYMENT_PENDING"        # 48 h recovery window
    assert not late.access and late.status.value == "SUSPENDED"


async def test_an_unverified_subscription_row_confers_no_paid_period_even_with_a_future_end(env):  # noqa: F811
    """A row that holds an AEIV subscription and a future period but NO verified payment (legacy / hand-edited)."""
    from app import service
    from app.billing import entitlement

    oid = await env.org()
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        from sqlalchemy import text
        await c.execute(text("UPDATE organization_subscriptions SET aeiv_subscription_id='sub_X', aeiv_status='active', "
                             "grants_access=true, current_period_end=now()+interval '300 days', "
                             "trial_ends_at=now()-interval '10 days' WHERE org_id=:o"), {"o": oid})
        e = await entitlement.get_entitlement(c, oid)
    assert not e.access and e.status.value in ("SUSPENDED", "DELETION_PENDING") and e.paid is False


async def test_a_verified_subscription_whose_aeiv_grants_access_turns_false_gets_no_new_access(env):  # noqa: F811
    from app import service
    from app.billing import entitlement

    oid = await env.org()
    s0 = now()
    await send(env, oid, start=s0, end=s0 + D(days=30))
    await send(env, oid, "subscription.updated", version=2, start=s0, end=s0 + D(days=30), status="past_due", grants=False)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        during = await entitlement.get_entitlement(c, oid, s0 + D(days=5))
        after = await entitlement.get_entitlement(c, oid, s0 + D(days=33))
    assert during.status.value == "PAST_DUE" and during.access        # the time it paid for still counts
    assert not after.access                                           # and nothing beyond it


# ── tenant isolation ───────────────────────────────────────────────────────────────────────────────

async def test_a_confirmation_for_one_organisation_never_touches_another(env):  # noqa: F811
    a, b = await env.org(), await env.org()
    await send(env, a, sub="sub_OF_A", qty=40)
    await pristine(env, b)
    assert (await env.sub(a))["member_limit"] == 40


async def test_one_aeiv_subscription_cannot_be_claimed_by_a_second_organisation(env):  # noqa: F811
    a, b = await env.org(), await env.org()
    await send(env, a, sub="sub_SHARED", qty=10)
    _, r = await send(env, b, sub="sub_SHARED", qty=500)
    assert r.status_code == 200
    ev = (await env.q("SELECT processing_status AS s, error FROM billing_events WHERE org_id=:o", o=b))[0]
    assert ev["s"] == "conflict" and "another organization" in ev["error"]
    await pristine(env, b)


# ── a browser redirect / client-side success can never activate anything ────────────────────────────

async def test_returning_from_checkout_with_a_success_marker_activates_nothing(env, as_user):  # noqa: F811
    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.get("/auth/billing/status?billing=return&status=success&paid=true&plan=annual&seats=500")
    assert r.status_code == 200 and r.json()["status"] == "TRIAL_ACTIVE"
    await pristine(env, oid)


async def test_the_refresh_endpoint_applies_only_what_aeiv_signs_and_attests(env, as_user):  # noqa: F811
    """`/auth/billing/refresh` (the return page's call) pulls AEIV's snapshot through the same validation path."""
    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    s0 = now()
    env.sim.subs[oid] = env.sim.snapshot(oid, status="pending", grants=False, start=s0, end=s0 + D(days=30)) | {"payment": {"reference": "pay_NOPE"}}
    r = await env.client.post("/auth/billing/refresh")
    assert r.status_code == 200
    await pristine(env, oid)
    env.sim.subs[oid] = env.sim.snapshot(oid, version=2, qty=7, start=s0, end=s0 + D(days=30))
    assert (await env.client.post("/auth/billing/refresh")).status_code == 200
    s = await env.sub(oid)
    assert (s["subscription_status"], s["member_limit"]) == ("ACTIVE", 7) and len(await ledger(env, oid)) == 1
