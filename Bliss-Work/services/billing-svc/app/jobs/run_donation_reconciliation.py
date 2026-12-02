"""Reconcile BlissWork-owned donations against Razorpay.

    python -m app.jobs.run_donation_reconciliation
    python -m app.jobs.run_donation_reconciliation --dry-run
    python -m app.jobs.run_donation_reconciliation --limit 25

Independent of AEIV: it recovers a missed or never-forwarded event by asking Razorpay directly about every
donation that has a Razorpay order and is not final (processing / failed / cancelled / pending), re-checks recent
settlements for refund and dispute drift, closes donations abandoned before Checkout, resolves refund requests whose
outcome was never seen, and re-applies stored AEIV events that were never finished. All of it goes through
app/donation_service.sync_donation, which is idempotent, so it is safe beside live traffic and cannot settle a donation
twice. It selects ONLY payment_provider = 'razorpay_usd' rows, so credit purchases (run_reconciliation.py) and the
legacy pending donation rows (provider 'razorpay'/'aeiv', no Razorpay order) are never touched.

Bounded: DONATION_RECONCILE_BATCH rows per run, DONATION_RECONCILE_PAUSE_MS between Razorpay calls, and the run
stops after three consecutive provider outages. Exit status: 0 on a completed run (including "Razorpay disabled"),
1 only when the job itself failed or Razorpay was unreachable for the whole run, so a red unit means "needs a look".
Scheduling: every 5-10 minutes via a oneshot .service/.timer (infra/systemd/blisswork-donation-reconciliation-*).
"""
from __future__ import annotations

import argparse
import asyncio
import sys

from ..config import settings
from ..db import dispose_engine, init_engine
from ..logging_setup import log


async def main(dry_run: bool, limit: int | None) -> int:
    from .. import donation_events, donation_service

    if not settings.razorpay_api_ready:
        log.info("donation_reconcile_skipped", reason="razorpay_not_configured")
        return 0
    init_engine()
    try:
        events = await donation_events.reprocess_open_events(dry_run=dry_run)
        stats = await donation_service.reconcile_donations(limit=limit, dry_run=dry_run)
    except Exception as exc:  # noqa: BLE001
        log.error("donation_reconcile_job_failed", error=type(exc).__name__)
        return 1
    finally:
        await dispose_engine()
    log.info("donation_reconcile_job_complete", dry_run=dry_run, events=events, **stats)
    return 1 if stats["checked"] and stats["unavailable"] >= stats["checked"] else 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--limit", type=int, default=None)
    args = parser.parse_args(sys.argv[1:])
    sys.exit(asyncio.run(main(args.dry_run, args.limit)))
