"""The AEIV events-feed PULL: its own checkpoint, bounded replay, and cursor recovery.

Two defects, both reproduced before the fix (see the report):
  1. `400 invalid_cursor` was not recovered (only `unknown_cursor` was), so a refused cursor wedged
     every run, subscription replay included.
  2. The cursor was the highest id in `billing_events`, which also holds WEBHOOK-delivered events, so a
     delivered event 3 hid a missed event 2 for good.

Real Postgres at the RLS-scoped role, the real inbox / state machine, the in-repo AEIV simulator.
billing-svc is the in-memory fake from test_donation_flow (its own version rules have their own tests).
"""
from __future__ import annotations

import asyncio
import json
import uuid
from datetime import datetime, timedelta, timezone

import httpx
import pytest
from sqlalchemy import text

from app.billing import aeiv_client, events, reconcile
from app.config import settings
from app.jobs import billing_sync
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixtures)
from tests.integration.test_billing_sync_job import job  # noqa: F401
from tests.integration.test_donation_flow import _status, bsvc, dsnap  # noqa: F401

pytestmark = pytest.mark.integration
D = timedelta


# ── helpers ─────────────────────────────────────────────────────────────────────

def paid(e, oid, *, version=1, status="paid", **kw):
    """A donation event for a fresh donation; returns the issued envelope."""
    did = str(uuid.uuid4())
    typ = {"paid": "donation.paid", "refunded": "donation.refunded"}.get(status, "donation.paid")
    return e.sim.event(typ, dsnap(did, org=oid, status=status, version=version, **kw))


async def checkpoints(e) -> list[str]:
    return [r["cursor"] for r in await e.q("SELECT cursor FROM billing_feed_checkpoints ORDER BY id")]


async def age_checkpoints(e, hours: int) -> None:
    await e.q("UPDATE billing_feed_checkpoints SET recorded_at = recorded_at - make_interval(hours => :h) RETURNING 1", h=hours)


def forwarded(e) -> list[str]:
    """event ids billing-svc was handed, in order (one entry per forwarding)."""
    return [a["eventId"] for a in e.bsvc.applied if a.get("eventId")]


def respond(status: int, body=None, *, raw: str | None = None) -> httpx.Response:
    return httpx.Response(status, content=raw.encode(), headers={"content-type": "application/json"}) if raw is not None \
        else httpx.Response(status, json=body)


async def run_ok(e) -> dict:
    assert await billing_sync.run() == 0
    return (await e.q("SELECT stats FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1"))[0]["stats"]


# ═══ Defect 1: a cursor AEIV refuses ═════════════════════════════════════════════

@pytest.mark.parametrize("code", ["invalid_cursor", "unknown_cursor"])
async def test_a_cursor_AEIV_refuses_is_recovered_by_reading_the_feed_again_from_the_start(bsvc, code):
    oid = await bsvc.org()
    bsvc.sim.cursor_code = code
    e1, e2 = paid(bsvc, oid), paid(bsvc, oid)
    await bsvc.q("INSERT INTO billing_feed_checkpoints (cursor) VALUES ('evt_AEIV_never_heard_of_this') RETURNING 1")
    stats = await run_ok(bsvc)                       # NOT degraded
    assert stats["aeiv"] == "ok" and stats["feed"]["cursor_resets"] == 1
    assert [await _status(bsvc, i["id"]) for i in (e1, e2)] == ["processed", "processed"]
    assert await checkpoints(bsvc) == [e2["id"]], "the refused cursor is gone; the checkpoint is a real AEIV id"
    bsvc.sim.feed_afters.clear()
    stats = await run_ok(bsvc)
    assert stats["feed"]["cursor_resets"] == 0 and bsvc.sim.feed_afters[0] == e2["id"], "resumes from the recorded checkpoint"


async def test_after_cursor_recovery_subscription_events_missed_by_webhook_are_still_applied(bsvc):
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    bsvc.sim.cursor_code = "invalid_cursor"
    bsvc.sim.event("subscription.activated", bsvc.sim.snapshot(oid, version=1, qty=10, start=s0, end=s0 + D(days=30)))
    bsvc.sim.event("subscription.updated", bsvc.sim.snapshot(oid, version=2, qty=15, start=s0, end=s0 + D(days=30)))
    await bsvc.q("INSERT INTO billing_feed_checkpoints (cursor) VALUES ('snap_sub_A_1') RETURNING 1")  # the OLD defect's cursor
    await run_ok(bsvc)
    s = await bsvc.sub(oid)
    assert s["member_limit"] == 15 and s["subscription_status"] == "ACTIVE"


