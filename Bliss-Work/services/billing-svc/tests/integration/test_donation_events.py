"""RETIRED AEIV-hosted donation checkout: applying AEIV's donation snapshots to historical `aeiv` rows.

New donations are BlissWork-owned Razorpay orders (see test_donation_payments.py). This ingestion is OFF by default
(DONATIONS_AEIV_HOSTED_SYNC_ENABLED): the autouse fixture turns it on for these rule tests, and
test_retired_hosted_sync_answers_410_by_default proves the default. Applying AEIV's donation state: the internal endpoints auth-svc calls, and the rules behind them.

What is under test is billing-svc's half of the contract in donations.md ("AEIV side"): every `donation.*`
event and every pull snapshot is the WHOLE current state with a `version` that only goes up; an older or
repeated version changes nothing; refund totals only grow; a dispute is its own state; a snapshot that
disagrees with what we recorded is refused. Nothing here is an AEIV simulator: the payloads are written
out by hand from the contract's field list. Postgres is real.
"""
from __future__ import annotations

import asyncio
import random
import uuid

import httpx
import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

TOKEN = "test-internal-token"
H = {"X-Internal-Token": TOKEN}
ORG = "11111111-1111-1111-1111-111111111111"
OTHER_ORG = "22222222-2222-2222-2222-222222222222"
MEMBER = "33333333-3333-3333-3333-333333333333"
OTHER_MEMBER = "44444444-4444-4444-4444-444444444444"
ORDER = "ord_01J8Z3TESTVEC7R0000000000Q"
PAID_AT = "2027-01-15T08:00:05.000Z"


@pytest.fixture(autouse=True)
def _internal_token(monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "internal_token", TOKEN)
    monkeypatch.setattr(settings, "donations_aeiv_hosted_sync_enabled", True)


def _internal() -> httpx.AsyncClient:
    from app.main import app

    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


def _as(user_id: str = MEMBER, org_id: str = ORG) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(user_id=user_id, org_id=org_id, roles=["member"], username="m")
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


async def _scalar(sql: str, **params):
    from app.db import get_engine

    async with get_engine().connect() as conn:
        return (await conn.execute(text(sql), params)).scalar_one()


async def _row(donation_id: str) -> dict:
    return await _scalar("SELECT row_to_json(d) FROM support_donations d WHERE id = CAST(:i AS uuid)", i=donation_id)


async def _transitions(donation_id: str) -> list[dict]:
    from app.db import get_engine

    async with get_engine().connect() as conn:
        rows = (await conn.execute(text("SELECT * FROM support_donation_transitions WHERE donation_id = CAST(:i AS uuid) ORDER BY id"),
                                   {"i": donation_id})).mappings().all()
    return [dict(r) for r in rows]


async def _create(amount="25.00", key="k", user: str = MEMBER, org: str = ORG) -> str:
    """A historical AEIV-hosted donation row (new donations can no longer be created with this provider)."""
    from app.db import get_engine

    did = str(uuid.uuid4())
    async with get_engine().begin() as conn:
        await conn.execute(text(
            "INSERT INTO support_donations (id, user_id, org_id, amount_usd, status, idempotency_key, receipt, payment_provider, currency) "
            "VALUES (CAST(:i AS uuid), CAST(:u AS uuid), CAST(:o AS uuid), :a, 'pending', :k, :r, 'aeiv', 'USD')"),
            {"i": did, "u": user, "o": org, "a": amount, "k": key, "r": f"donation_{did}"})
    return did


def snap(donation_id: str, *, status="paid", version=1, amount=2500, refunded=0, org=ORG, user=MEMBER, order=ORDER,
         ref="pay_TESTVECTOR0002", paid_at=PAID_AT, currency="USD") -> dict:
    """A snapshot exactly as the contract lists its fields."""
    return {"donation_id": donation_id, "aeiv_order_id": order, "status": status, "amount_minor": amount, "currency": currency,
            "amount_refunded_minor": refunded, "payment_reference": ref, "paid_at": paid_at,
            "organization_ref": org, "user_ref": user, "version": version}


async def apply(data: dict, *, trigger="event", etype="donation.paid", event_id="evt_1", token=TOKEN) -> dict:
    body = {"trigger": trigger, "data": data}
    if trigger == "event":
        body.update(eventId=event_id, eventType=etype)
    async with _internal() as c:
        r = await c.post("/internal/v1/billing/donations/apply", json=body, headers={"X-Internal-Token": token})
    assert r.status_code == 200, r.text
    return r.json()


