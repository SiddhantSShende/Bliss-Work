"""Additional-seat purchase, end to end against a REAL Postgres, driven by the in-repo AEIV simulator (tests/aeiv_sim.py).

The flow under test: the admin asks BlissWork for an add-seats hand-over (bound to the organisation's running subscription,
recorded as a checkout request) -> AEIV collects an incremental payment on its hosted checkout -> AEIV confirms with a signed
`subscription.updated` carrying `change_payment` -> ONLY THEN does `member_limit` rise, once, and the paid period is untouched.

SIMULATOR-ONLY: the contract is docs/aeiv-seat-contract-reconciliation-final.md (3.1 / 3.2) and the shared golden vectors in
tests/fixtures/aeiv_seat_contract_vectors.json, matched field for field against AEIV's source (as archived 2026-12-22, uncommitted there).
These tests prove BlissWork's half only: no real AEIV and no Razorpay is involved."""
from __future__ import annotations

import asyncio
import hashlib
import json
import uuid
from datetime import datetime, timedelta, timezone

import pytest
from pathlib import Path

from sqlalchemy import text

from app import service
from app.billing import entitlement, events, reconcile
from app.config import settings
from tests.aeiv_sim import iso as sim_iso
from tests.integration.test_aeiv_billing import _claims, _grant_comp, _principal, as_user, env  # noqa: F401  (shared fixtures)

pytestmark = pytest.mark.integration
D = timedelta
INITIAL_REF = "pay_subA1"        # what the simulator attaches to version 1 of sub_A
VECTORS = json.loads((Path(__file__).parent.parent / "fixtures" / "aeiv_seat_contract_vectors.json").read_text())
_CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"


def _ulid_like(seed: str) -> str:
    """A well-formed 26-character Crockford id, deterministic in `seed` (AEIV's ULIDs: `chg_` / `ord_`)."""
    h = hashlib.sha256(seed.encode()).digest()
    return "".join(_CROCKFORD[b % 32] for b in h[:26])


@pytest.fixture(autouse=True)
def _add_seats_enabled(monkeypatch):
    """The feature is OFF by default (AEIV_ADD_SEATS_ENABLED); this module exercises it, so it is switched on here. The disabled state
    is tested in test_aeiv_seat_recovery.py."""
    monkeypatch.setattr(settings, "aeiv_add_seats_enabled", True)


@pytest.fixture(autouse=True)
def _no_rate_limits(monkeypatch):
    """This module drives far more hand-overs/refreshes than the per-IP budgets allow (10 and 6 a minute; 120 a minute
    overall), all from one test client address. The limiters are switched off for these tests only; they are covered by
    tests/test_rate_limit*.py. Production keeps the budgets, and add_seats shares the hand-over one."""
    from app import rate_limit

    monkeypatch.setattr(rate_limit.limiter, "enabled", False)
    monkeypatch.setattr(rate_limit, "_SENSITIVE_LIMITS", {k: v for k, v in rate_limit._SENSITIVE_LIMITS.items()
                                                           if not k[1].startswith("/auth/billing/")})


def now():
    return datetime.now(timezone.utc).replace(microsecond=0)


# ── helpers ────────────────────────────────────────────────────────────────────────────────────────

async def paid_org(env, *, qty=10, sub="sub_A", plan="monthly"):
    """An organisation with a running, verified, paid AEIV subscription. Returns (org id, period start)."""
    oid, s0 = await env.org(), now()
    snap = env.sim.snapshot(oid, sub=sub, version=1, qty=qty, plan=plan, start=s0, end=s0 + D(days=30))
    assert (await env.post(env.sim.event("subscription.activated", snap))).status_code == 200
    s = await env.sub(oid)
    assert s["subscription_status"] == "ACTIVE" and s["member_limit"] == qty
    return oid, s0


async def request_seats(env, as_user, oid, n, admin=None) -> dict:
    """The admin presses Add seats: returns the signed hand-over claims AEIV would receive."""
    as_user(admin or await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": n})
    assert r.status_code == 200, r.text
    claims, _ = _claims(r.json()["url"])
    return claims


def confirmation(env, oid, rid, s0, *, qty=15, added=5, prev=10, ref="pay_SEATS1", version=2, etype="subscription.updated",
                 record=True, sub="sub_A", cp=None, **snapkw):
    """AEIV's signed seat-purchase confirmation in the canonical shape: the same subscription, same period, a higher quantity and
    `change_payment` with every field of the contract. The AEIV operation / order ids are derived from the payment reference, so two
    different payments are two different operations unless a test says otherwise."""
    snapkw.setdefault("start", s0)
    snapkw.setdefault("end", s0 + D(days=30))
    change = {"reference": ref, "status": "captured", "amount_minor": 1770, "currency": "USD", "checkout_request_id": rid,
              "operation_id": "chg_" + _ulid_like("op:" + ref), "checkout_reference": "ord_" + _ulid_like("ord:" + ref),
              "paid_at": "2026-12-10T09:15:00.000Z", "invoice_number": "INV-SEATS",
              "previous_quantity": prev, "additional_qty": added, "new_quantity": qty,
              "period_start": sim_iso(snapkw["start"]), "period_end": sim_iso(snapkw["end"])}
    change.update(cp or {})
    change = {k: v for k, v in change.items() if v is not ...}
    return env.sim.event(etype, env.sim.snapshot(oid, sub=sub, version=version, qty=qty, payment=None, change_payment=change, **snapkw),
                         record=record)


async def last_event(env):
    return (await env.q("SELECT event_id, processing_status AS s, error FROM billing_events ORDER BY event_id DESC LIMIT 1"))[0]


async def ledger(env, oid):
    return await env.q("SELECT * FROM subscription_payments WHERE org_id=:o ORDER BY id", o=oid)


async def request_row(env, rid):
    return (await env.q("SELECT * FROM subscription_seat_requests WHERE request_id=:i", i=rid))[0]


PAID_FACTS = ("aeiv_subscription_id", "plan_type", "current_period_start", "current_period_end", "next_billing_date",
              "subscription_status", "aeiv_status", "cancel_at_period_end", "payment_verified_subscription_id")


def facts(s):
    return {k: s[k] for k in PAID_FACTS}


async def assert_untouched(env, oid, before, rid):
    """A refused confirmation changes nothing: seats, period, ledger, and the checkout request stay as they were."""
    s = await env.sub(oid)
    assert s["member_limit"] == before["member_limit"] and facts(s) == facts(before)
    assert len(await ledger(env, oid)) == 1
    assert (await request_row(env, rid))["status"] == "pending"


# ── 1. the add-seats hand-over ──────────────────────────────────────────────────────────────────────

async def test_add_seats_creates_a_signed_organisation_and_subscription_bound_handover(env, as_user):
    from app.billing import signing
    from tests.aeiv_sim import API_KID, API_SECRET

    oid, _ = await paid_org(env, qty=10)
    as_user(admin := await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 5})
    assert r.status_code == 200, r.text
    url = r.json()["url"]
    assert url.startswith("https://aeivinternational.com/billing/blisswork/add-seats?session=")
    claims, tok = _claims(url)
    assert claims["purpose"] == "add_seats" and claims["org_id"] == oid and claims["kid"] == API_KID
    assert claims["admin_user_id"] == admin.user_id and claims["exp"] - claims["iat"] == 600
    # bound to the running subscription and to the seat count it was asked against; BlissWork sends no price
    assert (claims["subscription_id"], claims["additional_qty"]) == ("sub_A", 5)
    assert not {"amount", "amount_minor", "price", "currency"} & set(claims)
    assert tok == signing.mint_handover_token({k: v for k, v in claims.items() if k not in ("v", "kid")}, API_KID, API_SECRET)
    # recorded as a checkout request whose id is the token's jti; the token itself is audited
    req = await request_row(env, claims["jti"])
    assert (str(req["org_id"]), req["aeiv_subscription_id"], req["base_quantity"], req["requested_seats"], req["status"]) \
        == (oid, "sub_A", 10, 5, "pending")
    assert (await env.q("SELECT purpose, org_id::text AS o FROM billing_handover_tokens WHERE jti=:j", j=claims["jti"])) \
        == [{"purpose": "add_seats", "o": oid}]
    assert (await env.sub(oid))["member_limit"] == 10          # asking grants nothing


