"""BlissWork-side AEIV interoperability tests IOP-01 .. IOP-11.

PROVENANCE: the 11 tests are the eleven behaviours listed in the remediation brief (section 9). The AEIV handoff document
the brief calls "the source of the 11 required tests" (AEIV_SUBSCRIPTION_IMPLEMENTATION_HANDOFF.md, section 11) was NOT
available on this machine, so these are NOT its exact definitions; if the handoff's tests differ, the handoff wins and
these must be reconciled against it. See BLISSWORK_AEIV_INTEROPERABILITY_TEST_MATRIX.md.

All run through the REAL signed webhook / signed pull path against a REAL Postgres (RLS-enforcing role), with the in-repo
AEIV simulator standing in for AEIV. They prove BlissWork's half only; they are not evidence that the real AEIV behaves
this way. Test names start with the IOP id so the matrix maps to them one-to-one.
"""
from __future__ import annotations

import time
from datetime import datetime, timedelta, timezone

import httpx
import pytest
from sqlalchemy import text

from app import service
from app.billing import aeiv_client, entitlement, reconcile
from app.config import settings
from tests.aeiv_sim import EVENT_SECRET
from tests.integration.test_aeiv_billing import URL, _principal, as_user, env  # noqa: F401  (shared fixtures)

pytestmark = pytest.mark.integration
D = timedelta


def now():
    return datetime.now(timezone.utc)


def pay(ref, amount=3540, cur="USD", inv=None):
    return {"reference": ref, "amount_minor": amount, "currency": cur, **({"invoice_number": inv} if inv else {})}


async def ent(e, oid):
    async with e.engine.begin() as c:
        await service.set_bypass_rls(c)
        return await entitlement.get_entitlement(c, oid)


async def status_of(e, event_id):
    r = (await e.q("SELECT processing_status AS s, error FROM billing_events WHERE event_id=:i", i=event_id))[0]
    return r["s"], r["error"]


async def ledger(e, oid):
    return [r["payment_reference"] for r in await e.q("SELECT payment_reference FROM subscription_payments WHERE org_id=:o ORDER BY id", o=oid)]


async def activate(e, oid, *, sub="sub_A", version=1, qty=10, ref=None, start=None, end=None):
    s0 = start or now()
    snap = e.sim.snapshot(oid, sub=sub, version=version, qty=qty, start=s0, end=end or s0 + D(days=30), payment=pay(ref or "pay_" + sub.replace("_", "") + str(version)))
    ev = e.sim.event("subscription.activated", snap)
    assert (await e.post(ev)).status_code == 200
    return ev


# ── IOP-01 ─ valid activation ──────────────────────────────────────────────────────────────────────────────────────

async def test_IOP_01_valid_signed_activation_with_payment_evidence_activates(env):  # noqa: F811
    oid = await env.org()
    ev = await activate(env, oid, qty=12, ref="pay_ONE")
    assert await status_of(env, ev["id"]) == ("processed", None)
    s = await env.sub(oid)
    assert (s["subscription_status"], s["member_limit"], s["plan_type"], s["aeiv_subscription_id"]) == ("ACTIVE", 12, "monthly", "sub_A")
    assert (s["payment_verified_subscription_id"], s["last_payment_reference"], s["last_event_version"]) == ("sub_A", "pay_ONE", 1)
    assert s["grants_access"] is True and s["current_period_end"] > now() + D(days=29)
    assert await ledger(env, oid) == ["pay_ONE"] and (await ent(env, oid)).access


# ── IOP-02 ─ valid renewal ─────────────────────────────────────────────────────────────────────────────────────────