# ---- authentication ------------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_every_internal_donation_route_requires_the_internal_token(db_app):
    did = await _create()
    async with _internal() as c:
        for method, path in (("GET", f"/internal/v1/billing/donations/{did}"), ("GET", "/internal/v1/billing/donations/pending"),
                             ("POST", "/internal/v1/billing/donations/apply")):
            for headers in ({}, {"X-Internal-Token": "wrong"}):
                r = await c.request(method, path, headers=headers, json={"trigger": "pull", "data": {}} if method == "POST" else None)
                assert r.status_code == 401, (method, path, headers)
    assert (await _row(did))["status"] == "pending"


@pytest.mark.asyncio
async def test_a_user_jwt_cannot_reach_the_internal_routes(db_app):
    did = await _create()
    async with _as() as c:  # a fully authenticated member, no internal token
        assert (await c.post("/internal/v1/billing/donations/apply", json={"trigger": "pull", "data": snap(did)})).status_code == 401


# ---- applying a paid event ------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_a_paid_event_completes_the_donation_and_records_what_aeiv_said(db_app):
    did = await _create()
    assert (await apply(snap(did)))["outcome"] == "applied"
    row = await _row(did)
    assert row["status"] == "completed" and row["aeiv_version"] == 1 and row["aeiv_order_id"] == ORDER
    assert row["payment_reference"] == "pay_TESTVECTOR0002" and row["completed_at"].startswith("2027-01-15T08:00:05")
    assert row["amount_refunded_minor"] == 0
    trs = await _transitions(did)
    assert [(t["from_status"], t["to_status"], t["trigger"], t["event_id"], t["aeiv_version"]) for t in trs] == \
        [("pending", "completed", "event", "evt_1", 1)]


@pytest.mark.asyncio
async def test_the_history_shows_the_applied_state(db_app):
    did = await _create()
    await apply(snap(did))
    async with _as() as c:
        body = (await c.get(f"/api/v1/billing/donations/{did}")).json()
    assert body["status"] == "completed" and body["aeivReference"] == ORDER and body["transactionReference"] == "pay_TESTVECTOR0002"


@pytest.mark.asyncio
async def test_a_duplicate_event_has_no_side_effects(db_app):
    did = await _create()
    assert (await apply(snap(did)))["outcome"] == "applied"
    before = await _row(did)
    assert (await apply(snap(did)))["outcome"] == "stale"
    assert await _row(did) == before
    assert len(await _transitions(did)) == 1


@pytest.mark.asyncio
async def test_an_older_event_never_overwrites_a_newer_state(db_app):
    did = await _create()
    await apply(snap(did, status="partially_refunded", version=2, refunded=1000), etype="donation.partially_refunded", event_id="evt_2")
    assert (await apply(snap(did, status="paid", version=1), event_id="evt_1"))["outcome"] == "stale"
    row = await _row(did)
    assert row["status"] == "partially_refunded" and row["aeiv_version"] == 2 and row["amount_refunded_minor"] == 1000


# ---- refunds and disputes -------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_refund_totals_are_cumulative_snapshots_not_deltas_and_never_decrease(db_app):
    from app.donation_metrics import SNAPSHOT_MISMATCH

    did = await _create()
    await apply(snap(did))
    await apply(snap(did, status="partially_refunded", version=2, refunded=1000), etype="donation.partially_refunded", event_id="e2")
    await apply(snap(did, status="partially_refunded", version=3, refunded=1500), etype="donation.partially_refunded", event_id="e3")
    assert (await _row(did))["amount_refunded_minor"] == 1500, "a snapshot REPLACES the total, it is not added to it"
    before = SNAPSHOT_MISMATCH._value.get()
    out = await apply(snap(did, status="partially_refunded", version=4, refunded=500), etype="donation.partially_refunded", event_id="e4")
    assert out["outcome"] == "mismatch", "a higher version that would LOWER the refund total is refused"
    row = await _row(did)
    assert row["amount_refunded_minor"] == 1500 and row["aeiv_version"] == 3
    assert SNAPSHOT_MISMATCH._value.get() == before + 1


@pytest.mark.asyncio
async def test_a_full_refund_is_refunded_with_the_whole_amount(db_app):
    did = await _create()
    await apply(snap(did))
    assert (await apply(snap(did, status="refunded", version=2, refunded=2500), etype="donation.refunded", event_id="e2"))["outcome"] == "applied"
    row = await _row(did)
    assert row["status"] == "refunded" and row["amount_refunded_minor"] == 2500