@pytest.mark.parametrize("body", [
    {"purpose": "add_seats"}, {"purpose": "add_seats", "requested_seats": 0}, {"purpose": "add_seats", "requested_seats": -3},
    {"purpose": "add_seats", "requested_seats": "5"}, {"purpose": "checkout", "requested_seats": 5},
    {"purpose": "manage", "requested_seats": 1}, {"purpose": "add_seat", "requested_seats": 1},
])
async def test_a_malformed_add_seats_request_is_refused_before_anything_is_recorded(env, as_user, body):
    oid, _ = await paid_org(env)
    as_user(await _principal(env, oid, admin=True))
    assert (await env.client.post("/auth/billing/handover", json=body)).status_code == 422
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0
    assert (await env.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


async def test_existing_handover_purposes_are_unchanged_and_carry_no_seat_claims(env, as_user):
    oid, _ = await paid_org(env)
    as_user(await _principal(env, oid, admin=True))
    for purpose in ("checkout", "manage"):
        r = await env.client.post("/auth/billing/handover", json={"purpose": purpose})
        assert r.status_code == 200
        claims, _ = _claims(r.json()["url"])
        assert claims["purpose"] == purpose and not {"requested_quantity", "target_quantity", "aeiv_subscription_id", "subscription_id", "additional_qty"} & set(claims)
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0


async def test_only_an_organisation_admin_can_ask_for_seats(env, as_user):
    oid, _ = await paid_org(env)
    as_user(await _principal(env, oid, admin=False))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})
    assert r.status_code == 403
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0


async def test_seats_cannot_be_requested_on_a_trial(env, as_user):
    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})
    assert r.status_code == 409 and r.json()["error"]["code"] == "SEAT_PURCHASE_UNAVAILABLE"
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0


async def test_seats_cannot_be_requested_on_a_subscription_that_is_ending_or_lapsed(env, as_user):
    oid, s0 = await paid_org(env)
    snap = env.sim.snapshot(oid, version=2, qty=10, start=s0, end=s0 + D(days=30), cancel=True, payment=None)
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})
    assert r.status_code == 409 and r.json()["error"]["code"] == "SEAT_PURCHASE_UNAVAILABLE"
    lapsed, _ = await paid_org(env, sub="sub_LAPSED")
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET current_period_end=now()-interval '10 days' WHERE org_id=:o"), {"o": lapsed})
    as_user(await _principal(env, lapsed, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})
    assert r.status_code == 409 and r.json()["error"]["code"] == "SEAT_PURCHASE_UNAVAILABLE"
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0


async def test_a_complimentary_organisation_is_refused_and_is_not_converted(env, as_user):
    oid = await env.org()
    gid = await _grant_comp(env, oid, seats=10)
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})
    assert r.status_code == 409 and r.json()["error"]["code"] == "COMPLIMENTARY_ACTIVE"
    s = await env.sub(oid)
    assert str(s["complimentary_grant_id"]) == gid and s["aeiv_subscription_id"] is None and s["member_limit"] == 10
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0


async def test_the_monthly_seat_ceiling_applies_to_the_total(env, as_user, monkeypatch):
    oid, _ = await paid_org(env, qty=10)
    monkeypatch.setattr(settings, "aeiv_max_seats_monthly", 12)
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 3})
    assert r.status_code == 400 and r.json()["error"]["code"] == "SEAT_LIMIT_EXCEEDED"
    assert (await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})).status_code == 200


async def test_add_seats_without_aeiv_keys_is_503_and_records_nothing(env, as_user, monkeypatch):
    oid, _ = await paid_org(env)
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})
    assert r.status_code == 503 and r.json()["error"]["code"] == "BILLING_NOT_CONFIGURED"
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0


# ── 2. returning from checkout is not a confirmation ────────────────────────────────────────────────

async def test_the_checkout_return_grants_nothing_and_shows_a_pending_request(env, as_user):
    oid, _ = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    st = (await env.client.get("/auth/billing/status?billing=return&status=success&paid=true&seats=500&payment_id=pay_FORGED")).json()
    assert st["memberLimit"] == 10 and st["canAddSeats"] is True and st["maxAdditionalSeats"] == 990
    assert st["pendingSeatRequest"]["requestedSeats"] == 5 and st["pendingSeatRequest"]["requestedAt"]
    r = await env.client.post("/auth/billing/refresh")       # the snapshot-on-return pull: AEIV shows nothing new yet
    assert r.status_code == 200
    assert (await env.sub(oid))["member_limit"] == 10 and len(await ledger(env, oid)) == 1
    assert (await request_row(env, claims["jti"]))["status"] == "pending"


