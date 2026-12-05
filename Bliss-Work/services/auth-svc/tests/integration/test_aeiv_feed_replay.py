"""The events-feed PULL, second round: the persistent late-replay pass, honest page-budget reporting, and the
cursor contract AEIV verified (`after` is an AEIV event id, `next_cursor` is the id of the page's last event).

Real Postgres at the RLS-scoped role, the real inbox, the in-repo AEIV simulator. See test_aeiv_feed_recovery.py
for the first round (own checkpoint, cursor recovery, bounded replay).
"""
from __future__ import annotations

import re

import httpx
import pytest
from sqlalchemy import text  # noqa: F401

from app.billing import aeiv_client, events, reconcile
from app.jobs import billing_sync
from tests.aeiv_sim import API_KID
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixtures)
from tests.integration.test_aeiv_feed_recovery import age_checkpoints, checkpoints, forwarded, paid, respond
from tests.integration.test_billing_sync_job import job  # noqa: F401
from tests.integration.feed_support import VEHICLE_DONE, _status, bsvc  # noqa: F401

pytestmark = pytest.mark.integration


# ── helpers ─────────────────────────────────────────────────────────────────────

def page_size(monkeypatch, n: int) -> None:
    real = aeiv_client.get_events

    async def small(after=None, org_ref=None, limit=100):
        return await real(after=after, org_ref=org_ref, limit=n)
    monkeypatch.setattr(aeiv_client, "get_events", small)


async def replay_row(e) -> dict | None:
    rows = await e.q("SELECT anchor, position, target, pages_read, late_found FROM billing_feed_replay")
    return rows[0] if rows else None


async def stored(e, event_id: str) -> bool:
    return bool(await e.q("SELECT 1 FROM billing_events WHERE event_id=:i", i=event_id))


async def late_setup(e, monkeypatch, *, committed: int = 14, late_index: int = 11):
    """A replay anchor (aged), `committed` more events, the `late_index`-th of them hidden at first, a forward read
    that skips it, then its commit. Page size 1, so a replay page is one event."""
    oid = await e.org()
    paid(e, oid)
    await reconcile.pull_feed()
    await age_checkpoints(e, hours=5)                       # that read is now the replay anchor
    xs = [paid(e, oid) for _ in range(committed)]
    late = xs[late_index]
    e.sim.hidden.add(late["id"])
    page_size(monkeypatch, 1)
    await reconcile.pull_feed()                             # forward: everything but `late`
    e.sim.commit(late["id"])
    return xs, late


async def ledger(e) -> dict:
    return (await e.q("SELECT status, stats FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1"))[0]


# ═══ The cursor contract (what BlissWork sends and stores) ═══════════════════════

def real_style_ids(sim) -> list[str]:
    """Rewrite the simulator's ids to AEIV's real shape: `evt_` + 26 Crockford base32 chars, UPPERCASE letters."""
    for i, env_ in enumerate(sim.log):
        env_["id"] = f"evt_01J8Z3TESTVEC7R{i:011d}"
    assert all(re.fullmatch(r"evt_[0-9A-HJKMNP-TV-Z]{26}", e["id"]) for e in sim.log)
    return [e["id"] for e in sim.log]