@pytest.mark.asyncio
async def test_a_dispute_is_its_own_state_not_a_refund_and_a_won_dispute_returns_to_paid(db_app):
    did = await _create()
    await apply(snap(did))
    await apply(snap(did, status="disputed", version=2), etype="donation.disputed", event_id="e2")
    row = await _row(did)
    assert row["status"] == "disputed" and row["amount_refunded_minor"] == 0
    # A refund recorded while the dispute is open: status stays disputed, the total and version go up.
    await apply(snap(did, status="disputed", version=3, refunded=700), etype="donation.disputed", event_id="e3")
    row = await _row(did)
    assert row["status"] == "disputed" and row["amount_refunded_minor"] == 700 and row["aeiv_version"] == 3
    # Won: AEIV announces it as donation.paid / partially_refunded (the money stays).
    await apply(snap(did, status="partially_refunded", version=4, refunded=700), etype="donation.paid", event_id="e4")
    assert (await _row(did))["status"] == "partially_refunded"
    assert [t["to_status"] for t in await _transitions(did)] == ["completed", "disputed", "disputed", "partially_refunded"]


@pytest.mark.asyncio
async def test_a_dispute_won_with_nothing_refunded_is_paid_again(db_app):
    did = await _create()
    await apply(snap(did))
    await apply(snap(did, status="disputed", version=2), etype="donation.disputed", event_id="e2")
    await apply(snap(did, status="paid", version=3), event_id="e3")
    row = await _row(did)
    assert row["status"] == "completed" and row["aeiv_version"] == 3


# ---- refusing what disagrees -----------------------------------------------------------------------------------

@pytest.mark.asyncio
@pytest.mark.parametrize("change", [
    {"amount": 2501}, {"org": OTHER_ORG}, {"user": OTHER_MEMBER}, {"order": "ord_SOMETHINGELSE"},
])
async def test_a_snapshot_that_disagrees_with_the_stored_donation_is_refused_and_changes_nothing(db_app, change):
    did = await _create()
    await apply(snap(did), event_id="evt_ok")
    before = await _row(did)
    out = await apply(snap(did, status="refunded", version=2, refunded=change.get("amount", 2500), **change),
                      etype="donation.refunded", event_id="evt_bad")
    assert out["outcome"] == "mismatch"
    assert await _row(did) == before and len(await _transitions(did)) == 1


@pytest.mark.asyncio
async def test_a_mismatch_before_any_payment_is_refused_too(db_app):
    did = await _create()
    assert (await apply(snap(did, amount=100)))["outcome"] == "mismatch"
    assert (await _row(did))["status"] == "pending"


@pytest.mark.asyncio
async def test_a_snapshot_for_an_unknown_donation_is_orphaned_and_creates_nothing(db_app):
    assert (await apply(snap(str(uuid.uuid4()))))["outcome"] == "orphaned"
    assert await _scalar("SELECT count(*) FROM support_donations") == 0


@pytest.mark.asyncio
async def test_an_aeiv_event_never_touches_a_legacy_razorpay_donation(db_app):
    legacy = str(uuid.uuid4())
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(text(
            "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, "
            "gateway_order_id, idempotency_key, receipt) VALUES (CAST(:id AS uuid), CAST(:org AS uuid), CAST(:u AS uuid), "
            "25, 225000, 90, 'pending', 'order_LEGACY', 'lk', 'rcpt-lk')"), {"id": legacy, "org": ORG, "u": MEMBER})
    assert (await apply(snap(legacy)))["outcome"] == "mismatch"
    row = await _row(legacy)
    assert row["status"] == "pending" and row["payment_provider"] == "razorpay" and row["aeiv_version"] == 0