async def test_members_never_see_the_seat_request(env, as_user):
    oid, _ = await paid_org(env)
    await request_seats(env, as_user, oid, 5)
    as_user(await _principal(env, oid, admin=False))
    assert set((await env.client.get("/auth/billing/status")).json()) == {"status", "access", "isAdmin"}


async def test_a_pulled_snapshot_showing_new_seats_before_the_confirmation_is_pending_not_applied(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    # AEIV's pull API already reports 15 seats, but the confirming event has not been delivered (webhook delayed)
    env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=15, start=s0, end=s0 + D(days=30), payment=None))
    r = await env.client.post("/auth/billing/refresh")
    assert r.status_code == 200 and r.json() == {"applied": False, "result": "seat_purchase_pending"}
    assert (await env.sub(oid))["member_limit"] == 10
    ev = await last_event(env)
    assert ev["s"] == "processed" and "pending" in ev["error"]             # recorded, no conflict, no platform alert
    assert (await env.q("SELECT count(*) AS n FROM billing_events WHERE processing_status='conflict'"))[0]["n"] == 0
    # the real confirmation arrives later and is applied normally
    assert (await env.post(confirmation(env, oid, claims["jti"], s0, record=False))).status_code == 200
    assert (await env.sub(oid))["member_limit"] == 15


async def test_an_unrelated_pulled_quantity_increase_is_a_conflict_not_pending(env, as_user):
    oid, s0 = await paid_org(env)               # no seat request exists: nothing explains the higher quantity
    env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=15, start=s0, end=s0 + D(days=30), payment=None))
    as_user(await _principal(env, oid, admin=True))
    assert (await env.client.post("/auth/billing/refresh")).status_code == 200
    assert (await env.sub(oid))["member_limit"] == 10
    assert (await last_event(env))["s"] == "conflict"


# ── 3. a valid confirmation ─────────────────────────────────────────────────────────────────────────

async def test_a_valid_confirmation_raises_capacity_exactly_once_and_keeps_the_paid_period(env, as_user):
    oid, s0 = await paid_org(env, qty=10)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)
    assert (await env.post(ev)).status_code == 200
    s = await env.sub(oid)
    assert s["member_limit"] == 15 and s["last_payment_reference"] == "pay_SEATS1" and s["last_event_version"] == 2
    assert facts(s) == facts(before)                                    # expiry, renewal date, plan, status: unchanged
    rows = await ledger(env, oid)
    assert [r["payment_reference"] for r in rows] == [INITIAL_REF, "pay_SEATS1"]
    assert (rows[1]["quantity"], rows[1]["amount_minor"], rows[1]["currency"], rows[1]["invoice_number"]) == (15, 1770, "USD", "INV-SEATS")
    req = await request_row(env, claims["jti"])
    assert (req["status"], req["payment_reference"], req["applied_event_id"]) == ("applied", "pay_SEATS1", ev["id"])
    assert (await last_event(env))["s"] == "processed"
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["memberLimit"] == 15 and st["pendingSeatRequest"] is None


async def test_active_members_and_invitations_are_untouched_and_the_new_seats_are_usable(env, as_user):
    oid, s0 = await paid_org(env, qty=3)
    admin = await _principal(env, oid, admin=True)                      # three active people: the organisation is full
    await _principal(env, oid, admin=False)
    await _principal(env, oid, admin=False)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await service.set_org_guc(c, oid)
        with pytest.raises(Exception) as full:
            await entitlement.reserve_seat(c, oid)
        assert getattr(full.value, "status_code", None) == 402

    claims = await request_seats(env, as_user, oid, 2, admin)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        users_before = (await c.execute(text("SELECT id, status FROM users WHERE org_id=:o ORDER BY id"), {"o": oid})).all()
    assert (await env.post(confirmation(env, oid, claims["jti"], s0, qty=5, added=2, prev=3))).status_code == 200
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        users_after = (await c.execute(text("SELECT id, status FROM users WHERE org_id=:o ORDER BY id"), {"o": oid})).all()
        e = await entitlement.get_entitlement(c, oid)
        await service.set_org_guc(c, oid)
        await entitlement.reserve_seat(c, oid, count=2)                 # the two new seats are immediately reservable
        with pytest.raises(Exception) as full:
            await entitlement.reserve_seat(c, oid, count=3)             # and no more than that
        assert getattr(full.value, "status_code", None) == 402
    assert users_after == users_before                                  # nobody was added, removed or changed
    assert (e.member_limit, e.active_members, e.reserved_invitations, e.available_seats, e.over_limit) == (5, 3, 0, 2, False)


async def test_pending_invitations_keep_reserving_their_seats(env, as_user):
    oid, s0 = await paid_org(env, qty=4)
    admin = await _principal(env, oid, admin=True)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        rid_ = (await c.execute(text("SELECT id FROM roles WHERE name='member'"))).scalar()
        for _ in range(2):
            iid = str(uuid.uuid4())
            await c.execute(text("INSERT INTO invites (id, org_id, email, role_id, token_hash, expires_at) "
                                 "VALUES (:i,:o,:e,:r,:h, now() + interval '72 hours')"),
                            {"i": iid, "o": oid, "e": f"{iid}@x.test", "r": rid_, "h": iid.encode()})
    claims = await request_seats(env, as_user, oid, 3, admin)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0, qty=7, added=3, prev=4))).status_code == 200
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        e = await entitlement.get_entitlement(c, oid)
        invites = (await c.execute(text("SELECT count(*) FROM invites WHERE org_id=:o AND status='pending'"), {"o": oid})).scalar()
    assert invites == 2 and (e.member_limit, e.active_members, e.reserved_invitations, e.available_seats) == (7, 1, 2, 4)


