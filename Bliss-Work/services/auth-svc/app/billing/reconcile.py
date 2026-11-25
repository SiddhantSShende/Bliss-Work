"""Reconciliation: closes the gap when a webhook is missed or delayed.

Everything pulled goes through the SAME store+apply path as a webhook (unique
event id, version check), so a replay is harmless. The pull has its own progress
tables, and what a webhook delivered never says how far the feed was read:
  * `billing_feed_checkpoints` -- the FORWARD read (0037);
  * `billing_feed_replay`      -- the LATE-REPLAY pass over the lookback window (0038).
Neither table can move the other, so one can never make the other skip an event."""
from __future__ import annotations

import re
from dataclasses import dataclass
from datetime import datetime, timezone

from sqlalchemy import text

from .. import service
from ..config import settings
from ..db import engine
from ..logging_config import log
from . import aeiv_client, billing_svc_client, events

MAX_PAGES = 20          # forward pages per run (100 events each); the next run resumes from the checkpoint
REPLAY_MAX_PAGES = 10   # replay pages per run; the next run resumes the same pass from `billing_feed_replay`
# `400` codes that mean "AEIV does not accept THIS cursor". Any other 400 (bad limit, bad filter...) is a
# bug in the request, not in the cursor, and must surface instead of being "recovered" from.
CURSOR_ERRORS = frozenset({"invalid_cursor", "unknown_cursor"})
# AEIV's contract (verified): `after` takes only an event id, and `next_cursor` is the id of the page's last
# event. There is no opaque cursor; `feed_seq` is AEIV-internal and is never sent. The id is sent exactly as stored.
EVENT_ID = re.compile(r"^evt_[0-9A-HJKMNP-TV-Z]{26}$")


@dataclass
class FeedResult:
    applied: int = 0         # new events stored and applied this run
    pages: int = 0           # pages read this run (forward + replay)
    late: int = 0            # new events found BEHIND the checkpoint (committed late, or missed earlier)
    cursor_resets: int = 0   # times AEIV refused a cursor and the read restarted from the feed's beginning
    forward_pages: int = 0
    forward_complete: bool = True   # False: the page budget ran out while AEIV still had more pages
    replay_pages: int = 0
    replay_complete: bool = True    # False: a replay pass is still in progress (budget ran out); it resumes next run
    replay_passes_finished: int = 0

    @property
    def incomplete(self) -> bool:
        """Events may remain unread: the run must not be reported as a healthy synchronization."""
        return not (self.forward_complete and self.replay_complete)

    def stats(self) -> dict:
        """What `billing_sync_runs.stats.feed` records."""
        return {"pages": self.pages, "late": self.late, "cursor_resets": self.cursor_resets,
                "forward_pages": self.forward_pages, "forward_complete": self.forward_complete,
                "replay_pages": self.replay_pages, "replay_complete": self.replay_complete,
                "replay_passes_finished": self.replay_passes_finished, "incomplete": self.incomplete}


async def pull_events() -> int:
    """Replay AEIV's events feed; returns how many new events were applied. See `pull_feed`."""
    return (await pull_feed()).applied


async def pull_feed() -> FeedResult:
    """Read the shared events feed (subscription AND donation events) in two passes.

    FORWARD: resume after the checkpoint, i.e. the last event id a previous PULL recorded. The checkpoint
    lives in `billing_feed_checkpoints`, written in the same transaction as the page it names, and is
    never moved by a webhook: an event that arrived by webhook is still read again when the feed reaches
    it (the inbox deduplicates by event id, so nothing is applied twice). AEIV's feed is commit-ordered, so
    an event that commits late is served AFTER the checkpoint and this read finds it.

    REPLAY (redundancy, no longer the thing correctness rests on): re-read the window from the checkpoint
    recorded at least AEIV_FEED_LOOKBACK_MINUTES ago up to the head the pass started from. A pass is
    persistent (`billing_feed_replay`): each page advances it in the transaction that stores the page, a run
    that spends its budget leaves the pass where it is, and the next run resumes it. Only when a pass has
    finished does a later run start a new one.

    Spending a page budget while AEIV still has pages is reported (`FeedResult.incomplete`), never as success.
    A cursor AEIV refuses (`400 invalid_cursor` / `unknown_cursor`) never wedges the feed: the read
    restarts from the beginning, which is safe because of the deduplication. Any other failure propagates
    and every checkpoint stays where the last committed page left it."""
    res = FeedResult()
    head, anchor = await _checkpoints()
    res.forward_complete = await _walk(res, head, max_pages=MAX_PAGES, replay=False)
    if res.cursor_resets and res.forward_complete:
        await _clear_replay()  # the whole feed was just re-read: nothing is left for a pass to find
    else:
        await _replay(res, head, anchor)
    await _prune_checkpoints()
    return res