async def test_the_after_sent_is_the_stored_event_id_unmodified_and_the_signature_covers_the_exact_path(bsvc, monkeypatch):
    oid = await bsvc.org()
    [paid(bsvc, oid) for _ in range(5)]
    ids = real_style_ids(bsvc.sim)
    seen: list[tuple[str, str]] = []                        # (raw path+query as sent, signature header)
    inner = bsvc.sim.transport()

    def spy(req: httpx.Request) -> httpx.Response:
        if req.url.path.endswith("/events"):
            seen.append((req.url.raw_path.decode(), req.headers["x-blisswork-signature"]))
        return inner.handler(req)

    aeiv_client.set_transport(httpx.MockTransport(spy))
    page_size(monkeypatch, 2)
    await reconcile.pull_feed()
    await reconcile.pull_feed()
    assert bsvc.sim.bad_signature_seen == 0, "the signature the simulator recomputes over the path+query it received matched"
    assert bsvc.sim.feed_afters[:3] == [None, ids[1], ids[3]], "each `after` is the previous page's last event id, as served"
    assert [a for a in bsvc.sim.feed_afters if a] and all(re.fullmatch(r"evt_[0-9A-HJKMNP-TV-Z]{26}", a) for a in bsvc.sim.feed_afters if a)
    assert any(f"after={ids[3]}&" in p or p.endswith(f"after={ids[3]}") for p, _ in seen), "uppercase letters untouched, not re-encoded"
    assert await checkpoints(bsvc) == [ids[1], ids[3], ids[4]], "every checkpoint is an id the feed served"


async def test_a_page_whose_next_cursor_is_not_its_last_event_id_is_an_error_not_a_checkpoint(bsvc):
    oid = await bsvc.org()
    a, b = paid(bsvc, oid), paid(bsvc, oid)
    bsvc.sim.feed_forced = respond(200, {"events": [a, b], "next_cursor": a["id"], "has_more": False})
    with pytest.raises(aeiv_client.AeivError) as ei:
        await reconcile.pull_feed()
    assert (ei.value.status, ei.value.code) == (502, "bad_response")
    assert await checkpoints(bsvc) == [] and not await stored(bsvc, a["id"]), "nothing was stored, nothing moved"


async def test_an_event_id_that_is_not_an_AEIV_event_id_never_becomes_the_checkpoint(bsvc):
    oid = await bsvc.org()
    good = paid(bsvc, oid)
    alien = {**paid(bsvc, oid), "id": "snap_sub_A_3"}
    bsvc.sim.feed_forced = respond(200, {"events": [good, alien], "next_cursor": alien["id"], "has_more": False})
    await reconcile.pull_feed()
    assert await checkpoints(bsvc) == [good["id"]] and not await stored(bsvc, "snap_sub_A_3")


async def test_a_page_that_says_there_is_more_but_has_no_event_cannot_advance_and_is_an_error(bsvc):
    bsvc.sim.feed_forced = respond(200, {"events": [], "next_cursor": None, "has_more": True})
    with pytest.raises(aeiv_client.AeivError) as ei:
        await reconcile.pull_feed()
    assert ei.value.code == "bad_response"


class CommitOrderedFeed:
    """AEIV after migration 0007: served in COMMIT order; `after` accepts only an event id (400 invalid_cursor
    otherwise); `next_cursor` = the id of the page's last event. feed_seq is never visible."""

    def __init__(self, sim, page: int = 100):
        self.sim, self.page, self.order, self.afters = sim, page, [], []
        self.inner = sim.transport()

    def commit(self, *ids):
        self.order.extend(i for i in ids if i not in self.order)

    def handler(self, req: httpx.Request) -> httpx.Response:
        if not req.url.path.endswith("/events"):
            return self.inner.handler(req)
        if not (req.headers.get("x-blisswork-key-id") == API_KID and self.sim._valid(
                req.method, req.url.raw_path.decode(), req.content, req.headers.get("x-blisswork-signature", ""))):
            return httpx.Response(401, json={"error": "unauthorized"})
        after = dict(req.url.params).get("after")
        self.afters.append(after)
        if after and after not in self.order:
            return httpx.Response(400, json={"error": "invalid_cursor", "message": "x"})
        rest = self.order[self.order.index(after) + 1:] if after else self.order
        chunk, by_id = rest[: self.page], {e["id"]: e for e in self.sim.log}
        return httpx.Response(200, json={"events": [by_id[i] for i in chunk], "next_cursor": chunk[-1] if chunk else None,
                                         "has_more": len(rest) > self.page})


