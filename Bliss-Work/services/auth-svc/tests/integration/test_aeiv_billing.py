"""AEIV webhook receiver, inbox, reconciliation and snapshot-on-return against a
REAL Postgres, driven by the in-repo AEIV simulator (tests/aeiv_sim.py).

Proves BlissWork's half only: an end-to-end run against the real AEIV needs the
shared secrets and AEIV's deployment."""
from __future__ import annotations

import time
import uuid
from datetime import datetime, timedelta, timezone
from types import SimpleNamespace

import httpx
import pytest
import pytest_asyncio
from sqlalchemy import text

from app import service
from app.billing import aeiv_client, entitlement, events, lifecycle, reconcile
from app.config import settings
from tests.aeiv_sim import API_KID, API_SECRET, EVENT_KID, EVENT_SECRET, AeivSim

pytestmark = pytest.mark.integration
URL = "/v1/integrations/aeiv/billing/webhook"
D = timedelta


@pytest_asyncio.fixture
async def env(sa_engine, monkeypatch):
    from app.main import app
    from app.billing import scheduler
    from app.routes import aeiv_webhook, billing as billing_routes

    for mod in (events, reconcile, scheduler, aeiv_webhook, billing_routes):
        monkeypatch.setattr(mod, "engine", sa_engine)
    monkeypatch.setattr(settings, "aeiv_event_secrets", f"{EVENT_KID}:{EVENT_SECRET}")
    monkeypatch.setattr(settings, "aeiv_api_secrets", f"{API_KID}:{API_SECRET}")
    async with sa_engine.begin() as c:  # fresh inbox per test (event ids restart at 1)
        await service.set_bypass_rls(c)
        for t in ("subscription_seat_requests", "subscription_payments", "billing_events", "billing_feed_checkpoints", "billing_feed_replay", "organization_deletion_jobs", "subscription_transitions", "billing_handover_tokens",
                  "billing_notifications", "organization_subscriptions", "complimentary_grants"):  # subs before grants (FK)
            await c.execute(text(f"DELETE FROM {t}"))
        await c.execute(text("DELETE FROM outbox WHERE payload->>'type' = 'billing.notice'"))
    sim = AeivSim()
    aeiv_client.set_transport(sim.transport())
    client = httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")

    async def org() -> str:
        oid = str(uuid.uuid4())
        async with sa_engine.begin() as c:
            await service.set_bypass_rls(c)
            await c.execute(text("INSERT INTO orgs (id,name,slug) VALUES (:i,'Acme',:s)"), {"i": oid, "s": f"a-{oid}"})
            await entitlement.create_trial(c, oid)
        return oid

    async def q(sql: str, **p):
        async with sa_engine.begin() as c:
            await service.set_bypass_rls(c)
            return (await c.execute(text(sql), p)).mappings().all()

    async def sub(oid: str):
        return (await q("SELECT * FROM organization_subscriptions WHERE org_id=:o", o=oid))[0]

    async def post(env_, **kw):
        raw, headers = sim.sign(env_, **kw)
        return await client.post(URL, content=raw, headers=headers)

    async def n_events() -> int:
        return (await q("SELECT count(*) AS n FROM billing_events"))[0]["n"]

    yield SimpleNamespace(sim=sim, client=client, org=org, q=q, sub=sub, post=post, n_events=n_events, engine=sa_engine)
    aeiv_client.set_transport(None)
    await client.aclose()
    # The harness re-applies EVERY migration to this persistent database before each test; 0043 narrows the hand-over
    # `purpose` CHECK to checkout|manage, which an `add_seats` row left behind would violate (production applies each file once).
    async with sa_engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("DELETE FROM subscription_seat_requests"))
        await c.execute(text("DELETE FROM billing_handover_tokens WHERE purpose = 'add_seats'"))


def now():
    return datetime.now(timezone.utc)


