"""Subscription lifecycle + AEIV reconciliation worker.   python -m app.jobs.billing_sync

Every 15 minutes (systemd timer, see infra/systemd/README.md). One run:
  1. takes a database advisory lock — only one run is ever active, however many
     replicas or manual invocations there are; a second one exits at once;
  2. retries inbox rows stuck in received/failed (back-off respected);
  3. GET /events?after=<last pulled event id> and applies anything a missed webhook left out, then resumes
     the persistent late-replay pass; a run that spends a page budget while AEIV still has pages is
     `degraded` (stats.feed.incomplete), with its progress saved for the next run;
  4. GET /subscriptions/{org} for organizations that look like they should have
     renewed (period ended, still PAYMENT_PENDING / PAST_DUE) — AEIV may already
     know they paid;
  4b. DONATIONS (AEIV-hosted checkout, a separate business process from subscriptions): donations
     still `pending` after a few minutes are asked of AEIV (GET /donations/{id}) and each authoritative
     snapshot is handed to billing-svc, which applies it by version like a webhook; missed refund/dispute
     events come back through step 3 (the shared events feed). A donation problem never stops 2-4 above
     or the tick, and an unavailable AEIV is never read as a payment result (billing/reconcile.py);
  5. THE LIFECYCLE TICK: recomputes every organization whose status may have changed
     from its stored facts + the clock (billing/scheduler.py -> lifecycle.recompute,
     the one place stored status is written) and queues the existing notices and
     deletion-schedule rows. It never deletes anything: permanent deletion is
     jobs/purge_orgs.py's business, a separate job with its own safeguards;
  6. re-publishes the suspended-organization flags now (the in-service publisher
     also does it every ~20 s, so this only shortens the wait).

AEIV steps (2-4) are skipped, and reported as `aeiv: not_configured`, when BlissWork
holds no AEIV credentials — that is a known state, not a failure. An AEIV that is
configured but unreachable IS a failure: the tick still runs, the run is `degraded`
and the process exits non-zero so the unit goes red.

Everything is idempotent (event ids, version checks, the status-change check in
recompute, the notification ledger), so a missed or repeated run is harmless and the
next one recovers whatever was missed.

Health check (exit 0 = a run completed its tick recently):
    python -m app.jobs.billing_sync --check [--max-age-minutes 45]
"""
from __future__ import annotations

import argparse
import asyncio
import json
import sys
import time
import uuid
from datetime import datetime, timedelta, timezone

from sqlalchemy import text

from .. import service
from ..authz_publish import publisher as authz_publisher
from ..billing import aeiv_client, billing_svc_client, events, reconcile, scheduler
from ..db import engine
from ..logging_config import log

SNAPSHOT_STATES = ("PAYMENT_PENDING", "PAST_DUE", "RENEWAL_DUE", "TRIAL_EXPIRED")
LOCK_NAME = "blisswork:billing_sync"
RUN_RETENTION_DAYS = 30
DEFAULT_MAX_AGE_MINUTES = 45  # three missed 15-minute runs
PUSHGATEWAY_URL = "http://pushgateway:9091"  # in-network address, same as the prod compose file


async def _try_lock(conn) -> bool:
    return bool((await conn.execute(text("SELECT pg_try_advisory_lock(hashtext(:k)::bigint)"),
                                    {"k": LOCK_NAME})).scalar())


async def _start_run(run_id: str) -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        # We hold the lock, so any run still 'running' died without finishing.
        await conn.execute(text("UPDATE billing_sync_runs SET status='abandoned', finished_at=now(), "
                                "error='run never finished' WHERE status='running'"))
        await conn.execute(text("DELETE FROM billing_sync_runs WHERE started_at < now() - make_interval(days => :d)"),
                           {"d": RUN_RETENTION_DAYS})
        await conn.execute(text("INSERT INTO billing_sync_runs (id) VALUES (CAST(:i AS uuid))"), {"i": run_id})


async def _finish_run(run_id: str, status: str, stats: dict, error: str | None) -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(
            text("UPDATE billing_sync_runs SET status=:s, finished_at=now(), stats=CAST(:st AS jsonb), error=:e "
                 "WHERE id=CAST(:i AS uuid)"),
            {"s": status, "st": json.dumps(stats), "e": error, "i": run_id})