@pytest.mark.asyncio
@pytest.mark.parametrize("mutate,etype", [
    (lambda s: s.update(status="failed"), "donation.paid"),                       # AEIV emits no failed
    (lambda s: s.update(status="pending", version=0), "donation.paid"),            # an event is never pending
    (lambda s: s.update(currency="INR"), "donation.paid"),
    (lambda s: s.update(amount_minor="2500"), "donation.paid"),                    # a string is not cents
    (lambda s: s.update(amount_minor=25.5), "donation.paid"),
    (lambda s: s.update(amount_refunded_minor=9999), "donation.paid"),             # more than the amount
    (lambda s: s.update(status="refunded", amount_refunded_minor=100), "donation.refunded"),  # not the whole amount
    (lambda s: s.update(status="partially_refunded", amount_refunded_minor=0), "donation.partially_refunded"),
    (lambda s: s.update(status="paid", amount_refunded_minor=100), "donation.paid"),
    (lambda s: s.update(version=0), "donation.paid"),
    (lambda s: s.update(version="1"), "donation.paid"),
    (lambda s: s.update(donation_id="not-a-uuid"), "donation.paid"),
    (lambda s: s.pop("organization_ref"), "donation.paid"),
    (lambda s: s.update(paid_at="yesterday"), "donation.paid"),
    (lambda s: None, "donation.failed"),                                            # not a supported event type
    (lambda s: None, "subscription.updated"),
])
async def test_invalid_or_unsupported_payloads_are_reported_invalid_and_change_nothing(db_app, mutate, etype):
    did = await _create()
    data = snap(did)
    mutate(data)
    out = await apply(data, etype=etype)
    assert out["outcome"] == "invalid"
    assert (await _row(did))["status"] == "pending" and await _transitions(did) == []


# ---- pull snapshots ---------------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_a_pending_pull_snapshot_records_the_order_but_never_moves_the_status(db_app):
    did = await _create()
    out = await apply(snap(did, status="pending", version=0, ref=None, paid_at=None), trigger="pull")
    assert out["outcome"] == "unchanged"
    row = await _row(did)
    assert row["status"] == "pending" and row["aeiv_order_id"] == ORDER and row["aeiv_version"] == 0
    assert await _transitions(did) == []


@pytest.mark.asyncio
async def test_a_pending_snapshot_arriving_after_a_paid_one_cannot_undo_it(db_app):
    did = await _create()
    await apply(snap(did))
    assert (await apply(snap(did, status="pending", version=0, ref=None, paid_at=None), trigger="pull"))["outcome"] == "unchanged"
    assert (await _row(did))["status"] == "completed"


@pytest.mark.asyncio
async def test_a_paid_pull_snapshot_applies_through_the_same_path_and_is_audited_as_a_pull(db_app):
    did = await _create()
    assert (await apply(snap(did), trigger="pull"))["outcome"] == "applied"
    assert (await _row(did))["status"] == "completed"
    assert [(t["trigger"], t["event_id"]) for t in await _transitions(did)] == [("pull", None)]
    # ...and the event that was missed arriving later is just a duplicate.
    assert (await apply(snap(did), event_id="evt_late"))["outcome"] == "stale"


@pytest.mark.asyncio
async def test_an_event_cannot_carry_a_pending_state_but_a_pull_can(db_app):
    did = await _create()
    pending = snap(did, status="pending", version=0, ref=None, paid_at=None)
    assert (await apply(pending, trigger="event"))["outcome"] == "invalid"
    assert (await apply(pending, trigger="pull"))["outcome"] == "unchanged"


# ---- concurrency ------------------------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_concurrent_snapshots_in_any_order_converge_on_the_highest_version(db_app):
    did = await _create()
    chain = [
        (snap(did, version=1), "donation.paid"),
        (snap(did, status="partially_refunded", version=2, refunded=500), "donation.partially_refunded"),
        (snap(did, status="partially_refunded", version=3, refunded=1000), "donation.partially_refunded"),
        (snap(did, status="disputed", version=4, refunded=1000), "donation.disputed"),
        (snap(did, status="refunded", version=5, refunded=2500), "donation.refunded"),
    ]
    for seed in range(4):
        await _reset(did)
        order = chain[:] + chain[:2]  # duplicates in the mix too
        random.Random(seed).shuffle(order)
        outs = await asyncio.gather(*[apply(d, etype=t, event_id=f"e{i}") for i, (d, t) in enumerate(order)])
        row = await _row(did)
        # Whatever the interleaving, the final state is the highest version's, and no refund total ever dropped.
        assert row["status"] == "refunded" and row["aeiv_version"] == 5 and row["amount_refunded_minor"] == 2500
        assert all(o["outcome"] in ("applied", "stale", "mismatch") for o in outs)
        refunds = [t["amount_refunded_minor"] for t in await _transitions(did)]
        assert refunds == sorted(refunds), "applied transitions are ordered by version, so refunds never go down"