async def activate(e, oid, **kw):
    s = now()
    snap = e.sim.snapshot(oid, start=s, end=s + D(days=30), **kw)
    r = await e.post(e.sim.event("subscription.activated", snap | {"payment": {"reference": "pay_1"}}))
    assert r.status_code == 200
    return snap


async def test_monthly_activation_sets_limit_dates_and_state(env):
    oid = await env.org()
    await activate(env, oid, qty=12)
    s = await env.sub(oid)
    assert s["subscription_status"] == "ACTIVE" and s["member_limit"] == 12 and s["plan_type"] == "monthly"
    assert s["grants_access"] and s["last_payment_reference"] == "pay_1" and s["last_event_version"] == 1
    assert s["current_period_end"] > now() + D(days=29)


async def test_annual_activation(env):
    oid = await env.org()
    s0 = now()
    snap = env.sim.snapshot(oid, plan="annual", qty=25, start=s0, end=s0 + D(days=365))
    assert (await env.post(env.sim.event("subscription.activated", snap))).status_code == 200
    s = await env.sub(oid)
    assert s["plan_type"] == "annual" and s["member_limit"] == 25 and s["subscription_status"] == "ACTIVE"


@pytest.mark.parametrize("case", ["bad_sig", "tampered", "wrong_key", "stale_t", "unknown_kid"])
async def test_bad_signatures_get_401_and_store_nothing(env, case):
    oid = await env.org()
    s0 = now()
    ev = env.sim.event("subscription.activated", env.sim.snapshot(oid, start=s0, end=s0 + D(days=30)))
    raw, h = env.sim.sign(ev)
    if case == "bad_sig":
        h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    elif case == "tampered":
        raw = raw.replace(b'"quantity":10', b'"quantity":99')
    elif case == "wrong_key":
        raw, h = env.sim.sign(ev, secret="x" * 40)
    elif case == "stale_t":
        raw, h = env.sim.sign(ev, t=int(time.time()) - 400)
    else:
        h["X-AEIV-Key-Id"] = "nope"
    r = await env.client.post(URL, content=raw, headers=h)
    assert r.status_code == 401 and r.json() == {"error": "unauthorized"}
    assert await env.n_events() == 0 and (await env.sub(oid))["subscription_status"] == "TRIAL_ACTIVE"


async def test_duplicate_event_is_a_noop_200(env):
    oid = await env.org()
    s0 = now()
    ev = env.sim.event("subscription.activated", env.sim.snapshot(oid, qty=10, start=s0, end=s0 + D(days=30)))
    assert (await env.post(ev)).status_code == 200
    before = await env.sub(oid)
    assert (await env.post(ev)).status_code == 200
    assert await env.n_events() == 1 and (await env.sub(oid))["updated_at"] == before["updated_at"]


async def test_out_of_order_events_converge_and_old_one_is_stale(env):
    oid = await env.org()
    s0 = now()
    v1 = env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, qty=10, start=s0, end=s0 + D(days=30)))
    v2 = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=14, start=s0, end=s0 + D(days=30)))
    await env.post(v2)          # newer arrives first
    await env.post(v1)          # delayed older one
    s = await env.sub(oid)
    assert s["member_limit"] == 14 and s["last_event_version"] == 2
    assert (await env.q("SELECT processing_status AS p FROM billing_events WHERE event_id=:i", i=v1["id"]))[0]["p"] == "stale"


async def test_unknown_organization_is_orphaned_but_answered_200(env):
    s0 = now()
    ev = env.sim.event("subscription.activated", env.sim.snapshot(str(uuid.uuid4()), start=s0, end=s0 + D(days=30)))
    assert (await env.post(ev)).status_code == 200
    assert (await env.q("SELECT processing_status AS p FROM billing_events"))[0]["p"] == "orphaned"
    ev2 = env.sim.event("subscription.activated", env.sim.snapshot("not-a-uuid", start=s0, end=s0 + D(days=30)))
    assert (await env.post(ev2)).status_code == 200