async def _aeiv_steps(stats: dict) -> int:
    """Event retry, pull, snapshots. Returns the number of failures."""
    failures = 0
    stats["retried"] = await events.process_pending(limit=200)
    if not aeiv_client.is_configured():
        stats["aeiv"] = "not_configured"
        log.warning("billing_sync_aeiv_not_configured")  # visible, but not a failure: nothing to reconcile with
        return failures
    stats["aeiv"] = "ok"
    try:
        feed = await reconcile.pull_feed()
        stats["pulled"] = feed.applied
        stats["feed"] = feed.stats()
        if feed.incomplete:  # a page budget ran out while AEIV still had pages: progress is saved, but this is not "synchronized"
            log.warning("billing_sync_feed_incomplete", forward_complete=feed.forward_complete,
                        replay_complete=feed.replay_complete)
            stats["aeiv"], failures = "feed_incomplete", failures + 1
    except aeiv_client.AeivError as exc:
        log.error("billing_sync_pull_failed", status=exc.status, code=exc.code)
        stats["pulled"], stats["aeiv"], failures = 0, "unreachable", failures + 1
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        orgs = [str(r[0]) for r in (await conn.execute(
            text("SELECT org_id FROM organization_subscriptions WHERE subscription_status = ANY(:s) LIMIT 500"),
            {"s": list(SNAPSHOT_STATES)})).all()]
    stats["events_attention"] = await _events_attention()
    stats["snapshots"] = 0
    for org_id in orgs:
        try:
            if await reconcile.pull_snapshot(org_id):
                stats["snapshots"] += 1
        except aeiv_client.AeivError as exc:
            log.error("billing_sync_snapshot_failed", org_id=org_id, status=exc.status)
            stats["aeiv"], failures = "unreachable", failures + 1
    failures += await _donation_steps(stats)
    return failures


EVENTS_ATTENTION_DAYS = 7  # an old orphan (a deleted organisation) must not alert forever