async def test_IOP_02_valid_renewal_with_a_new_payment_extends_the_period(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    await activate(env, oid, ref="pay_FIRST", start=s0, end=s0 + D(days=30))
    first_end = (await env.sub(oid))["current_period_end"]
    ren = env.sim.event("subscription.renewed", env.sim.snapshot(
        oid, version=2, start=s0 + D(days=30), end=s0 + D(days=60), payment=pay("pay_SECOND")))
    assert (await env.post(ren)).status_code == 200
    assert await status_of(env, ren["id"]) == ("processed", None)
    s = await env.sub(oid)
    assert s["current_period_end"] > first_end + D(days=29) and s["last_payment_reference"] == "pay_SECOND"
    assert (s["subscription_status"], s["last_event_version"]) == ("ACTIVE", 2) and await ledger(env, oid) == ["pay_FIRST", "pay_SECOND"]


async def test_IOP_02b_a_renewal_that_reuses_an_old_payment_reference_cannot_extend_the_period(env):  # noqa: F811
    """Contract 5.2: `period_end` may only move forward with a NEW payment.reference. Extra probe, not one of the 11."""
    oid = await env.org()
    s0 = now()
    await activate(env, oid, ref="pay_ONLYONE", start=s0, end=s0 + D(days=30))
    before = await env.sub(oid)
    ren = env.sim.event("subscription.renewed", env.sim.snapshot(
        oid, version=2, start=s0 + D(days=30), end=s0 + D(days=60), payment=pay("pay_ONLYONE")))   # the SAME payment, again
    assert (await env.post(ren)).status_code == 200
    s = await env.sub(oid)
    assert s["current_period_end"] == before["current_period_end"], "a replayed payment bought a second month"
    assert (await status_of(env, ren["id"]))[0] == "conflict"


# ── IOP-03 ─ invalid or missing payment evidence ───────────────────────────────────────────────────────────────────

async def test_IOP_03_missing_or_invalid_payment_evidence_never_grants_access(env):  # noqa: F811
    oid = await env.org()
    s0 = now()

    async def send(version, **kw):
        snap = env.sim.snapshot(oid, version=version, start=s0, end=s0 + D(days=30), **kw)
        snap = {k: v for k, v in snap.items() if not (k == "payment" and v is None)}
        ev = env.sim.event("subscription.activated", snap)
        assert (await env.post(ev)).status_code == 200            # always 200: AEIV must never park a signed event as dead
        return ev

    no_pay = env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30))
    no_pay.pop("payment")
    ev1 = env.sim.event("subscription.activated", no_pay)
    assert (await env.post(ev1)).status_code == 200
    assert (await status_of(env, ev1["id"]))[0] == "processed" and "no payment.reference" in (await status_of(env, ev1["id"]))[1]
    empty = await send(2, payment={})                                         # an empty payment object is no evidence
    assert "no payment.reference" in (await status_of(env, empty["id"]))[1]
    blank = await send(3, payment={"reference": "   "})                       # a blank reference is not evidence
    assert (await status_of(env, blank["id"]))[0] == "conflict"
    wrong_amount = await send(4, payment=pay("pay_X", amount=1))              # paid something else than the subscription costs
    assert (await status_of(env, wrong_amount["id"]))[0] == "conflict"
    wrong_ccy = await send(5, payment=pay("pay_Y", cur="EUR"))
    assert (await status_of(env, wrong_ccy["id"]))[0] == "conflict"
    s = await env.sub(oid)                                                    # after all of that: still the untouched trial
    assert s["aeiv_subscription_id"] is None and s["payment_verified_subscription_id"] is None and s["grants_access"] is False
    assert s["subscription_status"] == "TRIAL_ACTIVE" and s["member_limit"] == 9 and await ledger(env, oid) == []


