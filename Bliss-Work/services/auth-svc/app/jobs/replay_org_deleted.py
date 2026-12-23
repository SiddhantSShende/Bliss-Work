"""Re-announce organization deletions so every service finishes (or repeats) its own erasure.

    python -m app.jobs.replay_org_deleted --org <uuid> [--org <uuid> ...]
    python -m app.jobs.replay_org_deleted --all
    python -m app.jobs.replay_org_deleted --all --dry-run

WHY THIS EXISTS
---------------
`org.deleted` is announced once, by the purge job, through the outbox. Every consumer is idempotent and retries a
failed purge by leaving the event uncommitted, so a consumer that is merely failing or restarting catches up on its
own. What the announcement cannot survive is Kafka forgetting it: the topic's retention is seven days, so a service
that was down or wedged for longer, or a database restored from a backup taken before the purge, would never see the
event again and would keep the organization's rows for good.

This job is the recovery path for that case. It re-enqueues an `org.deleted` event for each deleted organization from
the `deleted_orgs` tombstone (which is never purged), and the consumers re-run their purge, which is a no-op wherever
the data is already gone. It is safe to run at any time and as often as needed; it does not touch the organization's
own rows (they are already deleted) and it refuses an id that is not in the tombstone.

Run it after restoring any service database from a backup, and after any consumer outage longer than the topic's
retention. billing-svc (decommissioned) has no consumer: run `python -m app.org_purge <org>` there for the same ids.
"""
from __future__ import annotations

import argparse
import asyncio
import sys

from sqlalchemy import text

from ..db import engine
from ..events.outbox import TOPIC_AUTH, build_event, enqueue_event
from ..logging_config import log
from .. import service


async def run(org_ids: list[str] | None, *, dry_run: bool = False) -> int:
    """Re-enqueue `org.deleted` for the given orgs (None = every tombstoned org). Returns how many."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rows = (await conn.execute(text("SELECT org_id, slug FROM deleted_orgs ORDER BY requested_at NULLS LAST, org_id"))).all()
        known = {str(r.org_id): r.slug for r in rows}
        wanted = list(known) if org_ids is None else org_ids
        unknown = [o for o in wanted if o not in known]
        if unknown:
            # Never announce the deletion of an org that was not deleted: that would erase a live workspace.
            raise SystemExit(f"refusing: not in deleted_orgs (not a purged organization): {unknown}")
        if dry_run:
            for o in wanted:
                log.info("org_deleted_replay_would_announce", org_id=o)
            return len(wanted)
        for o in wanted:
            await enqueue_event(
                conn,
                topic=TOPIC_AUTH,
                kafka_key=o,
                event=build_event("org.deleted", o, slug=known[o]),
            )
            log.warning("org_deleted_replayed", org_id=o)
    return len(wanted)


def main() -> None:
    ap = argparse.ArgumentParser(description="Re-announce org.deleted for already-purged organizations.")
    ap.add_argument("--org", action="append", help="an organization id (repeatable)")
    ap.add_argument("--all", action="store_true", help="every organization in deleted_orgs")
    ap.add_argument("--dry-run", action="store_true")
    args = ap.parse_args()
    if bool(args.org) == bool(args.all):
        ap.error("give --org <id> (one or more) or --all")
    try:
        count = asyncio.run(run(None if args.all else args.org, dry_run=args.dry_run))
    except Exception:
        log.exception("org_deleted_replay_failed")
        sys.exit(1)
    print(f"{'would announce' if args.dry_run else 'announced'}: {count} org(s)")


if __name__ == "__main__":
    main()