async def test_a_refused_cursor_never_loops_AEIV_refusing_every_cursor_ends_the_run_after_one_restart(bsvc):
    oid = await bsvc.org()
    paid(bsvc, oid)
    bsvc.sim.feed_forced = respond(400, {"error": "invalid_cursor"})
    await bsvc.q("INSERT INTO billing_feed_checkpoints (cursor) VALUES ('evt_x') RETURNING 1")
    with pytest.raises(aeiv_client.AeivError) as ei:
        await reconcile.pull_feed()
    assert (ei.value.status, ei.value.code) == (400, "invalid_cursor")
    assert bsvc.sim.feed_afters == ["evt_x", None], "one restart from the beginning, then the error surfaces"


async def test_a_400_that_is_not_about_the_cursor_is_an_error_and_the_checkpoint_survives(bsvc):
    oid = await bsvc.org()
    ev = paid(bsvc, oid)
    await reconcile.pull_feed()
    cp = await checkpoints(bsvc)
    bsvc.sim.feed_forced = respond(400, {"error": "invalid_limit"})
    with pytest.raises(aeiv_client.AeivError) as ei:
        await reconcile.pull_feed()
    assert ei.value.code == "invalid_limit"
    assert bsvc.sim.feed_afters[-1] == ev["id"], "the cursor was not discarded and no restart was attempted"
    assert await checkpoints(bsvc) == cp
    bsvc.sim.feed_forced = respond(400, {"error": "invalid_cursor"})   # the SAME code without a cursor is not recoverable either
    await bsvc.q("DELETE FROM billing_feed_checkpoints RETURNING 1")
    with pytest.raises(aeiv_client.AeivError):
        await reconcile.pull_feed()


@pytest.mark.parametrize("answer", [
    respond(200, raw="<html>maintenance</html>"), respond(200, ["a list"]), respond(200, {"events": "nope"}),
    respond(200, {"has_more": False}), respond(200, {"events": [{"type": "no id"}, "junk", 7]}),
], ids=["not-json", "not-an-object", "events-not-a-list", "events-missing", "no-usable-event"])
async def test_a_malformed_feed_answer_is_an_error_never_read_as_no_events(bsvc, answer):
    oid = await bsvc.org()
    first = paid(bsvc, oid)
    await reconcile.pull_feed()
    cp = await checkpoints(bsvc)
    paid(bsvc, oid)
    bsvc.sim.feed_forced = answer
    assert await billing_sync.run() == 1             # degraded: AEIV could not be read
    stats = (await bsvc.q("SELECT stats, status FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1"))[0]
    assert stats["status"] == "degraded" and stats["stats"]["aeiv"] == "unreachable"
    assert await checkpoints(bsvc) == cp and cp == [first["id"]]
    assert await bsvc.q("SELECT 1 FROM billing_events WHERE signature_status='pulled'") != [] and len(forwarded(bsvc)) == 1


async def test_a_malformed_event_among_good_ones_is_skipped_and_the_rest_are_applied(bsvc):
    oid = await bsvc.org()
    a = paid(bsvc, oid)
    b = paid(bsvc, oid)
    bsvc.sim.feed_forced = respond(200, {"events": [a, {"type": "no id"}, b], "has_more": False})
    assert await reconcile.pull_events() == 2
    assert await checkpoints(bsvc) == [b["id"]]


@pytest.mark.parametrize("answer", [respond(401, {"error": "unauthorized"}), respond(404, {"error": "not_found"}),
                                    respond(429, {"error": "rate_limited"}), respond(500, {}),
                                    respond(503, {"error": "unavailable"})],
                         ids=["401", "404", "429", "500", "503"])
async def test_auth_rate_limit_and_server_failures_leave_the_checkpoint_alone_and_the_next_run_resumes(bsvc, answer):
    oid = await bsvc.org()
    first = paid(bsvc, oid)
    await reconcile.pull_feed()
    second = paid(bsvc, oid)
    bsvc.sim.feed_forced = answer
    with pytest.raises(aeiv_client.AeivError) as ei:
        await reconcile.pull_feed()
    assert ei.value.status == answer.status_code
    assert await checkpoints(bsvc) == [first["id"]], "no reset, no deleted checkpoint"
    bsvc.sim.feed_forced = None
    assert await reconcile.pull_events() == 1 and await _status(bsvc, second["id"]) == "processed"
    assert forwarded(bsvc).count(second["id"]) == 1