async def test_a_late_committing_event_is_found_by_the_forward_read_alone_on_a_commit_ordered_feed(bsvc, monkeypatch):
    """With the replay switched off: AEIV serves the late (lower-id) event AFTER the checkpoint, so nothing depends on the lookback."""
    monkeypatch.setattr(reconcile, "REPLAY_MAX_PAGES", 0)
    oid = await bsvc.org()
    e1, e2, e3 = (paid(bsvc, oid) for _ in range(3))
    ids = real_style_ids(bsvc.sim)
    feed = CommitOrderedFeed(bsvc.sim)
    aeiv_client.set_transport(httpx.MockTransport(feed.handler))
    feed.commit(ids[0], ids[2])                              # the second event is issued first but commits last
    await reconcile.pull_feed()
    feed.commit(ids[1])
    res = await reconcile.pull_feed()
    assert res.applied == 1 and await _status(bsvc, ids[1]) == VEHICLE_DONE
    assert feed.afters == [None, ids[2]] and (await checkpoints(bsvc))[-1] == ids[1]
    assert sorted(forwarded(bsvc)) == sorted(ids) and len(forwarded(bsvc)) == 3


# ═══ The persistent replay pass ═════════════════════════════════════════════════

async def test_a_replay_pass_that_spends_its_budget_resumes_next_run_and_finds_the_deep_late_event(bsvc, monkeypatch):
    xs, late = await late_setup(bsvc, monkeypatch)
    r1 = await reconcile.pull_feed()                        # replay pages 1-10: x1..x10 (the late one is the 12th)
    row = await replay_row(bsvc)
    assert (r1.replay_pages, r1.replay_complete, r1.late) == (10, False, 0) and row["position"] == xs[9]["id"]
    assert row["pages_read"] == 10 and not await stored(bsvc, late["id"])
    bsvc.sim.feed_afters.clear()
    r2 = await reconcile.pull_feed()                        # resumes AFTER x10, does not go back to the anchor
    assert bsvc.sim.feed_afters[1] == xs[9]["id"], "forward read first, then the pass continues where it stopped"
    assert (r2.late, r2.replay_complete, r2.replay_passes_finished) == (1, True, 1)
    assert await replay_row(bsvc) is None and await _status(bsvc, late["id"]) == VEHICLE_DONE
    assert len(forwarded(bsvc)) == 15 and len(set(forwarded(bsvc))) == 15, "every event applied exactly once"


async def test_replay_progress_and_its_page_commit_together_a_failure_inside_the_page_changes_neither(bsvc, monkeypatch):
    xs, late = await late_setup(bsvc, monkeypatch)
    await reconcile.pull_feed()                             # pages 1-10 committed: position x10
    real = events.store_event

    async def explode_on_the_late_event(conn, env_, **kw):
        stored_it = await real(conn, env_, **kw)
        if env_["id"] == late["id"]:
            raise RuntimeError("database went away mid-page")   # AFTER the insert, inside the page's transaction
        return stored_it
    monkeypatch.setattr(events, "store_event", explode_on_the_late_event)
    with pytest.raises(RuntimeError):
        await reconcile.pull_feed()                         # page 11 (x11) commits, page 12 (the late event) fails
    monkeypatch.setattr(events, "store_event", real)
    row = await replay_row(bsvc)
    assert row["position"] == xs[10]["id"] and row["pages_read"] == 11, "the failed page moved nothing"
    assert not await stored(bsvc, late["id"]), "and its event was rolled back with its progress"
    res = await reconcile.pull_feed()                       # "the service restarts": the same page is read again
    assert res.late == 1 and res.replay_complete and await _status(bsvc, late["id"]) == VEHICLE_DONE