async def test_second_live_subscription_is_a_conflict_and_never_overwrites(env):
    oid = await env.org()
    await activate(env, oid, qty=10)
    s0 = now()
    other = env.sim.event("subscription.activated", env.sim.snapshot(oid, sub="sub_B", qty=50, start=s0, end=s0 + D(days=30)))
    assert (await env.post(other)).status_code == 200
    s = await env.sub(oid)
    assert s["aeiv_subscription_id"] == "sub_A" and s["member_limit"] == 10
    assert (await env.q("SELECT processing_status AS p FROM billing_events WHERE event_id=:i", i=other["id"]))[0]["p"] == "conflict"


async def test_ended_subscription_is_replaced_and_versions_reset(env):
    oid = await env.org()
    s0 = now()
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=7, qty=10, start=s0 - D(days=60), end=s0 - D(days=30))))
    await env.post(env.sim.event("subscription.expired", env.sim.snapshot(oid, version=8, status="expired", grants=False, start=s0 - D(days=60), end=s0 - D(days=30))))
    new = env.sim.event("subscription.activated", env.sim.snapshot(oid, sub="sub_B", version=1, qty=20, start=s0, end=s0 + D(days=30)))
    await env.post(new)
    s = await env.sub(oid)
    assert s["aeiv_subscription_id"] == "sub_B" and s["member_limit"] == 20 and s["last_event_version"] == 1
    assert s["subscription_status"] == "ACTIVE"


async def test_failed_payment_past_due_keeps_access_until_suspension(env):
    oid = await env.org()
    s0 = now()
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0 - D(days=29), end=s0 + D(days=1))))
    await env.post(env.sim.event("subscription.payment_failed", env.sim.snapshot(oid, version=2, status="past_due", start=s0 - D(days=29), end=s0 + D(days=1))))
    s = await env.sub(oid)
    assert s["subscription_status"] == "PAST_DUE"
    async with env.engine.begin() as c:
        await service.set_org_guc(c, oid)
        assert (await entitlement.get_entitlement(c, oid)).access


async def test_renewal_extends_period(env):
    oid = await env.org()
    s0 = now()
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0 - D(days=25), end=s0 + D(days=5))))
    assert (await env.sub(oid))["subscription_status"] in ("ACTIVE", "RENEWAL_DUE")   # reminder window is 3 days (was 7)
    await env.post(env.sim.event("subscription.renewed", env.sim.snapshot(oid, version=2, start=s0 + D(days=5), end=s0 + D(days=35),
                                                                        payment={"reference": "pay_2"})))
    s = await env.sub(oid)
    assert s["subscription_status"] == "ACTIVE" and s["last_payment_reference"] == "pay_2"


async def test_renewal_during_suspension_restores_and_cancels_deletion(env):
    oid = await env.org()
    s0 = now()
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, start=s0 - D(days=33), end=s0 - D(days=3))))
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await lifecycle.recompute(c, oid, trigger="test")
    assert (await env.sub(oid))["subscription_status"] == "SUSPENDED"
    assert (await env.q("SELECT status FROM organization_deletion_jobs WHERE org_id=:o", o=oid))[0]["status"] == "scheduled"
    await env.post(env.sim.event("subscription.renewed", env.sim.snapshot(oid, version=2, start=s0 - D(days=3), end=s0 + D(days=27))))
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE"
    assert (await env.q("SELECT status FROM organization_deletion_jobs WHERE org_id=:o", o=oid))[0]["status"] == "cancelled"


async def test_refund_is_recorded_without_changing_state(env):
    oid = await env.org()
    await activate(env, oid)
    s0 = now()
    r = env.sim.event("subscription.refunded", env.sim.snapshot(oid, version=2, start=s0, end=s0 + D(days=30)))
    assert (await env.post(r)).status_code == 200
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE"