async def test_an_unreachable_AEIV_is_an_error_not_an_empty_feed(bsvc):
    def boom(req):
        raise httpx.ConnectError("down")
    aeiv_client.set_transport(httpx.MockTransport(boom))
    with pytest.raises(aeiv_client.AeivError) as ei:
        await reconcile.pull_feed()
    assert (ei.value.status, ei.value.code) == (503, "unreachable")


# ═══ Defect 2: webhook delivery must not move the pull checkpoint ════════════════

async def test_webhook_delivery_never_moves_the_pull_checkpoint(bsvc):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(3)]
    for ev in evs:
        assert (await bsvc.post(ev)).status_code == 200
    assert await checkpoints(bsvc) == []
    assert len(await bsvc.q("SELECT 1 FROM billing_events")) == 3


async def test_A_a_missed_middle_event_is_recovered_and_the_delivered_one_is_not_applied_twice(bsvc):
    oid = await bsvc.org()
    e1, e2, e3 = (paid(bsvc, oid) for _ in range(3))
    assert (await bsvc.post(e1)).status_code == 200      # delivered
    # e2: webhook lost.                                   # e3: delivered
    assert (await bsvc.post(e3)).status_code == 200
    assert forwarded(bsvc) == [e1["id"], e3["id"]]
    assert await reconcile.pull_events() == 1            # only e2 is new
    assert await _status(bsvc, e2["id"]) == "processed"
    assert sorted(forwarded(bsvc)) == sorted([e1["id"], e2["id"], e3["id"]]) and len(forwarded(bsvc)) == 3, \
        "every event reached billing-svc exactly once"
    assert await checkpoints(bsvc) == [e3["id"]]
    assert await reconcile.pull_events() == 0 and len(forwarded(bsvc)) == 3


async def test_B_an_event_seen_by_webhook_and_by_pull_has_one_side_effect_and_the_checkpoint_still_advances(bsvc):
    oid = await bsvc.org()
    ev = paid(bsvc, oid)
    assert (await bsvc.post(ev)).status_code == 200
    assert await reconcile.pull_events() == 0            # already stored: no second application
    assert forwarded(bsvc) == [ev["id"]]
    assert await checkpoints(bsvc) == [ev["id"]], "the pull recorded its own progress"
    assert (await bsvc.post(ev)).status_code == 200      # AEIV re-delivers
    assert forwarded(bsvc) == [ev["id"]]
    s = await bsvc.q("SELECT signature_status FROM billing_events")
    assert s[0]["signature_status"] == "verified", "the stored row keeps how it first arrived"


async def test_B2_webhooks_and_pulls_racing_each_other_apply_every_event_once(bsvc):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(6)]
    await asyncio.gather(reconcile.pull_feed(), *(bsvc.post(ev) for ev in evs), reconcile.pull_feed())
    await events.process_pending(limit=50)               # anything the race left for the worker
    assert sorted(forwarded(bsvc)) == sorted(e["id"] for e in evs)
    assert {r["s"] for r in await bsvc.q("SELECT processing_status AS s FROM billing_events")} == {"processed"}


async def test_a_late_subscription_event_never_rolls_back_a_newer_version(bsvc):
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    mk = lambda v, q: bsvc.sim.event("subscription.updated", bsvc.sim.snapshot(oid, version=v, qty=q, start=s0, end=s0 + D(days=30)))  # noqa: E731
    v1 = bsvc.sim.event("subscription.activated", bsvc.sim.snapshot(oid, version=1, qty=10, start=s0, end=s0 + D(days=30)))
    v2 = mk(2, 20)
    bsvc.sim.hidden.add(v1["id"])
    assert (await bsvc.post(v2)).status_code == 200      # v2 delivered; v1 not yet committed at AEIV
    await reconcile.pull_feed()
    bsvc.sim.commit(v1["id"])
    await reconcile.pull_feed()                          # replay finds v1 late
    assert await _status(bsvc, v1["id"]) == "stale"
    assert (await bsvc.sub(oid))["member_limit"] == 20 and (await bsvc.sub(oid))["last_event_version"] == 2