async def test_IOP_03b_grants_access_true_alone_is_not_payment(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    snap = env.sim.snapshot(oid, grants=True, start=s0, end=s0 + D(days=30))
    snap.pop("payment")
    assert (await env.post(env.sim.event("subscription.activated", snap))).status_code == 200
    assert (await env.sub(oid))["subscription_status"] == "TRIAL_ACTIVE"
    for st in ("pending", "created", "incomplete", "unpaid", "failed", "payment_failed"):  # unpaid states, evidence attached
        snap = env.sim.snapshot(oid, version=2, status=st, grants=False, start=s0, end=s0 + D(days=30), payment=pay("pay_NOPE"))
        assert (await env.post(env.sim.event("subscription.updated", snap))).status_code == 200
    s = await env.sub(oid)
    assert s["aeiv_subscription_id"] is None and not (await ent(env, oid)).paid


async def test_IOP_03c_a_browser_redirect_cannot_activate(env, as_user):  # noqa: F811
    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    r = await env.client.get("/auth/billing/status?billing=return&status=success&paid=true&payment_id=pay_FORGED&plan=annual&seats=500")
    assert r.status_code == 200 and r.json()["status"] == "TRIAL_ACTIVE"
    s = await env.sub(oid)
    assert s["aeiv_subscription_id"] is None and s["member_limit"] == 9 and await ledger(env, oid) == []


async def test_IOP_03d_an_aeiv_order_checkout_session_or_invoice_id_is_not_payment_evidence(env):  # noqa: F811
    oid = await env.org()
    for i, ref in enumerate(("order_AEIV_INTERNAL_123", "cs_live_a1b2c3", "checkout_session_9", "inv_000123", "sub_A", "evt_01J8Z3", "pay", "pay_", "PAY_X1", "12345", "pay_x y")):
        await activate(env, oid, version=1 + i, ref=ref)
    assert {r["s"] for r in await env.q("SELECT processing_status AS s FROM billing_events")} == {"conflict"}
    s = await env.sub(oid)
    assert s["subscription_status"] == "TRIAL_ACTIVE" and s["aeiv_subscription_id"] is None and await ledger(env, oid) == []
    await activate(env, oid, version=50, ref="pay_Nf3JYh8TQwK2LzA")       # a real-looking Razorpay payment id is accepted
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE"


# ── IOP-04 ─ invalid event authentication ──────────────────────────────────────────────────────────────────────────

@pytest.mark.parametrize("case", ["bad_signature", "tampered_body", "wrong_secret", "stale_timestamp", "future_timestamp",
                                  "unknown_key_id", "missing_signature", "malformed_signature", "missing_key_id"])
async def test_IOP_04_an_unauthenticated_event_is_rejected_401_and_never_stored_or_applied(env, case):  # noqa: F811
    oid = await env.org()
    s0 = now()
    ev = env.sim.event("subscription.activated", env.sim.snapshot(oid, qty=10, start=s0, end=s0 + D(days=30)))
    raw, h = env.sim.sign(ev)
    if case == "bad_signature":
        h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    elif case == "tampered_body":
        raw = raw.replace(b'"quantity":10', b'"quantity":9999')
    elif case == "wrong_secret":
        raw, h = env.sim.sign(ev, secret="x" * 40)
    elif case == "stale_timestamp":
        raw, h = env.sim.sign(ev, t=int(time.time()) - 400)
    elif case == "future_timestamp":
        raw, h = env.sim.sign(ev, t=int(time.time()) + 400)
    elif case == "unknown_key_id":
        h["X-AEIV-Key-Id"] = "nope"
    elif case == "missing_signature":
        del h["X-AEIV-Signature"]
    elif case == "malformed_signature":
        h["X-AEIV-Signature"] = "garbage"
    else:
        del h["X-AEIV-Key-Id"]
    r = await env.client.post(URL, content=raw, headers=h)
    assert r.status_code == 401 and r.json() == {"error": "unauthorized"}
    assert await env.n_events() == 0 and (await env.sub(oid))["subscription_status"] == "TRIAL_ACTIVE"


@pytest.mark.parametrize("secrets", ["", "   ", "no-colon-here"])
async def test_IOP_04b_missing_or_malformed_secrets_answer_503_so_aeiv_retries(env, monkeypatch, secrets):  # noqa: F811
    oid = await env.org()
    s0 = now()
    ev = env.sim.event("subscription.activated", env.sim.snapshot(oid, start=s0, end=s0 + D(days=30)))
    monkeypatch.setattr(settings, "aeiv_event_secrets", secrets)
    r = await env.post(ev)
    assert r.status_code == 503 and r.json() == {"error": "unavailable"}
    assert await env.n_events() == 0 and (await env.sub(oid))["subscription_status"] == "TRIAL_ACTIVE"


async def test_IOP_04c_a_rotated_secret_still_verifies_and_a_pull_signed_by_us_verifies_at_aeiv(env, monkeypatch):  # noqa: F811
    oid = await env.org()
    s0 = now()
    monkeypatch.setattr(settings, "aeiv_event_secrets", f"old:{'o' * 40},av1:{EVENT_SECRET}")
    await activate(env, oid)
    assert (await env.sub(oid))["subscription_status"] == "ACTIVE"
    env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=10, start=s0, end=s0 + D(days=30), payment=pay("pay_ROT")))
    assert (await reconcile.pull_snapshot(oid)).status == "processed" and env.sim.bad_signature_seen == 0


# ── IOP-05 ─ invalid snapshot ──────────────────────────────────────────────────────────────────────────────────────

