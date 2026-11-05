"""Compare authdb's audit log with the external archive.

    python -m app.jobs.audit_reconcile              # every org; exit 1 on any discrepancy
    python -m app.jobs.audit_reconcile --org <uuid>
    python -m app.jobs.audit_reconcile --anchor     # also print the newest archived hash per org

Run it daily (and after any incident). Exit status: 0 consistent, 1 tampering or
corruption evidence (a missing, altered or mis-chained entry), 2 not configured.
Entries still waiting to be exported are reported as lag, never as a failure.
Ship the --anchor output somewhere the database operators cannot write.
"""
from __future__ import annotations

import argparse
import asyncio
import json
import sys

from .. import audit_archive


async def _run(org: str | None, anchor: bool) -> int:
    arc = await audit_archive.connect()
    if arc is None:
        print("AUDIT_ARCHIVE_DATABASE_URL is not set", file=sys.stderr)
        return 2
    try:
        rep = await audit_archive.reconcile(arc, org)
    finally:
        await arc.close()
    out = {
        "ok": rep.ok, "orgs": rep.orgs, "lagEntries": rep.lag,
        "discrepancies": [d.__dict__ for d in rep.discrepancies],
    }
    if anchor:
        out["anchors"] = rep.anchors
    print(json.dumps(out, indent=2, default=str))
    return 0 if rep.ok else 1


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--org")
    ap.add_argument("--anchor", action="store_true")
    args = ap.parse_args()
    sys.exit(asyncio.run(_run(args.org, args.anchor)))


if __name__ == "__main__":
    main()