async def test_missed_webhooks_are_recovered_through_the_event_feed(env):
    oid = await env.org()
    s0 = now()
    env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, qty=10, start=s0, end=s0 + D(days=30)))  # never POSTed
    # (a seat DECREASE: a quantity can only rise through a correlated seat purchase or a renewal, never from a bare update)
    env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=8, start=s0, end=s0 + D(days=30)))
    assert await reconcile.pull_events() == 2
    s = await env.sub(oid)
    assert s["member_limit"] == 8 and s["subscription_status"] == "ACTIVE"
    assert await reconcile.pull_events() == 0           # idempotent
    assert env.sim.bad_signature_seen == 0              # our pull signatures verify under Appendix A rules


async def test_snapshot_on_return_applies_through_the_same_path(env):
    oid = await env.org()
    s0 = now()
    env.sim.event("subscription.activated", env.sim.snapshot(oid, version=3, qty=11, start=s0, end=s0 + D(days=30)), record=True)
    out = await reconcile.pull_snapshot(oid)
    assert out and out.status == "processed"
    assert (await env.sub(oid))["member_limit"] == 11
    again = await reconcile.pull_snapshot(oid)
    assert again.status in ("processed", "stale")        # idempotent
    assert (await env.sub(oid))["member_limit"] == 11


async def test_store_failure_answers_503_but_processing_failure_answers_200(env, monkeypatch):
    oid = await env.org()
    s0 = now()
    ev = env.sim.event("subscription.activated", env.sim.snapshot(oid, start=s0, end=s0 + D(days=30)))

    async def boom(*a, **k):
        raise RuntimeError("db down")

    monkeypatch.setattr(events, "store_event", boom)
    assert (await env.post(ev)).status_code == 503
    monkeypatch.undo()
    # restore fixture patches after undo
    from app.routes import aeiv_webhook, billing as billing_routes
    for mod in (events, reconcile, aeiv_webhook, billing_routes):
        monkeypatch.setattr(mod, "engine", env.engine)
    monkeypatch.setattr(settings, "aeiv_event_secrets", f"{EVENT_KID}:{EVENT_SECRET}")

    real = events._apply
    monkeypatch.setattr(events, "_apply", boom)
    assert (await env.post(ev)).status_code == 200      # stored; processing failure is not AEIV's problem
    row = (await env.q("SELECT processing_status AS p, retry_count AS r FROM billing_events"))[0]
    assert row["p"] == "failed" and row["r"] >= 1
    monkeypatch.setattr(events, "_apply", real)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE billing_events SET next_retry_at = now() - interval '1 minute'"))
    assert await events.process_pending() == 1           # worker retries and succeeds
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE"


async def test_signed_but_unparseable_body_is_stored_and_answered_200(env):
    ev = {"id": "evt_" + "9" * 26, "type": "subscription.activated"}
    raw, h = env.sim.sign(ev, body="{not json")
    r = await env.client.post(URL, content=raw, headers=h)
    assert r.status_code == 200 and await env.n_events() == 1


# ── hand-over (Upgrade / Manage / Renew) ────────────────────────────────────
async def _principal(env, oid: str, *, admin: bool):
    from app.security.auth_dep import Principal

    uid = str(uuid.uuid4())
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("INSERT INTO users (id, org_id, username, password_hash) VALUES (:i,:o,:u,'x')"),
                        {"i": uid, "o": oid, "u": f"u-{uid[:8]}"})
        rid = (await c.execute(text("SELECT id FROM roles WHERE name=:n"), {"n": "org_admin" if admin else "member"})).scalar()
        await c.execute(text("INSERT INTO user_roles (user_id, role_id, org_id) VALUES (:u,:r,:o)"), {"u": uid, "r": rid, "o": oid})
    return Principal(user_id=uid, org_id=oid, roles=["org_admin"] if admin else ["member"], username="u", sid=None)


@pytest_asyncio.fixture
async def as_user(env, monkeypatch):
    from app.main import app
    from app.security.auth_dep import get_principal

    monkeypatch.setattr(service, "user_dto", lambda conn, uid, **k: _fake_user())
    monkeypatch.setattr(settings, "blisswork_app_url", "https://app.example.test")

    def use(p):
        app.dependency_overrides[get_principal] = lambda: p

    yield use
    app.dependency_overrides.clear()


