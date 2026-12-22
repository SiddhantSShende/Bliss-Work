"""Seat purchase: the acknowledgement vocabulary, recovery of a refused purchase, the add-seats feature flag, hostile payloads.
Real Postgres, driven by the in-repo AEIV simulator (tests/aeiv_sim.py). SIMULATOR-ONLY: no real AEIV, no Razorpay.

Contract: docs/aeiv-seat-final-remediation.md (sections 5-8) and the shared vectors in tests/fixtures/aeiv_seat_contract_vectors.json."""
from __future__ import annotations

import asyncio
import json
import uuid
from datetime import timedelta
from pathlib import Path

import pytest

from app.billing import events
from app.config import Settings, settings
from app.routes import aeiv_webhook
from tests.integration.test_aeiv_billing import _principal, as_user, env  # noqa: F401  (shared fixtures)
from tests.integration.test_aeiv_seat_purchase import (  # noqa: F401  (autouse fixtures are re-used: flag ON, limiter OFF)
    D, _add_seats_enabled, _no_rate_limits, confirmation, facts, ledger, now, paid_org, request_row, request_seats)

pytestmark = pytest.mark.integration
ACK = json.loads((Path(__file__).parent.parent / "fixtures" / "aeiv_seat_contract_vectors.json").read_text())["acknowledgement"]
STATUS, OUTCOME = "x-blisswork-event-status", "x-blisswork-event-outcome"


def ack(r) -> str:
    """The canonical acknowledgement, asserted to be one of the documented six on every call."""
    assert r.status_code == 200 and r.json() == {"received": True}
    v = r.headers[STATUS]
    assert v in ACK["statuses"] == list(events.ACK_STATUSES)
    return v


async def attempts(env, eid):
    return await env.q("SELECT * FROM billing_event_attempts WHERE event_id=:e ORDER BY attempt_no", e=eid)


async def event_row(env, eid):
    return (await env.q("SELECT * FROM billing_events WHERE event_id=:e", e=eid))[0]


def fix_ceiling(monkeypatch):
    """The correction: the server's plan ceiling is AEIV's real 1000 again (only this one setting; the fixture's patches stay)."""
    monkeypatch.setattr(settings, "aeiv_max_seats_monthly", 1000)


def last_json(out: str):
    """The last indented JSON document an operator command printed (the service's own log lines are single-line JSON)."""
    s = "\n" + out
    return json.JSONDecoder().raw_decode(s[s.rfind("\n{\n") + 1:])[0]


async def setup_conflict(env, as_user, monkeypatch, *, ceiling=12):
    """A paid purchase whose confirmation is refused for a CORRECTABLE reason: the plan ceiling on this server is (mis)configured below
    the purchase. Returns (org, request claims, the confirmation event, its response)."""
    oid, s0 = await paid_org(env, qty=10)
    claims = await request_seats(env, as_user, oid, 5)
    monkeypatch.setattr(settings, "aeiv_max_seats_monthly", ceiling)
    ev = confirmation(env, oid, claims["jti"], s0)
    r = await env.post(ev)
    assert ack(r) == "conflict"
    s = await env.sub(oid)
    assert s["member_limit"] == 10 and (await request_row(env, claims["jti"]))["status"] == "pending"
    return oid, claims, ev, s0


# ── 5. the acknowledgement vocabulary ────────────────────────────────────────────────────────────────────────────────

def test_the_documented_vocabulary_is_exactly_six_statuses():
    assert ACK["statuses"] == ["applied", "duplicate", "received", "conflict", "orphaned", "failed"] == list(events.ACK_STATUSES)
    assert set(ACK["sender_behaviour"]) == set(ACK["statuses"]) and ACK["header"] == "X-BlissWork-Event-Status"