async def test_an_annual_subscription_can_add_seats_too(env, as_user):
    oid = await env.org()
    s0 = now()
    snap = env.sim.snapshot(oid, plan="annual", qty=20, start=s0, end=s0 + D(days=365))
    assert (await env.post(env.sim.event("subscription.activated", snap))).status_code == 200
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 10)
    ev = confirmation(env, oid, claims["jti"], s0, qty=30, added=10, prev=20, plan="annual", end=s0 + D(days=365))
    assert (await env.post(ev)).status_code == 200
    s = await env.sub(oid)
    assert s["member_limit"] == 30 and facts(s) == facts(before)


async def test_a_confirmation_without_previous_quantity_is_refused(env, as_user):
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0, prev=...))).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "previous_quantity" in got["error"]
    await assert_untouched(env, oid, before, claims["jti"])


# ── 4. duplicates, replays, retries ─────────────────────────────────────────────────────────────────

async def test_a_duplicate_delivery_cannot_raise_capacity_twice(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)
    assert (await env.post(ev)).status_code == 200
    after_first = await env.sub(oid)
    for _ in range(3):
        assert (await env.post(ev)).status_code == 200                  # AEIV re-delivers the same signed event
    s = await env.sub(oid)
    assert s["member_limit"] == 15 and s["updated_at"] == after_first["updated_at"]
    assert await env.n_events() == 2 and len(await ledger(env, oid)) == 2


async def test_the_same_payment_in_a_new_event_cannot_raise_capacity_again(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0))).status_code == 200
    # a second request, a higher version, but the SAME Razorpay payment reference
    claims2 = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, claims2["jti"], s0, qty=20, prev=15, version=3))).status_code == 200
    ev = await last_event(env)
    assert ev["s"] == "conflict" and "already used" in ev["error"]
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2
    assert (await request_row(env, claims2["jti"]))["status"] == "pending"


async def test_a_settled_checkout_request_cannot_buy_seats_again(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0))).status_code == 200
    assert (await env.post(confirmation(env, oid, claims["jti"], s0, qty=20, prev=15, version=3, ref="pay_SEATS2"))).status_code == 200
    ev = await last_event(env)
    assert ev["s"] == "conflict" and "already settled" in ev["error"]
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2


async def test_a_payment_used_by_the_initial_purchase_cannot_buy_seats(env, as_user):
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0, ref=INITIAL_REF))).status_code == 200
    ev = await last_event(env)
    assert ev["s"] == "conflict" and "already used" in ev["error"]
    await assert_untouched(env, oid, before, claims["jti"])


async def test_a_failed_callback_is_retried_and_applies_exactly_once(env, as_user, monkeypatch):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    real, calls = events._seat_purchase_problem, {"n": 0}

    async def flaky(*a, **k):
        calls["n"] += 1
        if calls["n"] == 1:
            raise RuntimeError("database hiccup")
        return await real(*a, **k)

    monkeypatch.setattr(events, "_seat_purchase_problem", flaky)
    ev = confirmation(env, oid, claims["jti"], s0)
    assert (await env.post(ev)).status_code == 200                      # stored, 200: AEIV does not retry what we stored
    row = await last_event(env)
    assert row["s"] == "failed" and (await env.sub(oid))["member_limit"] == 10        # nothing half-applied
    assert len(await ledger(env, oid)) == 1 and (await request_row(env, claims["jti"]))["status"] == "pending"
    assert await events.process_pending(now=datetime.now(timezone.utc) + D(hours=1)) == 1   # the worker's back-off elapsed
    s = await env.sub(oid)
    assert s["member_limit"] == 15 and len(await ledger(env, oid)) == 2
    assert await events.process_pending(now=datetime.now(timezone.utc) + D(hours=2)) == 0   # nothing left to retry
    assert (await env.post(ev)).status_code == 200                      # and AEIV's own retry is a no-op
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2


async def test_a_missed_callback_is_recovered_from_the_event_feed_once(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)                      # recorded by AEIV, never delivered to the webhook
    assert (await env.sub(oid))["member_limit"] == 10
    assert (await reconcile.pull_feed()).applied >= 1
    assert (await env.sub(oid))["member_limit"] == 15
    await reconcile.pull_feed()                                          # the replay pass re-reads it: no second increase
    assert (await env.post(ev)).status_code == 200                      # and a late webhook for it is a duplicate
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2