async def test_a_finished_pass_is_not_restarted_in_the_same_run_and_the_next_run_starts_a_new_one(bsvc, monkeypatch):
    await late_setup(bsvc, monkeypatch)
    await reconcile.pull_feed()
    r2 = await reconcile.pull_feed()
    assert r2.replay_passes_finished == 1 and await replay_row(bsvc) is None and r2.replay_pages == 4, "x11, x12 (the late one), x13, x14"
    r3 = await reconcile.pull_feed()                        # window still has events: a fresh pass begins from the anchor
    assert r3.replay_pages == 10 and r3.replay_complete is False and (await replay_row(bsvc))["pages_read"] == 10
    assert r3.applied == 0, "re-reading is harmless: nothing applied twice"


async def test_the_replay_pass_never_touches_the_forward_checkpoints_and_the_reverse(bsvc, monkeypatch):
    xs, _ = await late_setup(bsvc, monkeypatch)
    forward_before = await checkpoints(bsvc)
    await reconcile.pull_feed()
    assert await checkpoints(bsvc) == forward_before, "10 replay pages wrote no forward checkpoint"
    row = await replay_row(bsvc)
    newer = paid(bsvc, bsvc.sim.log[0]["data"]["organization_ref"])
    await reconcile.pull_feed()                             # forward moves; the pass moves on by its own rows
    assert (await checkpoints(bsvc))[-1] == newer["id"] and (await replay_row(bsvc) or {}).get("target", row["target"]) == row["target"]


async def test_a_webhook_never_changes_the_replay_progress(bsvc, monkeypatch):
    xs, _ = await late_setup(bsvc, monkeypatch)
    await reconcile.pull_feed()
    before = await replay_row(bsvc)
    ev = paid(bsvc, xs[0]["data"]["organization_ref"])
    assert (await bsvc.post(ev)).status_code == 200
    assert await replay_row(bsvc) == before and ev["id"] not in await checkpoints(bsvc)


async def test_a_cursor_AEIV_refuses_mid_pass_restarts_the_pass_from_the_beginning_and_loses_nothing(bsvc, monkeypatch):
    xs, late = await late_setup(bsvc, monkeypatch)
    await reconcile.pull_feed()
    await bsvc.q("UPDATE billing_feed_replay SET position = 'evt_01J8Z3TESTVEC7RZZZZZZZZZZZ' RETURNING 1")  # AEIV has never heard of it
    bsvc.sim.cursor_code = "invalid_cursor"
    res = await reconcile.pull_feed()
    assert res.cursor_resets == 1 and res.forward_complete
    for _ in range(3):
        await reconcile.pull_feed()
    assert await _status(bsvc, late["id"]) == VEHICLE_DONE and len(set(forwarded(bsvc))) == 15


async def test_a_complete_reread_after_a_refused_forward_cursor_clears_a_pass_in_progress(bsvc):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(3)]
    await bsvc.q("INSERT INTO billing_feed_replay (anchor, position, target) VALUES (NULL, NULL, :t) RETURNING 1", t=evs[2]["id"])
    await bsvc.q("INSERT INTO billing_feed_checkpoints (cursor) VALUES ('evt_01J8Z3TESTVEC7RZZZZZZZZZZZ') RETURNING 1")
    bsvc.sim.cursor_code = "unknown_cursor"
    res = await reconcile.pull_feed()
    assert res.cursor_resets == 1 and res.forward_complete and await replay_row(bsvc) is None
    assert len(forwarded(bsvc)) == 3


# ═══ Page budgets are reported, never read as success ════════════════════════════

async def test_hitting_the_forward_budget_is_incomplete_progress_is_saved_and_later_runs_finish(bsvc, monkeypatch):
    oid = await bsvc.org()
    evs = [paid(bsvc, oid) for _ in range(45)]
    page_size(monkeypatch, 1)
    r1 = await reconcile.pull_feed()
    assert (r1.applied, r1.forward_pages, r1.forward_complete, r1.incomplete) == (20, 20, False, True)
    assert (await checkpoints(bsvc))[-1] == evs[19]["id"], "partial progress is durable"
    r2 = await reconcile.pull_feed()
    assert (r2.applied, r2.forward_complete) == (20, False)
    r3 = await reconcile.pull_feed()
    assert (r3.applied, r3.forward_complete) == (5, True)
    assert len(forwarded(bsvc)) == 45 and (await checkpoints(bsvc))[-1] == evs[44]["id"]