@pytest.mark.parametrize("status,detail,seat,expected", [
    (events.PROCESSED, events.SEATS_GRANTED, True, "applied"),
    (events.PROCESSED, None, False, "applied"),                         # an ordinary event, finally decided
    (events.PROCESSED, "not_entitled", False, "applied"),
    (events.PROCESSED, "already_done", True, "duplicate"),
    (events.PROCESSED, events.SEAT_REPLAY, True, "duplicate"),
    (events.PROCESSED, "seat_purchase_pending", False, "received"),
    (events.PROCESSED, "expected_post_deletion", True, "conflict"),     # a seat purchase that was NOT granted is never success
    (events.PROCESSED, None, True, "conflict"),
    (events.STALE, None, False, "duplicate"),
    (events.CONFLICT, "invalid_snapshot", True, "conflict"),
    (events.ORPHANED, None, True, "orphaned"),
    (events.FAILED, "RuntimeError", True, "failed"),
    (events.RECEIVED, "in_progress", True, "received"),
    ("something_new", None, True, "failed"),                           # an unknown internal status is never reported as success
])
def test_the_outcome_to_acknowledgement_mapping(status, detail, seat, expected):
    assert events.ack_status(events.Outcome(status, detail=detail), carries_seat_purchase=seat) == expected


async def test_applied_then_duplicate_and_the_seats_are_granted_once(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)
    r = await env.post(ev)
    assert ack(r) == "applied" and r.headers[OUTCOME] == "seats_granted"
    for _ in range(3):
        again = await env.post(ev)
        assert ack(again) == "duplicate"
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2


async def test_an_ordinary_event_is_applied_and_its_old_duplicate_is_a_duplicate(env):
    oid = await env.org()
    s0 = now()
    act = env.sim.event("subscription.activated", env.sim.snapshot(oid, version=1, qty=10, start=s0, end=s0 + D(days=30)))
    assert ack(await env.post(act)) == "applied"
    assert ack(await env.post(act)) == "duplicate"
    upd = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=10, start=s0, end=s0 + D(days=30), cancel=True,
                                                                 payment=None))
    assert ack(await env.post(upd)) == "applied"            # existing non-seat events keep working
    old = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=2, qty=10, start=s0, end=s0 + D(days=30), payment=None))
    assert ack(await env.post(old)) == "duplicate"           # stale, no seat purchase inside: superseded, nothing to do


async def test_received_when_processing_does_not_finish_and_a_redelivery_completes_it(env, as_user, monkeypatch):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)

    async def never(*a, **k):
        await asyncio.sleep(5)

    with monkeypatch.context() as m:
        m.setattr(aeiv_webhook, "_PROCESS_BUDGET_SECONDS", 0.05)
        m.setattr(events, "process_event", never)
        assert ack(await env.post(ev)) == "received"          # a timeout inside BlissWork is NOT an application
    assert (await event_row(env, ev["id"]))["processing_status"] == "received" and (await env.sub(oid))["member_limit"] == 10
    assert ack(await env.post(ev)) == "applied"               # the re-delivery finishes it
    assert (await env.sub(oid))["member_limit"] == 15


async def test_failed_processing_is_reported_failed_and_recovers_on_redelivery(env, as_user, monkeypatch):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)

    async def boom(*a, **k):
        raise RuntimeError("simulated BlissWork bug")

    with monkeypatch.context() as m:
        m.setattr(events, "_apply", boom)
        assert ack(await env.post(ev)) == "failed"
    assert (await event_row(env, ev["id"]))["processing_status"] == "failed" and (await env.sub(oid))["member_limit"] == 10
    assert ack(await env.post(ev)) == "applied" and (await env.sub(oid))["member_limit"] == 15
    (a,) = await attempts(env, ev["id"])
    assert (a["source"], a["previous_status"], a["result_status"]) == ("redelivery", "failed", "processed")


async def test_an_event_for_an_unknown_organisation_is_orphaned(env):
    s0 = now()
    ev = env.sim.event("subscription.activated", env.sim.snapshot(str(uuid.uuid4()), start=s0, end=s0 + D(days=30)), record=False)
    assert ack(await env.post(ev)) == "orphaned"


async def test_a_signed_body_with_no_identity_is_failed_not_silent(env):
    oid = await env.org()
    ev = env.sim.event("subscription.updated", env.sim.snapshot(oid, start=now(), end=now() + D(days=30)), record=False)
    ev["id"] = ""
    r = await env.post(ev)
    assert r.status_code == 200 and r.headers[STATUS] == "failed" and r.headers[OUTCOME] == "unidentifiable"