async def test_two_concurrent_deliveries_of_one_confirmation_raise_capacity_once(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    a = confirmation(env, oid, claims["jti"], s0, version=2)
    b = confirmation(env, oid, claims["jti"], s0, version=3)            # a different event id, same payment and request
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        assert await events.store_event(c, a) and await events.store_event(c, b)
    out = await asyncio.gather(events.process_event(a["id"]), events.process_event(b["id"]))
    # exactly one grants the seats; the other is the SAME purchase under another event id: a harmless duplicate, not a conflict
    assert sorted(o.detail for o in out) == [events.SEAT_REPLAY, events.SEATS_GRANTED] and {o.status for o in out} == {"processed"}
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2
    assert (await request_row(env, claims["jti"]))["status"] == "applied"


# ── 5. refusals: nothing is applied ─────────────────────────────────────────────────────────────────

BAD = {  # name -> (confirmation kwargs, expected fragment of the recorded reason)
    "amount_zero": (dict(cp={"amount_minor": 0}), "amount_minor"),
    "amount_negative": (dict(cp={"amount_minor": -1770}), "amount_minor"),
    "currency_differs_from_subscription": (dict(cp={"currency": "EUR"}), "currency differs"),
    "currency_differs_from_billed_currency": (dict(cp={"currency": "EUR"}, currency="EUR"), "billed currency"),
    "payment_not_captured": (dict(cp={"status": "authorized"}), "captured"),
    "payment_status_missing": (dict(cp={"status": ...}), "captured"),
    "reference_is_an_order_id": (dict(ref="order_ABC123"), "Razorpay payment id"),
    "snapshot_quantity_is_not_the_confirmed_total": (dict(qty=16, cp={"new_quantity": 15}), "new_quantity differs"),
    "more_seats_than_requested": (dict(qty=16, added=6, prev=10), "differs from the 5 seats requested"),
    "fewer_seats_than_requested": (dict(qty=14, added=4, prev=10), "differs from the 5 seats requested"),
    "wrong_starting_quantity": (dict(qty=14, added=5, prev=9), "starts from 9"),
    "previous_quantity_missing": (dict(prev=...), "previous_quantity"),
    "total_is_not_previous_plus_added": (dict(qty=20, added=5, prev=10), "previous_quantity + additional_qty"),
    "stored_plus_added_is_not_the_total": (dict(qty=20, added=5, prev=15), "starts from 15"),
    "additional_qty_missing": (dict(cp={"additional_qty": ...}), "additional_qty"),
    "old_seats_added_name_is_not_an_alias": (dict(cp={"additional_qty": ..., "seats_added": 5}), "additional_qty"),
    "operation_id_missing": (dict(cp={"operation_id": ...}), "operation_id"),
    "operation_id_not_a_seat_purchase": (dict(cp={"operation_id": "ord_" + _ulid_like("x")}), "operation_id"),
    "checkout_reference_missing": (dict(cp={"checkout_reference": ...}), "checkout_reference"),
    "paid_at_missing": (dict(cp={"paid_at": ...}), "paid_at"),
    "period_start_missing": (dict(cp={"period_start": ...}), "period_start/period_end"),
    "period_end_missing": (dict(cp={"period_end": ...}), "period_start/period_end"),
    "purchase_names_a_later_period": (dict(cp={"period_start": "2027-01-10T09:00:00.000Z", "period_end": "2027-02-10T09:00:00.000Z"}), "different billing period"),
    "subscription_set_to_end": (dict(cancel=True), "set to end"),
    "no_capacity_gain": (dict(qty=10, added=5, prev=5), "does not raise capacity"),
    "unknown_checkout_request": (dict(rid="b" * 32), "never issued"),
    "malformed_checkout_request": (dict(rid="not-a-uuid"), "checkout_request_id"),
    "wrong_event_type": (dict(etype="subscription.renewed"), "only valid on subscription.updated"),
    "paid_period_moved": (dict(start="+30", end="+60"), "cannot move the paid period"),
    "payment_object_alongside": (dict(extra_payment=True), "never both"),
    "different_subscription_identity": (dict(sub="sub_OTHER"), "no verified payment"),
}


@pytest.mark.parametrize("name", sorted(BAD))
async def test_an_invalid_confirmation_is_a_conflict_that_changes_nothing(env, as_user, name):
    kw, why = dict(BAD[name][0]), BAD[name][1]
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    rid = kw.pop("rid", claims["jti"])
    extra_payment = kw.pop("extra_payment", False)
    if kw.get("start") == "+30":
        kw["start"], kw["end"] = s0 + D(days=30), s0 + D(days=60)
    ev = confirmation(env, oid, rid, s0, **kw)
    if extra_payment:
        ev["data"]["payment"] = {"reference": "pay_ALSO", "amount_minor": 3540, "currency": "USD"}
    assert (await env.post(ev)).status_code == 200                      # never a 4xx to AEIV for a semantic problem
    got = await last_event(env)
    assert got["s"] == "conflict" and why in got["error"], got
    await assert_untouched(env, oid, before, claims["jti"])


async def test_a_bare_quantity_increase_with_no_evidence_at_all_is_still_refused(env, as_user):
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    snap = env.sim.snapshot(oid, version=2, qty=15, start=s0, end=s0 + D(days=30), payment=None)
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "without a seat-purchase confirmation" in got["error"]
    await assert_untouched(env, oid, before, claims["jti"])


# ── 5b. the legacy payment-reference-only seat increase is gone ─────────────────────────────────────

@pytest.mark.parametrize("etype", ["subscription.updated", "subscription.renewed", "subscription.activated", "subscription.reactivated"])
async def test_a_seat_increase_with_only_a_new_payment_reference_is_refused(env, as_user, etype):
    """The older way: a higher quantity, a NEW payment.reference, the paid period unchanged. No checkout request, no change_payment."""
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    snap = env.sim.snapshot(oid, version=2, qty=15, start=s0, end=s0 + D(days=30),
                            payment={"reference": "pay_PLAIN", "amount_minor": 3540, "currency": "USD"})
    assert (await env.post(env.sim.event(etype, snap))).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "without a seat-purchase confirmation" in got["error"], got
    await assert_untouched(env, oid, before, claims["jti"])


async def test_the_same_refusal_holds_when_no_seat_request_exists_at_all(env, as_user):
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    snap = env.sim.snapshot(oid, version=2, qty=15, start=s0, end=s0 + D(days=30),
                            payment={"reference": "pay_PLAIN", "amount_minor": 3540, "currency": "USD"})
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    assert (await last_event(env))["s"] == "conflict"
    s = await env.sub(oid)
    assert s["member_limit"] == 10 and facts(s) == facts(before) and len(await ledger(env, oid)) == 1


async def test_a_pulled_snapshot_with_a_fresh_payment_and_more_seats_is_pending_not_applied(env, as_user):
    oid, s0 = await paid_org(env)
    await request_seats(env, as_user, oid, 5)
    env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=15, start=s0, end=s0 + D(days=30)))   # carries a plain payment
    r = await env.client.post("/auth/billing/refresh")
    assert r.json() == {"applied": False, "result": "seat_purchase_pending"} and (await env.sub(oid))["member_limit"] == 10
    assert len(await ledger(env, oid)) == 1


async def test_a_renewal_that_bills_more_seats_still_applies_only_against_its_own_new_payment(env, as_user):
    """What AEIV does at the renewal that follows a scheduled quantity change: period extended AND a new payment for the new amount."""
    oid, s0 = await paid_org(env, qty=10)
    snap = env.sim.snapshot(oid, version=2, qty=15, start=s0 + D(days=30), end=s0 + D(days=60),
                            payment={"reference": "pay_RENEW2", "amount_minor": 3540, "currency": "USD"})
    assert (await env.post(env.sim.event("subscription.renewed", snap))).status_code == 200
    assert (await env.sub(oid))["member_limit"] == 15 and (await last_event(env))["s"] == "processed"
    # ...but the SAME renewal payment cannot be replayed for even more seats
    snap = env.sim.snapshot(oid, version=3, qty=20, start=s0 + D(days=60), end=s0 + D(days=90),
                            payment={"reference": "pay_RENEW2", "amount_minor": 3540, "currency": "USD"})
    assert (await env.post(env.sim.event("subscription.renewed", snap))).status_code == 200
    assert (await last_event(env))["s"] == "conflict" and (await env.sub(oid))["member_limit"] == 15