async def test_IOP_05_an_invalid_or_unavailable_snapshot_is_never_read_as_an_activation(env, as_user):  # noqa: F811
    oid = await env.org()
    s0 = now()
    base = dict(start=s0, end=s0 + D(days=30))

    async def pull():
        """The same code the refresh endpoint runs (the endpoint itself is rate-limited, so it is exercised below)."""
        try:
            out = await reconcile.pull_snapshot(oid)
            return out.status if out else "no_subscription"
        except aeiv_client.AeivError as exc:
            return f"error:{exc.status}"

    async def still_trial():
        s = await env.sub(oid)
        assert s["aeiv_subscription_id"] is None and s["subscription_status"] == "TRIAL_ACTIVE" and await ledger(env, oid) == []

    # contradictory: pending but "grants_access" -> an inconsistent snapshot, applied by nobody
    env.sim.subs[oid] = env.sim.snapshot(oid, status="pending", grants=True, **base) | {"payment": pay("pay_P")}
    assert await pull() == "conflict"
    await still_trial()
    # wrong interval for the period, bad sku, seats out of range, bad currency (a new version each: the pull's event id is (sub, version))
    for i, bad in enumerate(({"plan": "weekly"}, {"qty": 0}, {"qty": 10_001}, {"sku": "BLISS_SEAT_ANNUAL"}, {"currency": "dollars"})):
        env.sim.subs[oid] = env.sim.snapshot(oid, version=2 + i, **base, **bad)
        assert await pull() == "conflict", bad
        await still_trial()
    # malformed: no version / no subscription id -> "no subscription", not an activation
    for hole in ("version", "aeiv_subscription_id"):
        snap = env.sim.snapshot(oid, version=30, **base)
        snap.pop(hole)
        env.sim.subs[oid] = snap
        assert await pull() == "no_subscription"
        await still_trial()
    # AEIV unavailable / garbage: 5xx, 401, 200 that is not JSON, 200 that is not an object -> an error, nothing applied
    for resp in (httpx.Response(503), httpx.Response(401, json={"error": "unauthorized"}), httpx.Response(200, content=b"<html>oops</html>"),
                 httpx.Response(200, json=["not", "an", "object"]), httpx.Response(200, json={"object": "subscription"})):
        aeiv_client.set_transport(httpx.MockTransport(lambda req, resp=resp: resp))
        got = await pull()
        assert got.startswith("error:") or got == "no_subscription", got
        await still_trial()
    # AEIV says there is nothing for this organisation
    aeiv_client.set_transport(httpx.MockTransport(lambda req: httpx.Response(404, json={"error": "not_found", "message": "unknown"})))
    assert await pull() == "no_subscription"
    await still_trial()
    # and through the real endpoint: an unavailable AEIV is a 502 to the admin, not a success
    as_user(await _principal(env, oid, admin=True))
    aeiv_client.set_transport(httpx.MockTransport(lambda req: httpx.Response(503)))
    assert (await env.client.post("/auth/billing/refresh")).status_code == 502
    await still_trial()


async def test_IOP_05b_a_snapshot_for_another_organisation_is_not_applied_to_either(env):  # noqa: F811
    """Organisation binding: a pull for A that answers with B's subscription must not change B (or A)."""
    a, b = await env.org(), await env.org()
    s0 = now()
    env.sim.subs[a] = env.sim.snapshot(b, sub="sub_OF_B", start=s0, end=s0 + D(days=30), payment=pay("pay_B"))   # keyed under A
    a_before, b_before = await env.sub(a), await env.sub(b)
    try:
        await reconcile.pull_snapshot(a)
    except aeiv_client.AeivError:
        pass                                                                   # refusing loudly is fine as well
    assert await env.sub(a) == a_before and await env.sub(b) == b_before


# ── IOP-06 ─ valid snapshot ────────────────────────────────────────────────────────────────────────────────────────