async def test_a_conflict_is_reported_as_conflict_and_never_as_success(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    r = await env.post(confirmation(env, oid, claims["jti"], s0, qty=20, prev=15))
    assert ack(r) == "conflict" and (await env.sub(oid))["member_limit"] == 10


# ── 6. safe recovery of a refused purchase ───────────────────────────────────────────────────────────────────────────

async def test_a_correctable_conflict_is_recovered_by_an_operator_without_a_new_payment_or_event_id(env, as_user, monkeypatch):
    oid, claims, ev, _ = await setup_conflict(env, as_user, monkeypatch)
    before_events = await env.n_events()
    stored_before = (await event_row(env, ev["id"]))["payload"]
    assert "AEIV sells at most 12" in (await event_row(env, ev["id"]))["error"]
    fix_ceiling(monkeypatch)                                 # the problem is corrected (the ceiling is right again)
    out = await events.reprocess(ev["id"], source="operator", actor="ops-1", reason="ceiling setting corrected")
    assert (out.status, out.detail) == ("processed", "seats_granted")
    assert events.ack_status(out, carries_seat_purchase=True) == "applied"
    s = await env.sub(oid)
    assert s["member_limit"] == 15 and s["current_period_end"] is not None
    req = await request_row(env, claims["jti"])
    assert req["status"] == "applied" and req["payment_reference"] == "pay_SEATS1" and req["applied_event_id"] == ev["id"]
    assert len(await ledger(env, oid)) == 2                  # the original activation payment + this ONE incremental payment
    assert await env.n_events() == before_events             # no new event id was created
    assert (await event_row(env, ev["id"]))["payload"] == stored_before          # the original evidence, untouched
    (a,) = await attempts(env, ev["id"])
    assert (a["source"], a["actor"], a["reason"], a["previous_status"], a["result_status"], a["result_detail"]) == (
        "operator", "ops-1", "ceiling setting corrected", "conflict", "processed", "seats_granted")
    assert "AEIV sells at most 12" in a["previous_error"] and a["finished_at"] is not None


async def test_aeivs_requeue_of_the_same_event_id_recovers_it_after_the_fix_and_is_throttled_before(env, as_user, monkeypatch):
    oid, claims, ev, _ = await setup_conflict(env, as_user, monkeypatch)
    assert ack(await env.post(ev)) == "conflict"             # a requeue BEFORE the fix is evaluated again and stays refused
    assert ack(await env.post(ev)) == "conflict"             # ... and a second one within the minute is throttled (no new attempt)
    assert len(await attempts(env, ev["id"])) == 1
    fix_ceiling(monkeypatch)
    out = await events.reprocess(ev["id"], source="operator", actor="ops-2", reason="fixed")   # an operator is never throttled
    assert out.detail == "seats_granted" and (await env.sub(oid))["member_limit"] == 15
    assert ack(await env.post(ev)) == "duplicate"            # AEIV's later requeue of the recovered event: delivered, nothing granted
    assert (await env.sub(oid))["member_limit"] == 15


async def test_the_requeue_after_the_fix_applies_when_the_throttle_has_passed(env, as_user, monkeypatch):
    oid, claims, ev, _ = await setup_conflict(env, as_user, monkeypatch)
    fix_ceiling(monkeypatch)
    assert ack(await env.post(ev)) == "applied"              # no earlier attempt: the very first requeue after the fix applies it
    assert (await env.sub(oid))["member_limit"] == 15 and (await attempts(env, ev["id"]))[0]["source"] == "redelivery"


@pytest.mark.parametrize("why,kw", [
    ("a checkout request BlissWork never issued", dict(rid="b" * 32)),
    ("quantity arithmetic that does not add up", dict(qty=20, added=5, prev=10)),
    ("evidence that is not captured", dict(cp={"status": "authorized"})),
])
async def test_a_permanent_conflict_stays_a_conflict_and_changes_nothing(env, as_user, why, kw):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    kw = dict(kw)
    rid = kw.pop("rid", claims["jti"])
    before = await env.sub(oid)
    ev = confirmation(env, oid, rid, s0, **kw)
    assert ack(await env.post(ev)) == "conflict"
    out = await events.reprocess(ev["id"], source="operator", actor="ops", reason="try")
    assert out.status == "conflict" and events.ack_status(out, carries_seat_purchase=True) == "conflict"
    s = await env.sub(oid)
    assert s["member_limit"] == 10 and facts(s) == facts(before) and len(await ledger(env, oid)) == 1
    assert (await request_row(env, claims["jti"]))["status"] == "pending"
    (a,) = await attempts(env, ev["id"])
    assert a["previous_status"] == "conflict" and a["result_status"] == "conflict"


async def test_a_second_recovery_request_is_refused_and_grants_nothing(env, as_user, monkeypatch):
    oid, claims, ev, _ = await setup_conflict(env, as_user, monkeypatch)
    fix_ceiling(monkeypatch)
    assert (await events.reprocess(ev["id"], source="operator", actor="a", reason="r")).detail == "seats_granted"
    again = await events.reprocess(ev["id"], source="operator", actor="a", reason="r")
    assert (again.status, again.detail) == ("processed", "not_recoverable")
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2 and len(await attempts(env, ev["id"])) == 1


async def test_concurrent_recovery_attempts_grant_the_seats_once(env, as_user, monkeypatch):
    oid, claims, ev, _ = await setup_conflict(env, as_user, monkeypatch)
    fix_ceiling(monkeypatch)
    outs = await asyncio.gather(*[events.reprocess(ev["id"], source="operator", actor=f"ops-{i}", reason="race") for i in range(4)])
    assert sorted(o.detail for o in outs).count("seats_granted") == 1
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2
    assert len(await attempts(env, ev["id"])) == 1


async def test_recovery_of_an_already_applied_event_is_refused(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ev = confirmation(env, oid, claims["jti"], s0)
    assert ack(await env.post(ev)) == "applied"
    out = await events.reprocess(ev["id"], source="operator", actor="a", reason="r")
    assert out.detail == "not_recoverable" and (await env.sub(oid))["member_limit"] == 15 and not await attempts(env, ev["id"])


async def test_recovery_needs_an_actor_a_reason_and_a_known_event(env):
    with pytest.raises(ValueError):
        await events.reprocess("evt_x", source="operator", actor="", reason="r")
    with pytest.raises(ValueError):
        await events.reprocess("evt_x", source="operator", actor="a", reason="  ")
    with pytest.raises(ValueError):
        await events.reprocess("evt_x", source="web", actor="a", reason="r")
    assert (await events.reprocess("evt_nope", source="operator", actor="a", reason="r")).detail == "missing"


async def test_a_confirmation_for_another_organisations_request_is_refused_for_both_organisations(env, as_user):
    a, a0 = await paid_org(env, sub="sub_A")
    b, b0 = await paid_org(env, sub="sub_B")
    claims = await request_seats(env, as_user, a, 5)                      # the request belongs to A
    ev = confirmation(env, b, claims["jti"], b0, sub="sub_B")              # ... AEIV names it on B's subscription
    assert ack(await env.post(ev)) == "conflict"
    assert (await events.reprocess(ev["id"], source="operator", actor="a", reason="r")).status == "conflict"
    assert (await env.sub(a))["member_limit"] == 10 and (await env.sub(b))["member_limit"] == 10
    assert (await request_row(env, claims["jti"]))["status"] == "pending"


async def test_payment_reference_and_operation_replays_cannot_grant_again(env, as_user):
    oid, s0 = await paid_org(env)
    c1 = await request_seats(env, as_user, oid, 5)
    first = confirmation(env, oid, c1["jti"], s0)
    assert ack(await env.post(first)) == "applied"
    c2 = await request_seats(env, as_user, oid, 5)
    same_payment = confirmation(env, oid, c2["jti"], s0, qty=20, prev=15, version=3, ref="pay_SEATS1")            # a payment already used
    assert ack(await env.post(same_payment)) == "conflict"
    op = "chg_" + (first["data"]["change_payment"]["operation_id"][4:])
    same_op = confirmation(env, oid, c2["jti"], s0, qty=20, prev=15, version=3, ref="pay_SEATS2", cp={"operation_id": op})  # an operation already applied
    assert ack(await env.post(same_op)) == "conflict"
    for e in (same_payment, same_op):
        assert (await events.reprocess(e["id"], source="operator", actor="a", reason="r")).status == "conflict"
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2
    assert (await request_row(env, c2["jti"]))["status"] == "pending"


async def test_the_exact_same_purchase_under_a_new_event_id_is_a_duplicate(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    first = confirmation(env, oid, claims["jti"], s0)
    assert ack(await env.post(first)) == "applied"
    again = confirmation(env, oid, claims["jti"], s0, version=3)           # same operation, payment and checkout request; new id and version
    r = await env.post(again)
    assert ack(r) == "duplicate" and r.headers[OUTCOME] == "seat_purchase_replay"
    assert (await env.sub(oid))["member_limit"] == 15 and len(await ledger(env, oid)) == 2


async def test_a_stale_event_carrying_a_purchase_that_was_never_applied_is_a_conflict_not_a_duplicate(env, as_user):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    ren = env.sim.event("subscription.updated", env.sim.snapshot(oid, version=5, qty=10, start=s0, end=s0 + D(days=30), payment=None))
    assert ack(await env.post(ren)) == "applied"
    late = confirmation(env, oid, claims["jti"], s0, version=3)            # the purchase's event arrives after version 5 was recorded
    r = await env.post(late)
    assert ack(r) == "conflict" and r.headers[OUTCOME] == "stale_unapplied_seat_purchase"
    assert (await env.sub(oid))["member_limit"] == 10 and (await request_row(env, claims["jti"]))["status"] == "pending"


async def test_a_died_recovery_is_finished_by_the_worker(env, as_user, monkeypatch):
    oid, claims, ev, _ = await setup_conflict(env, as_user, monkeypatch)
    fix_ceiling(monkeypatch)

    async def killed(*a, **k):
        raise asyncio.CancelledError()                      # the process died between "reset to received" and "evaluate"

    with monkeypatch.context() as m:
        m.setattr(events, "process_event", killed)
        with pytest.raises(asyncio.CancelledError):
            await events.reprocess(ev["id"], source="operator", actor="ops", reason="fixed")
    assert (await event_row(env, ev["id"]))["processing_status"] == "received" and (await env.sub(oid))["member_limit"] == 10
    (a,) = await attempts(env, ev["id"])
    assert a["finished_at"] is None and a["result_status"] is None                  # recorded as unfinished, never as a success
    assert await events.process_pending() >= 1                                      # the next worker run completes it
    assert (await env.sub(oid))["member_limit"] == 15 and (await event_row(env, ev["id"]))["processing_status"] == "processed"
    assert (await request_row(env, claims["jti"]))["status"] == "applied" and len(await ledger(env, oid)) == 2


async def test_operator_diagnostics_show_the_reason_and_the_history(env, as_user, monkeypatch, capsys):
    from app.jobs import billing_event_recovery as rec

    monkeypatch.setattr(rec, "engine", env.engine)
    oid, claims, ev, _ = await setup_conflict(env, as_user, monkeypatch)
    assert await rec.list_stuck(["conflict"], 10) == 0
    listed = last_json(capsys.readouterr().out)
    (row,) = [e for e in listed["events"] if e["event_id"] == ev["id"]]
    assert row["seat_purchase"] is True and "AEIV sells at most 12" in row["error"] and row["attempts"] == 0
    assert await rec.show(ev["id"]) == 0
    shown = last_json(capsys.readouterr().out)
    assert shown["event"]["processing_status"] == "conflict" and shown["seatRequest"]["status"] == "pending"
    fix_ceiling(monkeypatch)
    assert await rec.reprocess(ev["id"], "ops-3", "ceiling fixed") == 0
    res = last_json(capsys.readouterr().out)
    assert res["ack"] == "applied" and res["detail"] == "seats_granted"
    assert await rec.reprocess(ev["id"], "ops-3", "again") == 2                      # nothing to do
    capsys.readouterr()
    assert await rec.show(ev["id"]) == 0
    assert [a["actor"] for a in last_json(capsys.readouterr().out)["attempts"]] == ["ops-3"]


# ── 7. the add-seats feature flag ────────────────────────────────────────────────────────────────────────────────────

def test_the_flag_is_off_by_default():
    assert Settings.model_fields["aeiv_add_seats_enabled"].default is False


async def test_with_the_flag_off_no_handover_is_minted_and_the_action_is_not_offered(env, as_user, monkeypatch):
    oid, _ = await paid_org(env)
    as_user(await _principal(env, oid, admin=True))
    monkeypatch.setattr(settings, "aeiv_add_seats_enabled", False)
    r = await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 3})
    assert r.status_code == 403 and r.json()["error"]["code"] == "ADD_SEATS_DISABLED"
    assert (await env.q("SELECT count(*) AS n FROM subscription_seat_requests"))[0]["n"] == 0
    assert (await env.q("SELECT count(*) AS n FROM billing_handover_tokens WHERE purpose='add_seats'"))[0]["n"] == 0
    st = (await env.client.get("/auth/billing/status")).json()
    assert st["canAddSeats"] is False and st["memberLimit"] == 10
    # ordinary subscription management is unaffected
    assert (await env.client.post("/auth/billing/handover", json={"purpose": "manage"})).status_code == 200
    monkeypatch.setattr(settings, "aeiv_add_seats_enabled", True)
    assert (await env.client.get("/auth/billing/status")).json()["canAddSeats"] is True
    assert (await env.client.post("/auth/billing/handover", json={"purpose": "add_seats", "requested_seats": 3})).status_code == 200


async def test_with_the_flag_off_an_already_paid_purchase_is_still_received_and_reconciled(env, as_user, monkeypatch):
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)                    # started while the feature was on
    monkeypatch.setattr(settings, "aeiv_add_seats_enabled", False)        # an operator switches it off before AEIV confirms
    ev = confirmation(env, oid, claims["jti"], s0)
    assert ack(await env.post(ev)) == "applied" and (await env.sub(oid))["member_limit"] == 15
    r = await env.client.post("/auth/billing/refresh")                    # reconciliation keeps working too
    assert r.status_code == 200