async def test_non_financial_updates_and_renewals_are_unaffected_by_the_removal(env, as_user):
    oid, s0 = await paid_org(env, qty=10)
    snap = env.sim.snapshot(oid, version=2, qty=6, start=s0, end=s0 + D(days=30), cancel=True, payment=None)
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    assert (await env.sub(oid))["member_limit"] == 6
    snap = env.sim.snapshot(oid, version=3, qty=6, start=s0, end=s0 + D(days=30), cancel=False, payment=None)
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    snap = env.sim.snapshot(oid, version=4, qty=12, start=s0 + D(days=30), end=s0 + D(days=60),
                            payment={"reference": "pay_RENEW3", "amount_minor": 3540, "currency": "USD"})
    assert (await env.post(env.sim.event("subscription.renewed", snap))).status_code == 200
    assert (await env.sub(oid))["member_limit"] == 12


async def test_the_removed_flag_is_gone_from_the_settings():
    assert not hasattr(settings, "aeiv_seat_increase_requires_change_payment")


async def test_a_moved_renewal_date_is_refused(env, as_user):
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)
    ev["data"]["next_billing_date"] = (s0 + D(days=45)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
    assert (await env.post(ev)).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "renewal date" in got["error"]
    await assert_untouched(env, oid, before, claims["jti"])


async def test_a_changed_plan_is_refused(env, as_user):
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0, plan="annual", end=s0 + D(days=365)))).status_code == 200
    assert (await last_event(env))["s"] == "conflict"
    await assert_untouched(env, oid, before, claims["jti"])


async def test_a_checkout_request_issued_for_another_organisation_is_refused(env, as_user):
    a, s0 = await paid_org(env, sub="sub_A")
    b, sb = await paid_org(env, sub="sub_B")                            # each organisation has its OWN period start (second granularity)
    claims_a = await request_seats(env, as_user, a, 5)
    before_a, before_b = await env.sub(a), await env.sub(b)
    ev = confirmation(env, b, claims_a["jti"], sb, sub="sub_B")         # organisation B's subscription, organisation A's request
    assert (await env.post(ev)).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "another organization or subscription" in got["error"]
    assert (await env.sub(b))["member_limit"] == before_b["member_limit"] and (await env.sub(a))["member_limit"] == before_a["member_limit"]
    assert (await request_row(env, claims_a["jti"]))["status"] == "pending"


async def test_a_checkout_request_issued_for_another_subscription_is_refused(env, as_user):
    oid, s0 = await paid_org(env)
    before = await env.sub(oid)
    claims = await request_seats(env, as_user, oid, 5)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE subscription_seat_requests SET aeiv_subscription_id='sub_OLD' WHERE request_id=:i"), {"i": claims["jti"]})
    assert (await env.post(confirmation(env, oid, claims["jti"], s0))).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "another organization or subscription" in got["error"]
    assert (await env.sub(oid))["member_limit"] == before["member_limit"] and len(await ledger(env, oid)) == 1


async def test_a_confirmation_for_an_unverified_subscription_applies_nothing(env, as_user):
    oid = await env.org()                                               # a trial: no verified AEIV payment on record
    s0 = now()
    ev = confirmation(env, oid, "a" * 32, s0, qty=15, prev=10)
    assert (await env.post(ev)).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "no verified payment" in got["error"]
    s = await env.sub(oid)
    assert s["member_limit"] == 9 and s["aeiv_subscription_id"] is None and await ledger(env, oid) == []


@pytest.mark.parametrize("case", ["bad_sig", "tampered", "wrong_key", "stale_t"])
async def test_an_unauthentic_confirmation_is_rejected_and_stored_nowhere(env, as_user, case):
    import time

    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)
    n_before = await env.n_events()
    from tests.integration.test_aeiv_billing import URL
    raw, h = env.sim.sign(ev)
    if case == "bad_sig":
        h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    elif case == "tampered":
        raw = raw.replace(b'"quantity":15', b'"quantity":9999')
    elif case == "wrong_key":
        raw, h = env.sim.sign(ev, secret="x" * 40)
    else:
        raw, h = env.sim.sign(ev, t=int(time.time()) - 400)
    r = await env.client.post(URL, content=raw, headers=h)
    assert r.status_code == 401 and await env.n_events() == n_before
    assert (await env.sub(oid))["member_limit"] == 10 and (await request_row(env, claims["jti"]))["status"] == "pending"


async def test_a_live_complimentary_grant_is_never_changed_by_a_seat_confirmation(env, as_user):
    oid = await env.org()
    gid = await _grant_comp(env, oid, seats=10)
    s0 = now()
    before = await env.sub(oid)
    assert (await env.post(confirmation(env, oid, "a" * 32, s0))).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "complimentary grant" in got["error"]
    s = await env.sub(oid)
    assert (str(s["complimentary_grant_id"]), s["member_limit"], s["aeiv_subscription_id"], s["payment_verified_subscription_id"]) \
        == (gid, before["member_limit"], None, None)
    assert await ledger(env, oid) == []


# ── 6. ordinary, non-financial updates and renewals are unaffected ──────────────────────────────────

async def test_a_non_financial_update_without_change_payment_still_applies(env, as_user):
    oid, s0 = await paid_org(env)
    snap = env.sim.snapshot(oid, version=2, qty=10, start=s0, end=s0 + D(days=30), cancel=True, payment=None)
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    s = await env.sub(oid)
    assert s["cancel_at_period_end"] is True and s["member_limit"] == 10 and (await last_event(env))["s"] == "processed"


async def test_lowering_seats_still_needs_no_payment_evidence(env, as_user):
    oid, s0 = await paid_org(env, qty=10)
    snap = env.sim.snapshot(oid, version=2, qty=6, start=s0, end=s0 + D(days=30), payment=None)
    assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    assert (await env.sub(oid))["member_limit"] == 6


async def test_a_renewal_that_also_carries_more_seats_still_works_against_its_own_payment(env, as_user):
    oid, s0 = await paid_org(env, qty=10)
    snap = env.sim.snapshot(oid, version=2, qty=15, start=s0 + D(days=30), end=s0 + D(days=60),
                            payment={"reference": "pay_RENEW2", "amount_minor": 3540, "currency": "USD"})
    assert (await env.post(env.sim.event("subscription.renewed", snap))).status_code == 200
    s = await env.sub(oid)
    assert s["member_limit"] == 15 and s["current_period_end"] > s0 + D(days=59) and len(await ledger(env, oid)) == 2