async def _reset(did: str) -> None:
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(text("DELETE FROM support_donation_transitions"))
        await conn.execute(text(
            "UPDATE support_donations SET status='pending', aeiv_version=0, aeiv_order_id=NULL, payment_reference=NULL, "
            "amount_refunded_minor=0, completed_at=NULL WHERE id = CAST(:i AS uuid)"), {"i": did})


# ---- the two read routes auth-svc uses ------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_get_donation_returns_exactly_what_a_hand_over_token_needs(db_app):
    did = await _create("25.50")
    async with _internal() as c:
        r = await c.get(f"/internal/v1/billing/donations/{did}", headers=H)
        missing = await c.get(f"/internal/v1/billing/donations/{uuid.uuid4()}", headers=H)
        bad = await c.get("/internal/v1/billing/donations/not-a-uuid", headers=H)
    assert r.json() == {"id": did, "orgId": ORG, "userId": MEMBER, "provider": "aeiv", "status": "pending",
                        "amountMinor": 2550, "currency": "USD"}
    assert missing.status_code == 404 and bad.status_code == 404


@pytest.mark.asyncio
async def test_pending_list_only_returns_aeiv_pending_donations_in_the_age_window(db_app):
    from app.db import get_engine

    # one open donation per user at a time, so each of these belongs to a different user
    users = [str(uuid.uuid4()) for _ in range(4)]
    young, mid, old, paid = [await _create(key=k, user=u) for k, u in zip(("y", "m", "o", "p"), users)]
    async with get_engine().begin() as conn:
        await conn.execute(text("UPDATE support_donations SET created_at = now() - interval '2 minutes' WHERE id = CAST(:i AS uuid)"), {"i": young})
        await conn.execute(text("UPDATE support_donations SET created_at = now() - interval '2 hours' WHERE id = CAST(:i AS uuid)"), {"i": mid})
        await conn.execute(text("UPDATE support_donations SET created_at = now() - interval '45 days' WHERE id = CAST(:i AS uuid)"), {"i": old})
        await conn.execute(text("UPDATE support_donations SET created_at = now() - interval '2 hours', status = 'completed' WHERE id = CAST(:i AS uuid)"), {"i": paid})
        await conn.execute(text(
            "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, created_at, "
            "gateway_order_id, idempotency_key, receipt) VALUES (gen_random_uuid(), CAST(:org AS uuid), CAST(:u AS uuid), 5, 45000, 90, "
            "'pending', now() - interval '2 hours', 'order_L', 'lk', 'rl')"), {"org": ORG, "u": MEMBER})
    async with _internal() as c:
        r = await c.get("/internal/v1/billing/donations/pending?min_age_minutes=5&max_age_days=30", headers=H)
        wide = await c.get("/internal/v1/billing/donations/pending?min_age_minutes=1&max_age_days=60", headers=H)
        invalid = await c.get("/internal/v1/billing/donations/pending?min_age_minutes=0", headers=H)
    assert [d["id"] for d in r.json()["donations"]] == [mid], "not too young, not abandoned, not paid, not legacy"
    assert {d["id"] for d in wide.json()["donations"]} == {young, mid, old}
    assert invalid.status_code == 422


# ---- database invariants (a bug in code cannot violate them) --------------------------------------------------------

@pytest.mark.asyncio
async def test_the_database_itself_refuses_an_overlarge_refund_and_a_non_usd_aeiv_donation(db_app):
    from app.db import get_engine
    from sqlalchemy.exc import IntegrityError

    did = await _create()
    for sql in ("UPDATE support_donations SET amount_refunded_minor = amount_minor + 1",
                "UPDATE support_donations SET amount_refunded_minor = -1",
                "UPDATE support_donations SET currency = 'INR'",
                "UPDATE support_donations SET payment_provider = 'stripe'",
                "UPDATE support_donations SET status = 'weird'"):
        with pytest.raises(IntegrityError):
            async with get_engine().begin() as conn:
                await conn.execute(text(sql))
    assert (await _row(did))["status"] == "pending"


@pytest.mark.asyncio
async def test_retired_hosted_sync_answers_410_by_default(db_app, monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "donations_aeiv_hosted_sync_enabled", False)
    did = await _create()
    async with _internal() as c:
        apply_r = await c.post("/internal/v1/billing/donations/apply", headers=H,
                               json={"trigger": "event", "eventId": "e", "eventType": "donation.paid", "data": snap(did)})
        pending_r = await c.get("/internal/v1/billing/donations/pending", headers=H)
    assert apply_r.status_code == 410 and pending_r.status_code == 410
    assert (await _row(did))["status"] == "pending"