# ── 9. hostile and malformed payloads never grant seats ──────────────────────────────────────────────────────────────

HOSTILE = {
    "change_payment_is_a_string": dict(cp_raw="pay_SEATS1"),
    "change_payment_is_a_list": dict(cp_raw=[1, 2, 3]),
    "change_payment_is_a_number": dict(cp_raw=5),
    "additional_qty_is_a_float": dict(cp={"additional_qty": 5.0}),
    "additional_qty_is_a_bool": dict(cp={"additional_qty": True}),
    "additional_qty_is_a_string": dict(cp={"additional_qty": "5"}),
    "huge_reference": dict(cp={"reference": "pay_" + "A" * 10_000}),
    "reference_with_injection": dict(cp={"reference": "pay_X'; DROP TABLE subscription_payments;--"}),
    "amount_is_negative": dict(cp={"amount_minor": -1770}),
    "amount_is_a_float": dict(cp={"amount_minor": 17.7}),
    "currency_lowercase": dict(cp={"currency": "usd"}),
    "currency_unicode": dict(cp={"currency": "ＵＳＤ"}),
    "period_with_offset": dict(cp={"period_start": "2026-12-01T09:00:00+05:30"}),
    "request_id_with_path_chars": dict(cp={"checkout_request_id": "../../" + "a" * 26}),
    "status_is_shouted": dict(cp={"status": "CAPTURED"}),
}


@pytest.mark.parametrize("name", sorted(HOSTILE))
async def test_a_hostile_payload_is_refused_and_changes_nothing(env, as_user, name):
    spec = dict(HOSTILE[name])
    oid, s0 = await paid_org(env)
    claims = await request_seats(env, as_user, oid, 5)
    before = await env.sub(oid)
    ev = confirmation(env, oid, claims["jti"], s0, cp=spec.get("cp"))
    if "cp_raw" in spec:
        ev["data"]["change_payment"] = spec["cp_raw"]
    r = await env.post(ev)
    assert ack(r) == "conflict"
    s = await env.sub(oid)
    assert s["member_limit"] == 10 and facts(s) == facts(before) and len(await ledger(env, oid)) == 1
    assert (await request_row(env, claims["jti"]))["status"] == "pending"
