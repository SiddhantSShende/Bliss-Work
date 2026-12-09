"""Owner-only provisioning of complimentary subscriptions.

    python -m app.jobs.grant_complimentary grant  --org-id <uuid> --expect-org-name "<name>" \\
        --seats 10 --plan annual --years 1 --authority "<who approved it>" \\
        --reason "Owner-authorized complimentary annual subscription." [--dry-run]
    python -m app.jobs.grant_complimentary revoke --org-id <uuid> --reason "<why>" [--dry-run]
    python -m app.jobs.grant_complimentary show   --org-id <uuid>

Run on the host (`docker exec <auth-svc container> ...`). There is deliberately no
HTTP route for this: it is a platform-owner action, and the only way to reach it is
shell access to the service, so no organization member or admin can grant (or
revoke) free service for any organization, including their own.

`grant` is idempotent: repeating it for an organization that already has the same
live grant changes nothing and says so. `--dry-run` performs every step and rolls
the transaction back. `--expect-org-name` makes the command refuse unless the org
id really is the organization you meant.
"""
from __future__ import annotations

import argparse
import asyncio
import getpass
import json
import os
import sys

from sqlalchemy import text

from .. import service
from ..billing import complimentary, entitlement
from ..db import engine


class _DryRun(Exception):
    pass


def _os_user() -> str:
    """The OS account name, or ``uid:<n>`` when the uid has no passwd entry (``docker exec -u 1000``, an arbitrary
    --user, a minimal image). ``getpass.getuser()`` raises then, and the audit line must still be written."""
    try:
        return getpass.getuser()
    except (OSError, KeyError):
        return f"uid:{os.getuid()}"


def _operator(authority: str | None = None) -> str:
    """Who is on the record: the host user running the command, plus (when given) the
    human authority that approved it — a container user alone says nothing about that."""
    who = f"platform-owner-cli:{_os_user()}"
    return f"{who}; authority: {authority.strip()}" if authority and authority.strip() else who


def _view(g: complimentary.Grant) -> dict:
    return {"grantId": g.id, "orgId": g.org_id, "product": complimentary.PRODUCT, "plan": g.plan_type,
            "subscriptionType": "COMPLIMENTARY", "status": g.status, "seats": g.seats,
            "paymentAmountMinor": 0, "paymentStatus": "NOT_REQUIRED", "autoRenew": False,
            "activatedAt": g.activated_at.isoformat(), "expiresAt": g.expires_at.isoformat(),
            "grantedBy": g.granted_by, "reason": g.reason}


async def _show(org_id: str) -> dict:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        e = await entitlement.get_entitlement(conn, org_id)
        rows = (await conn.execute(text("SELECT * FROM complimentary_grants WHERE org_id=:o ORDER BY created_at"),
                                   {"o": org_id})).mappings().all()
    return {"orgId": org_id, "subscriptionType": e.subscription_type, "status": e.status.value, "access": e.access,
            "memberLimit": e.member_limit, "activeMembers": e.active_members, "availableSeats": e.available_seats,
            "periodEnd": e.current_period_end.isoformat() if e.current_period_end else None,
            "grants": [_view(complimentary._grant(r)) for r in rows]}


async def run(args: argparse.Namespace) -> int:
    if args.cmd == "show":
        print(json.dumps(await _show(args.org_id), indent=2))
        return 0
    try:
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)
            if args.cmd == "grant":
                g, created = await complimentary.grant(
                    conn, org_id=args.org_id, seats=args.seats, plan_type=args.plan, years=args.years,
                    granted_by=_operator(getattr(args, "authority", None)), reason=args.reason,
                    expect_org_name=args.expect_org_name)
                out = {"created": created, **_view(g)}
            else:
                g = await complimentary.revoke(conn, org_id=args.org_id, revoked_by=_operator(getattr(args, "authority", None)),
                                              reason=args.reason)
                out = {"revoked": True, **_view(g)}
            if args.dry_run:
                raise _DryRun
    except _DryRun:
        out["dryRun"] = True  # everything above ran; nothing was committed
    except complimentary.ComplimentaryError as exc:
        print(f"refused: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(out, indent=2))
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="grant_complimentary", description=__doc__.splitlines()[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    g = sub.add_parser("grant")
    g.add_argument("--org-id", required=True)
    g.add_argument("--expect-org-name", required=True, help="refuse unless the organization has exactly this name")
    g.add_argument("--seats", type=int, required=True, help="TOTAL purchased seats (not added to the current limit)")
    g.add_argument("--plan", choices=complimentary.PLANS, default="annual")
    g.add_argument("--years", type=int, default=1)
    g.add_argument("--reason", required=True)
    r = sub.add_parser("revoke")
    r.add_argument("--org-id", required=True)
    r.add_argument("--reason", required=True)
    s = sub.add_parser("show")
    s.add_argument("--org-id", required=True)
    for c in (g, r):
        c.add_argument("--dry-run", action="store_true")
        c.add_argument("--authority", help="who approved this (recorded in the audit trail next to the host user)")
    return asyncio.run(run(p.parse_args(argv)))


if __name__ == "__main__":
    sys.exit(main())
