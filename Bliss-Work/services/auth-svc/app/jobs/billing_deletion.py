"""Delete organisations whose billing grace period has ended (lifecycle Stage 5) -- fail closed.

    python -m app.jobs.billing_deletion              # dry run: run every gate, report what WOULD be deleted (the default)
    python -m app.jobs.billing_deletion --execute    # delete (or set BILLING_DELETION_EXECUTE=1)

NOT scheduled by anything in this repository. Enabling it needs: a real backup-verification facility (BILLING_BACKUP_MANIFEST_DIR,
see app/billing/backup_verification.py), AEIV credentials, and an authorised timer in the slot after the backup
(scripts/billing-deletion.sh). Without them every job is BLOCKED with a stated reason; nothing is deleted.
Exit status is non-zero if any deletion FAILED or any job was BLOCKED (so a timer goes red instead of silently doing nothing), or
the run crashed. All safety checks live in `app.billing.deletion`. Metrics are pushed to the Pushgateway like billing-sync's.
"""
from __future__ import annotations

import argparse
import asyncio
import os
import sys
import time

from ..billing import deletion
from ..logging_config import log
from .billing_sync import PUSHGATEWAY_URL


async def _run(execute: bool) -> tuple[deletion.RunResult, dict]:
    res = await deletion.run(execute=execute)
    m = await deletion.collect_metrics()
    return res, m


def _push(lines: list[str]) -> None:
    """Best-effort: metrics must never turn a safe run into a failed one."""
    import urllib.request

    try:
        req = urllib.request.Request(f"{PUSHGATEWAY_URL}/metrics/job/blisswork_billing_deletion", data=("\n".join(lines) + "\n").encode(), method="PUT")
        urllib.request.urlopen(req, timeout=3).close()
    except Exception as exc:  # noqa: BLE001
        log.warning("billing_deletion_metrics_push_failed", error=type(exc).__name__)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--execute", action="store_true", help="actually delete (default: dry run)")
    args = ap.parse_args()
    execute = args.execute or os.environ.get("BILLING_DELETION_EXECUTE", "").lower() in ("1", "true", "yes")
    try:
        res, m = asyncio.run(_run(execute))
    except Exception:
        log.exception("billing_deletion_run_failed")
        _push(["blisswork_billing_deletion_last_run_ok 0", f"blisswork_billing_deletion_executor_enabled {1 if execute else 0}"])
        sys.exit(1)
    ok = res.failed == 0 and res.blocked == 0
    _push(deletion.metric_lines(m, execute=execute, now_ts=time.time(), run_ok=ok, blocked_this_run=res.blocked, failed_this_run=res.failed,
                               backup_verify_seconds=res.backup_verify_seconds))
    print(f"{'deleted' if execute else 'would delete'}: {res.count(deletion.DELETED if execute else deletion.WOULD_DELETE)} org(s); "
          f"cancelled={res.count(deletion.CANCELLED)} rescheduled={res.count(deletion.RESCHEDULED)} skipped={res.count(deletion.SKIPPED)} "
          f"blocked={res.blocked} failed={res.failed}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