async def test_C_after_recovery_subscription_and_donation_replay_both_keep_working_in_the_same_run(bsvc):
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    bsvc.sim.cursor_code = "invalid_cursor"
    bsvc.sim.event("subscription.activated", bsvc.sim.snapshot(oid, version=1, qty=12, start=s0, end=s0 + D(days=30)))
    d = paid(bsvc, oid)
    await bsvc.q("INSERT INTO billing_feed_checkpoints (cursor) VALUES ('evt_bogus') RETURNING 1")
    stats = await run_ok(bsvc)
    assert stats["feed"]["cursor_resets"] == 1 and stats["pulled"] == 2
    assert (await bsvc.sub(oid))["member_limit"] == 12 and forwarded(bsvc) == [d["id"]]


# ═══ Late-committing events (AEIV serves a higher id before a lower one is visible) ═

async def test_D_an_event_committed_after_a_higher_one_was_served_is_found_by_the_replay(bsvc):
    oid = await bsvc.org()
    e1, e2, e3 = (paid(bsvc, oid) for _ in range(3))
    bsvc.sim.hidden.add(e2["id"])                        # issued (lower id) but not committed yet
    assert await reconcile.pull_events() == 2            # e1, e3 served
    bsvc.sim.commit(e2["id"])
    stats = await run_ok(bsvc)
    assert stats["feed"]["late"] == 1 and await _status(bsvc, e2["id"]) == "processed"
    assert sorted(forwarded(bsvc)) == sorted(i["id"] for i in (e1, e2, e3)) and len(forwarded(bsvc)) == 3
    await run_ok(bsvc)
    assert len(forwarded(bsvc)) == 3, "repeating the replay changes nothing"


async def test_D2_the_replay_starts_at_the_checkpoint_from_the_lookback_ago_not_from_the_beginning(bsvc):
    oid = await bsvc.org()
    old1, old2 = paid(bsvc, oid), paid(bsvc, oid)
    await reconcile.pull_feed()
    await age_checkpoints(bsvc, hours=5)                 # that read happened outside the lookback window
    e3, e4 = paid(bsvc, oid), paid(bsvc, oid)
    bsvc.sim.hidden.add(e3["id"])
    await reconcile.pull_feed()                          # serves e4 only; checkpoints: [old2 (aged), e4]
    assert await checkpoints(bsvc) == [old2["id"], e4["id"]]
    bsvc.sim.commit(e3["id"])
    bsvc.sim.feed_afters.clear()
    res = await reconcile.pull_feed()
    assert res.late == 1 and await _status(bsvc, e3["id"]) == "processed"
    assert bsvc.sim.feed_afters == [e4["id"], old2["id"]], "forward from the head, replay from the aged anchor"
    assert old1["id"] not in forwarded(bsvc) or forwarded(bsvc).count(old1["id"]) == 1


async def test_D3_an_event_that_commits_later_than_the_lookback_after_a_higher_one_is_a_documented_limit(bsvc):
    """What the feed cannot give us. If AEIV commits a lower id MORE than AEIV_FEED_LOOKBACK_MINUTES after a
    higher id was served, no `after=<id>` read reaches it: AEIV must close that window (commit-ordered cursor)."""
    oid = await bsvc.org()
    e1, e2, e3 = (paid(bsvc, oid) for _ in range(3))
    bsvc.sim.hidden.add(e1["id"])
    await reconcile.pull_feed()                          # serves e2, e3
    await age_checkpoints(bsvc, hours=5)
    await reconcile.pull_feed()
    bsvc.sim.commit(e1["id"])                            # far too late
    await reconcile.pull_feed()
    assert await bsvc.q("SELECT 1 FROM billing_events WHERE event_id=:i", i=e1["id"]) == []


async def test_the_lookback_is_configurable_and_a_shorter_one_replays_from_a_newer_anchor(bsvc, monkeypatch):
    oid = await bsvc.org()
    paid(bsvc, oid)
    await reconcile.pull_feed()
    await bsvc.q("UPDATE billing_feed_checkpoints SET recorded_at = now() - interval '10 minutes' RETURNING 1")
    paid(bsvc, oid)
    await reconcile.pull_feed()
    monkeypatch.setattr(settings, "aeiv_feed_lookback_minutes", 5)
    cursor, anchor = await reconcile._checkpoints()
    assert anchor is not None and anchor != cursor
    monkeypatch.setattr(settings, "aeiv_feed_lookback_minutes", 120)
    assert (await reconcile._checkpoints())[1] is None, "nothing is that old yet: the window reaches back to the start"