async def _replay(res: FeedResult, head: str | None, anchor: str | None) -> None:
    """Resume the pass in progress, or start one when the lookback window has something to re-read."""
    state = await _replay_state()
    if state is None:
        # `anchor` None = no checkpoint is old enough yet, so the window reaches back to the feed's beginning.
        if head is None or anchor == head:
            return
        state = await _start_replay(anchor, head)
    before = res.late
    res.replay_complete = await _walk(res, state["position"], max_pages=REPLAY_MAX_PAGES, replay=True,
                                      stop_at=state["target"])
    if res.replay_complete:
        res.replay_passes_finished += 1
    elif res.late > before:
        log.warning("aeiv_feed_replay_in_progress", late_this_run=res.late - before)


async def _checkpoints() -> tuple[str | None, str | None]:
    """(newest cursor = where the forward read resumes, replay anchor). The anchor is the newest cursor
    recorded at least the lookback ago, None if every checkpoint is younger than that."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        head = (await conn.execute(text("SELECT cursor FROM billing_feed_checkpoints ORDER BY id DESC LIMIT 1"))).scalar()
        old = (await conn.execute(
            text("SELECT cursor FROM billing_feed_checkpoints WHERE recorded_at <= now() - make_interval(mins => :m) "
                 "ORDER BY id DESC LIMIT 1"), {"m": settings.aeiv_feed_lookback_minutes})).scalar()
    return head, old


async def _prune_checkpoints() -> None:
    """Keep the replay anchor and everything newer; older rows can never be used again."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text(
            "DELETE FROM billing_feed_checkpoints WHERE id < COALESCE((SELECT max(id) FROM billing_feed_checkpoints "
            "WHERE recorded_at <= now() - make_interval(mins => :m)), 0)"), {"m": settings.aeiv_feed_lookback_minutes})


async def _replay_state() -> dict | None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        row = (await conn.execute(text("SELECT anchor, position, target FROM billing_feed_replay"))).mappings().first()
    return None if row is None else {"anchor": row["anchor"], "position": row["position"] or row["anchor"], "target": row["target"]}


async def _start_replay(anchor: str | None, head: str) -> dict:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("INSERT INTO billing_feed_replay (anchor, position, target) VALUES (:a, NULL, :t) "
                                "ON CONFLICT (singleton) DO NOTHING"), {"a": anchor, "t": head})
    return {"anchor": anchor, "position": anchor, "target": head}


async def _clear_replay() -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("DELETE FROM billing_feed_replay"))