async def _events_attention() -> int:
    """AEIV events of ANY kind (subscription or donation) stored in the last week that a person has to look at:
    `conflict` (e.g. a second subscription id: AEIV may have charged twice), `orphaned`, or `failed` and still retrying."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return int((await conn.execute(text(
            "SELECT count(*) FROM billing_events WHERE processing_status IN ('conflict', 'orphaned', 'failed') "
            "AND received_at > now() - make_interval(days => :d)"), {"d": EVENTS_ATTENTION_DAYS})).scalar() or 0)


async def _donation_steps(stats: dict) -> int:
    """Donations (AEIV-hosted checkout) ride the same run: pending ones are re-asked of AEIV and the
    snapshot goes to billing-svc. Kept apart from the subscription steps, and never raises, so a
    donation problem cannot stop subscription reconciliation or the lifecycle tick. Returns failures.

    Without BILLING_INTERNAL_BASE/TOKEN donations cannot be started at all (the hand-over answers 503
    and the UI says so), so, like "AEIV not configured", that is a reported state and not a failure."""
    async with engine.begin() as conn:  # visible even when nothing else works: events a person must look at
        await service.set_bypass_rls(conn)
        stats["donation_events_attention"] = int((await conn.execute(text(
            "SELECT count(*) FROM billing_events WHERE event_type LIKE 'donation.%' "
            "AND processing_status IN ('conflict', 'orphaned', 'failed')"))).scalar() or 0)
    if not billing_svc_client.is_configured():
        stats["donations"] = "billing_svc_not_configured"
        log.warning("billing_sync_billing_svc_not_configured")
        return 0
    try:
        result = await reconcile.reconcile_donations()
    except Exception as exc:  # noqa: BLE001 - an unexpected bug must not take the tick down with it
        log.error("billing_sync_donations_failed", error=type(exc).__name__)
        stats["donations"] = "failed"
        return 1
    stats["donations"] = result
    return int(result["errors"]) + int(result["unapplied"] > 0)


async def _execute(run_id: str, stats: dict) -> tuple[str, int]:
    """The work of one run. Returns (status, failures); raises only if the tick itself failed."""
    failures = await _aeiv_steps(stats)
    tick = await scheduler.tick()  # per-organization transactions; one bad org does not stop the rest
    stats.update(tick.counts())
    failures += tick.errors
    try:  # propagate suspensions/restorations now rather than at the next ~20 s reconcile
        flagged, cleared = await authz_publisher.sync_org_suspensions()
        stats["flags_set"], stats["flags_cleared"] = flagged, cleared
    except Exception as exc:  # noqa: BLE001
        log.error("billing_sync_flag_publish_failed", error=type(exc).__name__)
        failures += 1
    return ("degraded" if failures else "ok"), failures


def _metric_lines(stats: dict, status: str, duration: float, now: float) -> list[str]:
    """The Pushgateway lines for one run (pure, so the names the alert rules rely on are tested)."""
    lines = [
        f"blisswork_billing_sync_last_run_timestamp_seconds {now}",
        f"blisswork_billing_sync_last_run_ok {1 if status == 'ok' else 0}",
        f"blisswork_billing_sync_duration_seconds {duration:.3f}",
    ]
    if status in ("ok", "degraded"):  # the tick completed
        lines.append(f"blisswork_billing_sync_last_tick_timestamp_seconds {now}")
    for k in ("inspected", "updated", "expirations", "suspensions", "deletions_scheduled", "reactivations",
              "complimentary_protected", "errors", "events_attention"):
        if isinstance(stats.get(k), int):
            lines.append(f"blisswork_billing_sync_{k} {stats[k]}")
    feed = stats.get("feed")
    if isinstance(feed, dict):
        lines.append(f"blisswork_billing_sync_feed_incomplete {int(bool(feed.get('incomplete')))}")
        for k in ("pages", "late", "cursor_resets", "forward_pages", "replay_pages"):
            lines.append(f"blisswork_billing_sync_feed_{k} {int(feed.get(k, 0))}")
    don = stats.get("donations")
    if isinstance(don, dict):
        for k in ("checked", "applied", "errors", "unapplied"):
            lines.append(f"blisswork_billing_sync_donations_{k} {int(don.get(k, 0))}")
    if isinstance(stats.get("donation_events_attention"), int):
        lines.append(f"blisswork_billing_sync_donation_events_attention {stats['donation_events_attention']}")
    return lines


def _push_metrics(stats: dict, status: str, duration: float) -> None:
    """Best-effort push to the Pushgateway Prometheus already scrapes. Never raises:
    metrics must not be able to fail a run that did its job."""
    import urllib.request

    lines = _metric_lines(stats, status, duration, time.time())
    try:
        req = urllib.request.Request(f"{PUSHGATEWAY_URL}/metrics/job/blisswork_billing_sync",
                                     data=("\n".join(lines) + "\n").encode(), method="PUT")
        urllib.request.urlopen(req, timeout=3).close()
    except Exception as exc:  # noqa: BLE001
        log.warning("billing_sync_metrics_push_failed", error=type(exc).__name__)


async def run() -> int:
    run_id, started = str(uuid.uuid4()), time.monotonic()
    started_at = datetime.now(timezone.utc)
    lock = await engine.connect()  # session-level lock: released when this connection closes, even on a crash
    await lock.execution_options(isolation_level="AUTOCOMMIT")  # no transaction held open for the whole run
    unlocked = False
    try:
        if not await _try_lock(lock):
            log.warning("billing_sync_skipped_already_running", run_id=run_id)
            return 0  # the running one is doing the work; this is not an error
        await _start_run(run_id)
        log.info("billing_sync_start", run_id=run_id, started_at=started_at.isoformat())
        stats: dict = {}
        error = None
        try:
            status, failures = await _execute(run_id, stats)
        except Exception as exc:  # noqa: BLE001 — the tick itself failed: record it, exit non-zero
            status, failures, error = "failed", 1, f"{type(exc).__name__}: {str(exc)[:300]}"
            log.error("billing_sync_failed", run_id=run_id, error=type(exc).__name__)
        duration = time.monotonic() - started
        stats["duration_seconds"] = round(duration, 3)
        await _finish_run(run_id, status, stats, error)
        log.info("billing_sync_done", run_id=run_id, status=status, failures=failures,
                 finished_at=datetime.now(timezone.utc).isoformat(), **stats)
        _push_metrics(stats, status, duration)
        return 1 if failures else 0
    finally:
        try:
            unlocked = bool((await lock.execute(text("SELECT pg_advisory_unlock(hashtext(:k)::bigint)"),
                                                {"k": LOCK_NAME})).scalar())
        except Exception:  # noqa: BLE001
            unlocked = False
        if not unlocked:
            # Either we never held it (skipped run) or the unlock failed. A pooled connection that might
            # still own the lock must not go back to the pool: drop it, which releases the lock.
            await lock.invalidate()
        await lock.close()


async def check(max_age_minutes: int) -> int:
    """Exit 0 iff a run COMPLETED its lifecycle tick within `max_age_minutes`."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        last = (await conn.execute(text(
            "SELECT id::text AS id, status, started_at, finished_at, stats FROM billing_sync_runs "
            "WHERE status IN ('ok','degraded') ORDER BY finished_at DESC LIMIT 1"))).mappings().first()
        latest = (await conn.execute(text(
            "SELECT status FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1"))).scalar()
    cutoff = datetime.now(timezone.utc) - timedelta(minutes=max_age_minutes)
    healthy = bool(last and last["finished_at"] >= cutoff)
    print(json.dumps({
        "healthy": healthy, "maxAgeMinutes": max_age_minutes, "latestRunStatus": latest,
        "lastCompletedRun": None if not last else {
            "id": last["id"], "status": last["status"], "startedAt": last["started_at"].isoformat(),
            "finishedAt": last["finished_at"].isoformat(), "stats": last["stats"]}}, indent=2))
    return 0 if healthy else 1


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--check", action="store_true", help="health check: exit 0 iff a run finished its tick recently")
    ap.add_argument("--max-age-minutes", type=int, default=DEFAULT_MAX_AGE_MINUTES)
    args = ap.parse_args()
    if not args.check:
        # The service does this at startup. Without it every notice this process queues carries no
        # recipient email (the address cannot be decrypted), so owners would get the bell notice but
        # never the trial-expiry / suspension / deletion-warning email.
        from crypto import init_cryptor

        from ..config import settings

        init_cryptor(settings)
    sys.exit(asyncio.run(check(args.max_age_minutes) if args.check else run()))