async def test_IOP_06_a_valid_signed_snapshot_is_applied_once_and_a_stale_one_is_refused(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    env.sim.subs[oid] = env.sim.snapshot(oid, version=3, qty=11, start=s0, end=s0 + D(days=30), payment=pay("pay_S3"))
    out = await reconcile.pull_snapshot(oid)
    assert out is not None and out.status == "processed"
    s = await env.sub(oid)
    assert (s["subscription_status"], s["member_limit"], s["last_event_version"], s["payment_verified_subscription_id"]) == ("ACTIVE", 11, 3, "sub_A")
    assert (await reconcile.pull_snapshot(oid)).status in ("processed", "stale") and await ledger(env, oid) == ["pay_S3"]   # idempotent
    env.sim.subs[oid] = env.sim.snapshot(oid, version=2, qty=99, start=s0, end=s0 + D(days=30), payment=pay("pay_S2"))      # an OLDER snapshot
    assert (await reconcile.pull_snapshot(oid)).status == "stale"
    s = await env.sub(oid)
    assert s["member_limit"] == 11 and s["last_event_version"] == 3 and await ledger(env, oid) == ["pay_S3"]


async def test_IOP_06b_a_valid_snapshot_without_payment_evidence_is_recorded_but_grants_nothing(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    snap = env.sim.snapshot(oid, version=1, start=s0, end=s0 + D(days=30))
    snap.pop("payment")
    env.sim.subs[oid] = snap                                                   # grants_access=true, status=active, no payment
    out = await reconcile.pull_snapshot(oid)
    assert out.status == "processed" and out.detail == "not_entitled"
    s = await env.sub(oid)
    assert s["aeiv_subscription_id"] is None and s["subscription_status"] == "TRIAL_ACTIVE"


# ── IOP-07 ─ the minimal subscription.deleted payload ──────────────────────────────────────────────────────────────

async def test_IOP_07_the_minimal_deletion_payload_is_accepted_stored_and_processed(env):  # noqa: F811
    oid = await env.org()
    await activate(env, oid)
    d = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_A", "version": 2})
    assert set(d["data"]) == {"aeiv_subscription_id", "version"}
    r = await env.post(d)
    assert r.status_code == 200 and r.json() == {"received": True}
    row = (await env.q("SELECT processing_status AS s, aeiv_subscription_id AS sub, version, org_id::text AS org FROM billing_events WHERE event_id=:i", i=d["id"]))[0]
    assert (row["s"], row["sub"], row["version"]) == ("processed", "sub_A", 2) and row["org"] == oid
    assert (await env.sub(oid))["aeiv_status"] == "deleted"


# ── IOP-08 ─ deletion resolves the organisation through aeiv_subscription_id ───────────────────────────────────────

async def test_IOP_08_deletion_resolves_the_organisation_through_the_stored_subscription_mapping(env):  # noqa: F811
    a, b, c = await env.org(), await env.org(), await env.org()
    await activate(env, a, sub="sub_1")
    await activate(env, b, sub="sub_2")
    c_before = await env.sub(c)                                                # an org with no subscription at all
    b_before = await env.sub(b)
    d = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_1", "version": 2})
    assert (await env.post(d)).status_code == 200
    sa = await env.sub(a)
    assert (sa["aeiv_status"], sa["grants_access"], sa["subscription_status"]) == ("deleted", False, "ACTIVE") and (await ent(env, a)).access
    assert await env.sub(b) == b_before and (await ent(env, b)).access         # the other subscription's org is untouched
    assert await env.sub(c) == c_before
    # no match -> a durable orphan, nobody revoked
    d2 = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_NONE", "version": 5})
    assert (await env.post(d2)).status_code == 200
    assert (await status_of(env, d2["id"]))[0] == "orphaned" and await env.sub(b) == b_before
    # two holders -> refused, nobody revoked
    async with env.engine.begin() as cx:
        await service.set_bypass_rls(cx)
        await cx.execute(text("UPDATE organization_subscriptions SET aeiv_subscription_id='sub_2' WHERE org_id=:o"), {"o": c})
    d3 = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_2", "version": 7})
    assert (await env.post(d3)).status_code == 200
    assert (await status_of(env, d3["id"]))[0] == "conflict" and (await ent(env, b)).access


# ── IOP-09 ─ duplicate and replayed events ─────────────────────────────────────────────────────────────────────────

async def test_IOP_09_duplicate_and_replayed_events_apply_exactly_once(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    act = await activate(env, oid, ref="pay_R1", start=s0, end=s0 + D(days=30))
    ren = env.sim.event("subscription.renewed", env.sim.snapshot(oid, version=2, start=s0 + D(days=30), end=s0 + D(days=60), payment=pay("pay_R2")))
    dele = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_A", "version": 3})
    for e_ in (ren, dele):
        assert (await env.post(e_)).status_code == 200
    state = await env.sub(oid)
    n_ledger, n_transitions, n_events = await ledger(env, oid), len(await env.q("SELECT 1 FROM subscription_transitions WHERE org_id=:o", o=oid)), await env.n_events()
    outbox_before = (await env.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='billing.notice'"))[0]["n"]
    for _ in range(3):                                                          # replay every event, in order and shuffled
        for e_ in (act, ren, dele, dele, ren, act):
            assert (await env.post(e_)).status_code == 200
    assert await env.sub(oid) == state and await ledger(env, oid) == n_ledger == ["pay_R1", "pay_R2"]
    assert len(await env.q("SELECT 1 FROM subscription_transitions WHERE org_id=:o", o=oid)) == n_transitions and await env.n_events() == n_events == 3
    assert (await env.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='billing.notice'"))[0]["n"] == outbox_before   # no second notice
    # the feed hands the same events again (webhook-delivered ones are read when the feed reaches them): still nothing new
    assert await reconcile.pull_events() == 0 and await env.sub(oid) == state and await env.n_events() == 3
    assert await reconcile.pull_events() == 0


# ── IOP-10 ─ version ordering and stale events ─────────────────────────────────────────────────────────────────────

async def test_IOP_10_versions_only_move_forward_and_stale_events_change_nothing(env):  # noqa: F811
    oid = await env.org()
    s0 = now()
    v = {n: env.sim.event("subscription.updated", env.sim.snapshot(oid, version=n, qty=20 - n, start=s0, end=s0 + D(days=30), payment=pay(f"pay_V{n}")))
         for n in (1, 2, 3, 4)}
    for n in (3, 1, 4, 2):                                                      # out of order
        assert (await env.post(v[n])).status_code == 200
    s = await env.sub(oid)
    assert (s["last_event_version"], s["member_limit"]) == (4, 16)      # (quantities FALL with the version: a rise needs a seat purchase)
    assert [(await status_of(env, v[n]["id"]))[0] for n in (1, 2, 3, 4)] == ["stale", "stale", "processed", "processed"]
    same = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=4, qty=99, start=s0, end=s0 + D(days=30), payment=pay("pay_V4")))
    assert (await env.post(same)).status_code == 200 and (await status_of(env, same["id"]))[0] == "stale"   # an equal version is not newer
    old_delete = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_A", "version": 2})
    assert (await env.post(old_delete)).status_code == 200 and (await status_of(env, old_delete["id"]))[0] == "stale"
    s = await env.sub(oid)
    assert (s["last_event_version"], s["member_limit"], s["subscription_status"], s["aeiv_status"]) == (4, 16, "ACTIVE", "active")
    assert (await ent(env, oid)).access                                          # a stale deletion changes nothing
    assert (await env.post(env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_A", "version": 5}))).status_code == 200
    assert (await env.sub(oid))["last_event_version"] == 5 and (await env.sub(oid))["aeiv_status"] == "deleted"   # a newer one is recorded


# ── IOP-11 ─ cross-organisation isolation ──────────────────────────────────────────────────────────────────────────

async def test_IOP_11_one_organisation_can_never_change_or_see_another(env):  # noqa: F811
    a, b = await env.org(), await env.org()
    await activate(env, a, sub="sub_OF_A", qty=40)
    await activate(env, b, sub="sub_OF_B", qty=5)
    # B cannot claim A's subscription, even with a paid, valid-looking snapshot
    s0 = now()
    steal = env.sim.event("subscription.updated", env.sim.snapshot(b, sub="sub_OF_A", version=9, qty=500, start=s0, end=s0 + D(days=30), payment=pay("pay_STEAL")))
    assert (await env.post(steal)).status_code == 200
    st, err = await status_of(env, steal["id"])
    assert st == "conflict" and "another organization" in err
    sa, sb = await env.sub(a), await env.sub(b)
    assert (sa["member_limit"], sa["aeiv_subscription_id"]) == (40, "sub_OF_A") and (sb["member_limit"], sb["aeiv_subscription_id"]) == (5, "sub_OF_B")
    # A's deletion revokes A only
    assert (await env.post(env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_OF_A", "version": 20}))).status_code == 200
    assert (await env.sub(a))["aeiv_status"] == "deleted" and (await ent(env, b)).access and (await env.sub(b)) == sb
    # at the database: an org-scoped session sees only its own rows (RLS), never the other organisation's
    async with env.engine.begin() as c:
        await service.set_org_guc(c, b)
        rows = (await c.execute(text("SELECT org_id::text FROM organization_subscriptions"))).all()
        sees_a = (await c.execute(text("SELECT count(*) FROM subscription_payments WHERE org_id=:o"), {"o": a})).scalar()
    assert [r[0] for r in rows] == [b] and sees_a == 0
    # payments are recorded against the organisation whose subscription they paid for
    assert await ledger(env, a) == ["pay_subOFA1"] and await ledger(env, b) == ["pay_subOFB1"]
