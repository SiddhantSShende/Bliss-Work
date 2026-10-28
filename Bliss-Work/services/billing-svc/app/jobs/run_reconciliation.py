"""Reconcile stuck `pending` credit_purchases rows against Razorpay.

    python -m app.jobs.run_reconciliation
    python -m app.jobs.run_reconciliation --dry-run
    python -m app.jobs.run_reconciliation --max-age-minutes 30 --limit 100

Catches purchases whose webhook was lost (our endpoint briefly down,
Razorpay's retry budget exhausted, network blip) by directly listing
payments for every non-final Razorpay order attempt (via
credit_purchase_attempts — including attempts superseded by a retry) of any
`pending` purchase older than `--max-age-minutes` (default 15), and applying
the same settlement state machine the webhook uses
(app/purchase_settlement.py) — safe to run concurrently with live webhook
traffic, see app/reconciliation.py.

No-ops cleanly if Razorpay is disabled or not fully configured (key id/
secret + webhook secret).

`--dry-run` logs what it would do without writing.

Scheduling: NOT wired into infra by this change. Recommended: every 5-10
minutes via the same oneshot .service + .timer convention as
run_renewals.py (see infra/systemd/README.md) — frequent enough to catch a
lost webhook promptly, infrequent enough not to hammer Razorpay's API for
what should be a rare case.
"""
from __future__ import annotations

import argparse
import asyncio
import sys

from ..db import session
from ..logging_setup import log
from ..reconciliation import reconcile_stale_purchases, resolve_ambiguous_order_creations


async def main(dry_run: bool, max_age_minutes: int, limit: int) -> int:
    # Resolve any create_order calls left ambiguous by a lost/timed-out
    # response FIRST -- a purchase stuck with no gateway_order_id at all
    # can't be picked up by reconcile_stale_purchases (which looks payments
    # up by order id), so this is the only durable recovery path for that
    # specific failure mode (see app/reconciliation.py's P0 remediation).
    ambiguous_results = await resolve_ambiguous_order_creations(session, dry_run=dry_run, limit=limit)
    results = ambiguous_results + await reconcile_stale_purchases(
        session, dry_run=dry_run, max_age_minutes=max_age_minutes, limit=limit
    )
    for r in results:
        log.info(
            "reconciliation_outcome",
            purchase_id=r.purchase_id,
            gateway_order_id=r.gateway_order_id,
            action=r.action,
            dry_run=dry_run,
        )
    log.info("reconciliation_job_complete", total=len(results), dry_run=dry_run)
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--max-age-minutes", type=int, default=15)
    parser.add_argument("--limit", type=int, default=50)
    args = parser.parse_args(sys.argv[1:])
    sys.exit(asyncio.run(main(args.dry_run, args.max_age_minutes, args.limit)))