async def test_a_seat_purchase_followed_by_a_renewal_keeps_both_payments_and_the_new_seats(env, as_user):
    oid, s0 = await paid_org(env, qty=10)
    claims = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0))).status_code == 200
    snap = env.sim.snapshot(oid, version=3, qty=15, start=s0 + D(days=30), end=s0 + D(days=60),
                            payment={"reference": "pay_RENEW3", "amount_minor": 3540, "currency": "USD"})
    assert (await env.post(env.sim.event("subscription.renewed", snap))).status_code == 200
    s = await env.sub(oid)
    assert s["member_limit"] == 15 and s["current_period_end"] > s0 + D(days=59)
    assert [r["payment_reference"] for r in await ledger(env, oid)] == [INITIAL_REF, "pay_SEATS1", "pay_RENEW3"]


# ── 7. the final contract (docs/aeiv-seat-contract-reconciliation-final.md) ─────────────────────────────

async def test_the_minted_add_seats_token_has_exactly_the_canonical_claims(env, as_user):
    """Exact handover compatibility with AEIV's schema (session.ts addSeatsPayloadSchema, strict BlissWork rules)."""
    import re

    golden = VECTORS["handover"]
    oid, _ = await paid_org(env, qty=10, sub="sub_" + _ulid_like("subscription"))
    claims = await request_seats(env, as_user, oid, 5)
    assert set(claims) == set(golden["claim_keys"])
    assert not set(golden["forbidden_claims"]) & set(claims)
    assert claims["purpose"] == golden["purpose"] and claims["v"] == 1
    assert re.fullmatch(golden["subscription_id_pattern"], claims["subscription_id"])
    assert isinstance(claims["additional_qty"], int) and not isinstance(claims["additional_qty"], bool)
    lo, hi = golden["additional_qty_range"]
    assert lo <= claims["additional_qty"] <= hi and claims["additional_qty"] == 5       # the seats to ADD, never the new total
    assert re.fullmatch(r"[0-9a-f]{32}", claims["jti"])                                  # AEIV's strict BlissWork rule: hex jti
    assert claims["exp"] - claims["iat"] == golden["ttl_seconds"]
    assert re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", claims["org_id"])


async def test_the_add_seats_url_is_the_aeiv_add_seats_route(env, as_user):
    oid, _ = await paid_org(env)
    as_user(await _principal(env, oid, admin=True))
    for purpose, extra, tail in (("add_seats", {"requested_seats": 2}, "/add-seats"), ("manage", {}, "/manage"), ("checkout", {}, "")):
        url = (await env.client.post("/auth/billing/handover", json={"purpose": purpose, **extra})).json()["url"]
        assert url.startswith("https://aeivinternational.com/billing/blisswork" + tail + "?session="), url


async def test_the_golden_confirmation_is_applied_exactly_as_agreed(env, as_user):
    """Exact event-schema compatibility: the shared golden `change_payment` (only the correlation id and quantities are filled in
    for this organisation) raises capacity once, closes the request, and stores AEIV's own ids for audit."""
    golden = dict(VECTORS["change_payment"]["valid"])
    oid, s0 = await paid_org(env, qty=10)
    claims = await request_seats(env, as_user, oid, 3)
    cp = golden | {"checkout_request_id": claims["jti"], "period_start": sim_iso(s0), "period_end": sim_iso(s0 + D(days=30))}
    assert set(cp) == set(VECTORS["change_payment"]["required_keys"]) | set(VECTORS["change_payment"]["optional_keys"])
    ev = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=13, payment=None, change_payment=cp,
                                                               start=s0, end=s0 + D(days=30)))
    assert (await env.post(ev)).status_code == 200
    assert (await last_event(env))["s"] == "processed"
    s = await env.sub(oid)
    assert s["member_limit"] == 13 and s["last_payment_reference"] == golden["reference"]
    rows = await ledger(env, oid)
    assert [r["payment_reference"] for r in rows] == [INITIAL_REF, golden["reference"]]
    assert (rows[1]["amount_minor"], rows[1]["currency"], rows[1]["invoice_number"]) == (708, "USD", "AEIV/2026-27/00042")
    req = await request_row(env, claims["jti"])
    assert (req["status"], req["operation_id"], req["checkout_reference"], req["payment_reference"]) \
        == ("applied", golden["operation_id"], golden["checkout_reference"], golden["reference"])
    assert req["paid_at"] == datetime(2026, 12, 10, 9, 15, tzinfo=timezone.utc)


async def test_an_operation_that_was_already_applied_cannot_buy_seats_again_under_a_new_payment_and_request(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    first = confirmation(env, oid, claims["jti"], s0)
    assert (await env.post(first)).status_code == 200
    claims2 = await request_seats(env, as_user, oid, 5)
    again = confirmation(env, oid, claims2["jti"], s0, qty=20, prev=15, version=3, ref="pay_SEATS2",
                         cp={"operation_id": first["data"]["change_payment"]["operation_id"]})
    assert (await env.post(again)).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "operation was already applied" in got["error"]
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2
    assert (await request_row(env, claims2["jti"]))["status"] == "pending"


async def test_a_second_purchase_after_the_first_settles_works_with_its_own_operation(env, as_user):
    oid, s0 = await paid_org(env)
    c1 = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, c1["jti"], s0))).status_code == 200
    c2 = await request_seats(env, as_user, oid, 2)
    assert (await env.post(confirmation(env, oid, c2["jti"], s0, qty=17, added=2, prev=15, version=3, ref="pay_SEATS2"))).status_code == 200
    assert (await env.sub(oid))["member_limit"] == 17 and len(await ledger(env, oid)) == 3


async def test_a_second_pending_request_is_superseded_when_the_first_is_confirmed(env, as_user):
    """AEIV reuses one open checkout when the admin presses Add seats twice, so only one request's jti comes back."""
    oid, s0 = await paid_org(env)
    c1 = await request_seats(env, as_user, oid, 5)
    c2 = await request_seats(env, as_user, oid, 5)
    assert (await env.post(confirmation(env, oid, c1["jti"], s0))).status_code == 200
    assert (await request_row(env, c1["jti"]))["status"] == "applied"
    assert (await request_row(env, c2["jti"]))["status"] == "superseded"
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["pendingSeatRequest"] is None
    # and the superseded request can never be confirmed afterwards
    late = confirmation(env, oid, c2["jti"], s0, qty=20, prev=15, version=3, ref="pay_SEATS2")
    assert (await env.post(late)).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "already settled" in got["error"] and (await env.sub(oid))["member_limit"] == 15