@pytest.mark.parametrize("count,complete", [(20, True), (21, False)])
async def test_a_feed_that_exactly_fits_the_budget_is_complete_one_page_over_is_not(bsvc, monkeypatch, count, complete):
    oid = await bsvc.org()
    [paid(bsvc, oid) for _ in range(count)]
    page_size(monkeypatch, 1)
    res = await reconcile.pull_feed()
    assert res.forward_complete is complete


async def test_the_run_is_degraded_with_the_counters_while_events_remain_unread_and_ok_once_they_are_not(bsvc, monkeypatch):
    oid = await bsvc.org()
    [paid(bsvc, oid) for _ in range(30)]
    page_size(monkeypatch, 1)
    assert await billing_sync.run() == 1                    # run 1: 20 of 30 events read
    row = await ledger(bsvc)
    feed = row["stats"]["feed"]
    assert row["status"] == "degraded" and row["stats"]["aeiv"] == "feed_incomplete" and row["stats"]["pulled"] == 20
    assert feed["incomplete"] is True and feed["forward_complete"] is False and feed["forward_pages"] == 20
    assert {"pages", "late", "cursor_resets", "forward_pages", "forward_complete", "replay_pages", "replay_complete",
            "replay_passes_finished", "incomplete"} <= set(feed)
    assert await billing_sync.run() == 1                    # run 2: the rest is read, but the 20-event replay window takes 2 runs at 1/page
    feed = (await ledger(bsvc))["stats"]["feed"]
    assert feed["forward_complete"] is True and feed["replay_complete"] is False and feed["incomplete"] is True
    assert await billing_sync.run() == 0                    # run 3: the pass finishes; nothing unread anywhere
    row = await ledger(bsvc)
    assert row["status"] == "ok" and row["stats"]["feed"]["incomplete"] is False and row["stats"]["feed"]["replay_passes_finished"] == 1


async def test_a_replay_pass_still_in_progress_makes_the_run_degraded(bsvc, monkeypatch):
    await late_setup(bsvc, monkeypatch)
    assert await billing_sync.run() == 1
    row = await ledger(bsvc)
    assert row["status"] == "degraded" and row["stats"]["feed"]["replay_complete"] is False
    assert row["stats"]["feed"]["forward_complete"] is True and row["stats"]["feed"]["replay_pages"] == 10
    assert await billing_sync.run() == 0 and (await ledger(bsvc))["status"] == "ok"


@pytest.mark.parametrize("status", [429, 500, 503])
async def test_a_transient_failure_during_forward_or_replay_leaves_every_checkpoint_where_it_was(bsvc, monkeypatch, status):
    await late_setup(bsvc, monkeypatch)
    await reconcile.pull_feed()                              # a pass is now mid-way
    fwd, row = await checkpoints(bsvc), await replay_row(bsvc)
    bsvc.sim.feed_forced = respond(status, {"error": "later"})
    with pytest.raises(aeiv_client.AeivError) as ei:
        await reconcile.pull_feed()
    assert ei.value.status == status
    assert await checkpoints(bsvc) == fwd and await replay_row(bsvc) == row
    # Same through the job: degraded, not failed, and nothing moved.
    assert await billing_sync.run() == 1 and (await ledger(bsvc))["status"] == "degraded"
    assert await checkpoints(bsvc) == fwd and await replay_row(bsvc) == row
    bsvc.sim.feed_forced = None
    res = await reconcile.pull_feed()
    assert res.replay_complete and len(set(forwarded(bsvc))) == 15
