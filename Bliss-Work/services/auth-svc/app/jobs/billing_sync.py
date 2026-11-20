"""AEIV reconciliation + inbox worker.   python -m app.jobs.billing_sync

Every 15 minutes (systemd timer):
  1. retry inbox rows stuck in received/failed (back-off respected);
  2. GET /events?after=<last stored id> and apply anything a missed webhook left out;
  3. GET /subscriptions/{org} for organizations that look like they should have
     renewed (period ended, still PAYMENT_PENDING / PAST_DUE) — AEIV may already
     know they paid.

Everything goes through the same store+apply path as a webhook, so a replay is
harmless. A non-zero exit turns the unit red: a swallowed failure here is
indistinguishable from "nothing to do".
"""
from __future__ import annotations

import asyncio
import sys

from sqlalchemy import text

from .. import service
from ..authz_publish import publisher as authz_publisher
from ..billing import aeiv_client, events, reconcile, scheduler
from ..db import engine
from ..logging_config import log

SNAPSHOT_STATES = ("PAYMENT_PENDING", "PAST_DUE", "RENEWAL_DUE", "TRIAL_EXPIRED")


async def run() -> int:
    failures = 0
    retried = await events.process_pending(limit=200)
    try:
        pulled = await reconcile.pull_events()
    except aeiv_client.AeivError as exc:
        log.error("billing_sync_pull_failed", status=exc.status, code=exc.code)
        pulled, failures = 0, failures + 1
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        orgs = [str(r[0]) for r in (await conn.execute(
            text("SELECT org_id FROM organization_subscriptions WHERE subscription_status = ANY(:s) LIMIT 500"),
            {"s": list(SNAPSHOT_STATES)})).all()]
    snapped = 0
    for org_id in orgs:
        try:
            if await reconcile.pull_snapshot(org_id):
                snapped += 1
        except aeiv_client.AeivError as exc:
            log.error("billing_sync_snapshot_failed", org_id=org_id, status=exc.status)
            failures += 1
    tick = await scheduler.tick()
    try:  # propagate suspensions/restorations now rather than at the next 20 s reconcile
        await authz_publisher.sync_org_suspensions()
    except Exception as exc:  # noqa: BLE001
        log.error("billing_sync_flag_publish_failed", error=type(exc).__name__)
        failures += 1
    log.info("billing_sync_done", retried=retried, pulled=pulled, snapshots=snapped, failures=failures,
             checked=tick.checked, transitions=len(tick.transitions), held_back=len(tick.held_back))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(asyncio.run(run()))