@pytest.mark.parametrize("plan,ceiling_attr", [("monthly", "aeiv_max_seats_monthly"), ("annual", "aeiv_max_seats_annual")])
async def test_each_plans_seat_ceiling_is_enforced_at_the_handover(env, as_user, monkeypatch, plan, ceiling_attr):
    oid = await env.org()
    s0 = now()
    days = 365 if plan == "annual" else 30
    assert (await env.post(env.sim.event("subscription.activated", env.sim.snapshot(
        oid, plan=plan, qty=998, start=s0, end=s0 + D(days=days))))).status_code == 200
    as_user(await _principal(env, oid, admin=True))
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["canAddSeats"] is True and st["maxAdditionalSeats"] == 2            # AEIV sells at most 1000 on either plan
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 3})
    assert r.status_code == 400 and r.json()["error"]["code"] == "SEAT_LIMIT_EXCEEDED"
    assert (await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 2})).status_code == 200
    monkeypatch.setattr(settings, ceiling_attr, 998)                              # only this plan's ceiling changes
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["canAddSeats"] is False and st["maxAdditionalSeats"] == 0


async def test_more_than_1000_additional_seats_is_refused_before_anything_is_recorded(env, as_user):
    oid, _ = await paid_org(env, qty=1)
    as_user(await _principal(env, oid, admin=True))
    assert (await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 1001})).status_code == 422
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0


async def test_a_confirmation_beyond_the_plan_ceiling_is_refused(env, as_user, monkeypatch):
    oid, s0 = await paid_org(env, qty=10)
    claims = await request_seats(env, as_user, oid, 5)
    monkeypatch.setattr(settings, "aeiv_max_seats_monthly", 14)                   # the ceiling dropped after the request was made
    before = await env.sub(oid)
    assert (await env.post(confirmation(env, oid, claims["jti"], s0))).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "sells at most 14" in got["error"]
    await assert_untouched(env, oid, before, claims["jti"])


async def test_the_webhook_says_what_became_of_an_event_without_changing_its_http_contract(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    first = confirmation(env, oid, claims["jti"], s0)
    ok = await env.post(first)
    assert ok.status_code == 200 and ok.json() == {"received": True} and ok.headers["x-blisswork-event-status"] == "applied"
    assert ok.headers["x-blisswork-event-outcome"] == "seats_granted"
    bad = await env.post(confirmation(env, oid, claims["jti"], s0, qty=20, prev=15, version=3, ref="pay_SEATS2"))
    assert bad.status_code == 200 and bad.json() == {"received": True}              # still 200: a 4xx would park the event as dead
    assert bad.headers["x-blisswork-event-status"] == "conflict"                    # but it is NOT an applied event, and says so
    stale = await env.post(confirmation(env, oid, claims["jti"], s0, version=2, ref="pay_SEATS9"))
    assert stale.headers["x-blisswork-event-status"] == "conflict"                  # a stale event carrying a never-applied purchase is not "duplicate"
    dup = await env.post(first)                                                     # a re-delivery of the applied one
    assert dup.status_code == 200 and dup.headers["x-blisswork-event-status"] == "duplicate"
    assert (await env.sub(oid))["member_limit"] == 15


async def test_snapshot_first_then_feed_recovers_the_original_evidence_and_applies_once(env, as_user):
    """AEIV's snapshot never carries change_payment; its event feed does. A refresh before the webhook (or after a lost one) is
    'pending'; the feed then supplies the evidence under the ORIGINAL event id, and the ledger records the original payment."""
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)                                  # recorded by AEIV, webhook lost
    assert "change_payment" not in env.sim.subs[oid]                                # AEIV's pull snapshot carries no evidence
    r = await env.client.post("/auth/billing/refresh")
    assert r.json() == {"applied": False, "result": "seat_purchase_pending"} and (await env.sub(oid))["member_limit"] == 10
    assert (await reconcile.pull_feed()).applied >= 1
    s = await env.sub(oid)
    assert s["member_limit"] == 15 and s["last_event_id"] == ev["id"] and s["last_payment_reference"] == "pay_SEATS1"
    rows = await ledger(env, oid)
    assert [r["payment_reference"] for r in rows] == [INITIAL_REF, "pay_SEATS1"]
    req = await request_row(env, claims["jti"])
    assert req["status"] == "applied" and req["applied_event_id"] == ev["id"]
    # a later snapshot at the same version is stale, never a second increase
    r2 = await env.client.post("/auth/billing/refresh")
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2 and r2.status_code == 200


async def test_payment_taken_but_not_settled_by_aeiv_grants_nothing(env, as_user):
    """Payment success without verified subscription settlement: AEIV has not raised the quantity, so it has announced nothing
    (the contract's `applied` state). BlissWork shows 'pending' for the day it waits, keeps the old limit, and a snapshot that
    still shows the old quantity changes nothing."""
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    env.sim.event("subscription.updated", env.sim.snapshot(oid, version=1, qty=10, start=s0, end=s0 + D(days=30)), record=False)
    assert (await env.client.post("/auth/billing/refresh")).status_code == 200
    s = await env.sub(oid)
    assert s["member_limit"] == 10 and len(await ledger(env, oid)) == 1
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["pendingSeatRequest"]["requestedSeats"] == 5
    assert (await request_row(env, claims["jti"]))["status"] == "pending"


async def test_a_trial_organisation_cannot_be_given_seats_by_a_confirmation(env, as_user):
    oid, s0 = await paid_org(env)                                                  # a paid org, to learn a valid request id...
    other = await env.org()                                                        # ...and a trial org that tries to use it
    before = await env.sub(other)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, other, claims["jti"], s0)
    assert (await env.post(ev)).status_code == 200
    got = await last_event(env)
    assert got["s"] == "conflict" and "no verified payment" in got["error"]         # a seat purchase needs a verified paid subscription
    s = await env.sub(other)
    assert s["member_limit"] == before["member_limit"] and await ledger(env, other) == []
    assert (await request_row(env, claims["jti"]))["status"] == "pending"