async def test_checkpoints_are_pruned_to_the_anchor_and_what_is_newer(bsvc):
    oid = await bsvc.org()
    for _ in range(3):
        paid(bsvc, oid)
        await reconcile.pull_feed()
        await age_checkpoints(bsvc, hours=5)
    last = paid(bsvc, oid)
    await reconcile.pull_feed()
    cps = await checkpoints(bsvc)
    assert len(cps) == 2 and cps[-1] == last["id"], "the newest aged row (the anchor) and the fresh head"


# ═══ Crashes ═════════════════════════════════════════════════════════════════════

async def test_E_a_crash_midway_through_applying_a_replayed_batch_resumes_without_loss_or_duplication(bsvc, monkeypatch):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(3)]
    real, calls = events.process_event, []

    async def dies_on_second(event_id, now=None):
        calls.append(event_id)
        if len(calls) == 2:
            raise SystemExit("process killed")          # not an Exception: nothing in the inbox can absorb it
        return await real(event_id, now)

    monkeypatch.setattr(events, "process_event", dies_on_second)
    with pytest.raises(SystemExit):
        await reconcile.pull_feed()
    monkeypatch.setattr(events, "process_event", real)   # "the service restarts"
    st = {r["event_id"]: r["processing_status"] for r in await bsvc.q("SELECT event_id, processing_status FROM billing_events")}
    assert st == {evs[0]["id"]: "processed", evs[1]["id"]: "received", evs[2]["id"]: "received"}, "all stored, one applied"
    assert await checkpoints(bsvc) == [evs[2]["id"]], "the page and its checkpoint committed together"
    stats = await run_ok(bsvc)
    assert stats["retried"] == 2 and stats["pulled"] == 0
    assert forwarded(bsvc) == [e["id"] for e in evs], "each exactly once, in order"
    await run_ok(bsvc)
    assert len(forwarded(bsvc)) == 3


async def test_E2_a_crash_before_the_page_commits_stores_nothing_and_the_next_run_reads_it_whole(bsvc, monkeypatch):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(3)]
    real, n = events.store_event, []

    async def dies_on_third(conn, env, **kw):
        n.append(1)
        if len(n) == 3:
            raise RuntimeError("connection lost")
        return await real(conn, env, **kw)

    monkeypatch.setattr(events, "store_event", dies_on_third)
    with pytest.raises(RuntimeError):
        await reconcile.pull_feed()
    assert await bsvc.q("SELECT 1 FROM billing_events") == [] and await checkpoints(bsvc) == [], "all or nothing"
    monkeypatch.setattr(events, "store_event", real)
    assert await reconcile.pull_events() == 3
    assert forwarded(bsvc) == [e["id"] for e in evs]


async def test_E3_billing_svc_down_while_replaying_leaves_the_events_stored_and_applied_once_after_recovery(bsvc):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(2)]
    bsvc.bsvc.down = True
    await reconcile.pull_feed()
    assert {r["s"] for r in await bsvc.q("SELECT processing_status AS s FROM billing_events")} <= {"received", "failed"}
    assert forwarded(bsvc) == [] and await checkpoints(bsvc) == [evs[1]["id"]]
    bsvc.bsvc.down = False
    await bsvc.q("UPDATE billing_events SET next_retry_at = NULL RETURNING 1")
    await events.process_pending(limit=50)
    assert forwarded(bsvc) == [e["id"] for e in evs]


# ═══ Operations ══════════════════════════════════════════════════════════════════

async def test_the_run_ledger_reports_the_feed_and_pull_events_keeps_returning_a_count(bsvc):
    oid = await bsvc.org()
    paid(bsvc, oid)
    stats = await run_ok(bsvc)
    feed = stats["feed"]
    assert stats["pulled"] == 1 and (feed["pages"], feed["late"], feed["cursor_resets"]) == (1, 0, 0)
    assert feed["forward_complete"] and feed["replay_complete"] and feed["incomplete"] is False


async def test_pagination_records_a_checkpoint_per_page_and_resumes_from_the_last(bsvc, monkeypatch):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(5)]
    real = aeiv_client.get_events

    async def small(after=None, org_ref=None, limit=100):
        return await real(after=after, org_ref=org_ref, limit=2)

    monkeypatch.setattr(aeiv_client, "get_events", small)
    assert (await reconcile.pull_feed()).applied == 5
    assert await checkpoints(bsvc) == [evs[1]["id"], evs[3]["id"], evs[4]["id"]]
    bsvc.sim.feed_afters.clear()
    await reconcile.pull_feed()
    assert bsvc.sim.feed_afters[0] == evs[4]["id"]