async def _forget_cursor(cursor: str, *, replay: bool) -> None:
    """AEIV refuses this cursor: drop it from the progress that holds it (the read restarts from the beginning)."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        if replay:
            await conn.execute(text("UPDATE billing_feed_replay SET anchor = NULL, position = NULL, updated_at = now()"))
        else:
            await conn.execute(text("DELETE FROM billing_feed_checkpoints WHERE cursor = :c"), {"c": cursor})


def _usable(page: dict, after: str | None) -> list[dict]:
    """The page's well-formed envelopes (an `evt_` id as AEIV issues them). A page that has events but none
    usable, whose last event is the cursor we asked after, that claims more pages without any event, or whose
    `next_cursor` is not its last event's id (the contract says it is) cannot advance the read safely: an
    error, not "nothing new"."""
    raw = page["events"]
    evs = [e for e in raw if isinstance(e, dict) and isinstance(e.get("id"), str) and EVENT_ID.match(e["id"])]
    last = raw[-1].get("id") if raw and isinstance(raw[-1], dict) else None
    nxt = page.get("next_cursor")
    if ((raw and not evs) or (evs and evs[-1]["id"] == after) or (page.get("has_more") and not evs)
            or (raw and nxt is not None and nxt != last)):
        raise aeiv_client.AeivError(502, "bad_response")
    return evs


async def _walk(res: FeedResult, after: str | None, *, max_pages: int, replay: bool, stop_at: str | None = None) -> bool:
    """Page through the feed from `after`; True iff the end was reached within `max_pages` (False = budget spent,
    more pages may remain). Per page, ONE transaction stores the new events and records the progress: the page's
    last id as the next forward checkpoint, or the replay pass's new position -- and ends the pass (deletes its
    row) when this is its last page. Events are applied after it commits, and an event that is stored but not
    yet applied is retried by the worker, so a crash loses nothing."""
    reset_used = False
    for _ in range(max_pages):
        try:
            page = await aeiv_client.get_events(after=after)
        except aeiv_client.AeivError as e:
            if after and e.status == 400 and e.code in CURSOR_ERRORS and not reset_used:
                log.error("aeiv_feed_cursor_refused", cursor=after[:64], code=e.code, replay=replay)  # alert; AEIV lost or never had it
                await _forget_cursor(after, replay=replay)
                after, reset_used = None, True
                res.cursor_resets += 1
                continue
            raise
        evs = _usable(page, after)
        done = not page.get("has_more") or (stop_at is not None and any(e["id"] == stop_at for e in evs))
        fresh: list[str] = []
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)
            for env in evs:
                if await events.store_event(conn, env, signature_status="pulled"):
                    fresh.append(str(env["id"]))
            if not replay and evs:
                await conn.execute(text("INSERT INTO billing_feed_checkpoints (cursor) VALUES (:c)"), {"c": evs[-1]["id"]})
            elif replay and done:
                await conn.execute(text("DELETE FROM billing_feed_replay"))
            elif replay and evs:
                await conn.execute(text("UPDATE billing_feed_replay SET position = :p, pages_read = pages_read + 1, "
                                        "late_found = late_found + :n, updated_at = now()"), {"p": evs[-1]["id"], "n": len(fresh)})
        res.pages += 1
        res.replay_pages += replay
        res.forward_pages += not replay
        for event_id in fresh:
            await events.process_event(event_id)
        res.applied += len(fresh)
        if replay and fresh:
            res.late += len(fresh)
            log.warning("aeiv_feed_late_events", count=len(fresh), event_ids=fresh[:10])
        if evs:
            after = evs[-1]["id"]
        if done:
            return True
    return False



async def pull_snapshot(org_id: str, now: datetime | None = None) -> events.Outcome | None:
    """GET /subscriptions/{org} and apply it as a synthetic `subscription.updated`
    (id derived from subscription id + version => idempotent, version-checked)."""
    snap = await aeiv_client.get_subscription(org_id)
    if not snap or not snap.get("aeiv_subscription_id") or not isinstance(snap.get("version"), int):
        return None
    env = {"id": f"snap_{snap['aeiv_subscription_id']}_{snap['version']}", "type": "subscription.updated",
           "api_version": "1", "created_at": datetime.now(timezone.utc).isoformat(), "data": snap}
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await events.store_event(conn, env, signature_status="pulled")
    return await events.process_event(env["id"], now)


async def reconcile_donations() -> dict:
    """Ask AEIV about donations that are still `pending` after a few minutes (the webhook may have been
    missed) and hand each authoritative snapshot to billing-svc, which applies it by version -- the same
    path a webhook takes. Missed events of other kinds (refunds, disputes) come back through
    `pull_events`, which replays the shared events feed, donation events included.

    One donation's failure never blocks the others: only a problem that would hit EVERY call (bad
    credentials, AEIV or billing-svc unavailable, rate limited) ends the pass, and the next run retries.
    An unavailable API is never read as a payment result. Returns counts for the run ledger."""
    stats = {"checked": 0, "applied": 0, "still_pending": 0, "not_started": 0, "unapplied": 0, "errors": 0, "stopped": None}
    try:
        pending = await billing_svc_client.list_pending(
            min_age_minutes=settings.donation_reconcile_min_age_minutes,
            max_age_days=settings.donation_reconcile_max_age_days, limit=settings.donation_reconcile_batch)
    except billing_svc_client.BillingSvcError as exc:
        log.error("billing_sync_donation_list_failed", status=exc.status)
        stats["errors"], stats["stopped"] = 1, "billing_svc"
        return stats
    for d in pending:
        donation_id = str(d["id"])
        stats["checked"] += 1
        try:
            snap = await aeiv_client.get_donation(donation_id)
            if snap is None:
                stats["not_started"] += 1  # the donor never reached AEIV's page
            elif snap.get("status") == "pending":
                stats["still_pending"] += 1
            else:
                outcome = await billing_svc_client.apply_snapshot(trigger="pull", data=snap)
                if outcome in ("applied", "unchanged", "stale"):
                    stats["applied"] += outcome == "applied"
                else:  # mismatch / orphaned / invalid: needs a person; billing-svc already logged why
                    stats["unapplied"] += 1
                    log.error("billing_sync_donation_unapplied", donation_id=donation_id, outcome=outcome)
        except aeiv_client.AeivError as exc:
            stats["errors"] += 1
            log.error("billing_sync_donation_pull_failed", donation_id=donation_id, status=exc.status, code=exc.code)
            if exc.status != 400:  # 400 = this id is bad; anything else (401/429/5xx/unreachable) hits every call
                stats["stopped"] = "aeiv"
                break
        except billing_svc_client.BillingSvcError as exc:
            stats["errors"] += 1
            log.error("billing_sync_donation_apply_failed", donation_id=donation_id, status=exc.status)
            if exc.transient:
                stats["stopped"] = "billing_svc"
                break
    return stats