async def _fake_user():
    return SimpleNamespace(email="admin@acme.test")


def _claims(url: str):
    import base64
    import json

    tok = url.split("session=")[1]
    v, payload, sig = tok.split(".")
    pad = "=" * (-len(payload) % 4)
    return json.loads(base64.urlsafe_b64decode(payload + pad)), tok


@pytest.mark.parametrize("purpose,path", [("checkout", "/billing/blisswork?"), ("manage", "/billing/blisswork/manage?")])
async def test_admin_gets_a_signed_handover_url_and_it_is_audited(env, as_user, purpose, path):
    from app.billing import signing

    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": purpose})
    assert r.status_code == 200, r.text
    url = r.json()["url"]
    assert url.startswith("https://aeivinternational.com" + path)
    claims, tok = _claims(url)
    assert claims["purpose"] == purpose and claims["org_id"] == oid and claims["kid"] == API_KID
    assert claims["exp"] - claims["iat"] == 600 and claims["admin_email"] == "admin@acme.test"
    assert claims["return_url"] == "https://app.example.test/app/settings/billing?billing=return"
    expected = signing.mint_handover_token({k: v for k, v in claims.items() if k not in ("v", "kid")}, API_KID, API_SECRET)
    assert tok == expected                                           # signed with the first API key
    rows = await env.q("SELECT purpose, org_id::text AS o, jti FROM billing_handover_tokens")
    assert rows[0]["purpose"] == purpose and rows[0]["o"] == oid and rows[0]["jti"] == claims["jti"]


async def test_non_admin_member_cannot_get_a_handover(env, as_user):
    oid = await env.org()
    as_user(await _principal(env, oid, admin=False))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "checkout"})
    assert r.status_code == 403
    assert (await env.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


async def test_forged_admin_claim_is_rejected_by_the_database_check(env, as_user):
    from app.security.auth_dep import Principal

    oid = await env.org()
    member = await _principal(env, oid, admin=False)
    as_user(Principal(user_id=member.user_id, org_id=oid, roles=["org_admin"], username="u"))  # token says admin, DB says member
    r = await env.client.post("/auth/billing/handover", json={"purpose": "manage"})
    assert r.status_code == 403


async def test_suspended_org_admin_can_still_reach_the_handover_and_status(env, as_user):
    oid = await env.org()
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET trial_ends_at = now() - interval '4 days' WHERE org_id=:o"), {"o": oid})
    as_user(await _principal(env, oid, admin=True))
    assert (await env.client.post("/auth/billing/handover", json={"purpose": "checkout"})).status_code == 200
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["access"] is False and st["status"] == "SUSPENDED" and st["billedBy"] == "AEIV Global"


async def test_member_status_view_is_minimal(env, as_user):
    oid = await env.org()
    as_user(await _principal(env, oid, admin=False))
    st = (await env.client.get("/auth/billing/status")).json()
    assert set(st) == {"status", "access", "isAdmin"}


async def test_return_refresh_pulls_aeiv_snapshot_server_side(env, as_user):
    oid = await env.org()
    s0 = now()
    env.sim.event("subscription.activated", env.sim.snapshot(oid, version=2, qty=18, start=s0, end=s0 + D(days=30)))  # event never delivered
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/refresh")
    assert r.status_code == 200 and r.json()["applied"] is True
    assert (await env.sub(oid))["member_limit"] == 18
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["status"] == "ACTIVE" and st["memberLimit"] == 18 and st["periodStart"] and st["periodEnd"]


async def test_handover_without_configured_keys_is_503(env, as_user, monkeypatch):
    oid = await env.org()
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "checkout"})
    # A machine-readable code, so the UI can say "billing isn't set up" rather than "try again".
    assert r.status_code == 503 and r.json()["error"]["code"] == "BILLING_NOT_CONFIGURED"
    assert (await env.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


# ── complimentary grants vs AEIV (owner-authorized, no payment) ─────────────
async def _grant_comp(env, oid: str, *, seats: int = 10) -> str:
    from app.billing import complimentary

    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        g, _ = await complimentary.grant(c, org_id=oid, seats=seats, granted_by="platform-owner-cli:test",
                                         reason="Owner-authorized complimentary annual subscription.")
    return g.id


async def test_a_live_complimentary_grant_is_not_overwritten_by_an_aeiv_event(env):
    oid = await env.org()
    gid = await _grant_comp(env, oid)
    s0 = now()
    r = await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, qty=3, start=s0, end=s0 + D(days=30))))
    assert r.status_code == 200                                      # AEIV is never given a 4xx to park
    ev = (await env.q("SELECT processing_status, error FROM billing_events"))[0]
    assert ev["processing_status"] == "conflict" and gid in ev["error"]
    s = await env.sub(oid)
    assert s["member_limit"] == 10 and s["aeiv_subscription_id"] is None and str(s["complimentary_grant_id"]) == gid
    assert s["subscription_status"] == "ACTIVE"


async def test_a_paid_subscription_takes_over_once_the_grant_has_ended(env):
    oid = await env.org()
    gid = await _grant_comp(env, oid)
    await env.q("UPDATE organization_subscriptions SET current_period_end = now() - interval '1 day' WHERE org_id=:o RETURNING 1", o=oid)
    s0 = now()
    r = await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, qty=25, start=s0, end=s0 + D(days=30))))
    assert r.status_code == 200
    s = await env.sub(oid)
    assert s["aeiv_subscription_id"] == "sub_A" and s["member_limit"] == 25 and s["complimentary_grant_id"] is None
    assert s["subscription_status"] == "ACTIVE"
    assert (await env.q("SELECT status FROM complimentary_grants WHERE id=:g", g=gid))[0]["status"] == "expired"


async def test_handover_is_refused_while_a_complimentary_grant_is_live(env, as_user):
    oid = await env.org()
    await _grant_comp(env, oid)
    as_user(await _principal(env, oid, admin=True))
    for purpose in ("checkout", "manage"):
        r = await env.client.post("/auth/billing/handover", json={"purpose": purpose})
        assert r.status_code == 409 and r.json()["error"]["code"] == "COMPLIMENTARY_ACTIVE"
    assert (await env.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0  # no token minted, no checkout


async def test_status_shows_a_complimentary_subscription_to_admins_and_hides_it_from_members(env, as_user):
    oid = await env.org()
    await _grant_comp(env, oid)
    as_user(await _principal(env, oid, admin=True))
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["status"] == "ACTIVE" and st["subscriptionType"] == "COMPLIMENTARY" and st["planType"] == "annual"
    assert (st["memberLimit"], st["activeMembers"], st["availableSeats"]) == (10, 1, 9)  # the fixture admin is the 1 member
    assert (st["paymentStatus"], st["paymentAmountMinor"], st["autoRenew"]) == ("NOT_REQUIRED", 0, False)
    assert st["nextBillingDate"] is None and st["cancelAtPeriodEnd"] is False and st["billedBy"] == "AEIV Global"
    as_user(await _principal(env, oid, admin=False))
    assert set((await env.client.get("/auth/billing/status")).json()) == {"status", "access", "isAdmin"}


async def test_trial_and_paid_orgs_report_their_own_type_and_no_payment_fields(env, as_user):
    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["subscriptionType"] == "TRIAL" and "paymentStatus" not in st and "autoRenew" not in st
    s0 = now()
    await env.post(env.sim.event("subscription.activated", env.sim.snapshot(oid, qty=12, start=s0, end=s0 + D(days=30))))
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["subscriptionType"] == "PAID" and st["memberLimit"] == 12 and "paymentStatus" not in st
