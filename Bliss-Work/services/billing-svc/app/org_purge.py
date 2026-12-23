"""Erase one organization from billingdb.

billing-svc is decommissioned (removed from compose/deploy; see docs/operations), so there is no running consumer to
act on `org.deleted`. Its database, however, still exists and still holds rows keyed by org id (credit accounts and
ledger, purchases, membership renewal state, and the legacy support-donation records). Organization deletion must
reach them, so this module is the offline equivalent of the other services' `org.deleted` handlers:

    python -m app.org_purge <org-uuid> [<org-uuid> ...]

Run it (by an operator, against billingdb) for every organization in auth-svc's `deleted_orgs`. It is idempotent: an
org that is already gone deletes nothing. One transaction per org, children before parents (no ON DELETE CASCADE
exists in this schema), and the outbox rows carrying the org id are removed with it.

There is no RLS in billingdb (no policies), so no bypass is needed. There is no `org_keys` table either: billing-svc
never encrypted per-org columns, so there is nothing to crypto-shred, only rows to delete.
"""
from __future__ import annotations

import asyncio
import sys
import uuid

from sqlalchemy import text

from .db import init_engine, session

# Tables whose rows reach the org only THROUGH a parent: (child, parent, fk column, parent key).
_VIA_PARENT: tuple[tuple[str, str, str, str], ...] = (
    ("support_donation_disputes", "support_donations", "donation_id", "id"),
    ("support_donation_provider_events", "support_donations", "donation_id", "id"),
    ("support_donation_refunds", "support_donations", "donation_id", "id"),
    ("support_donation_transitions", "support_donations", "donation_id", "id"),
    ("credit_purchase_attempts", "credit_purchases", "purchase_id", "id"),
)

# Org-scoped tables (`org_id` column), children first.
ORG_TABLES: tuple[str, ...] = (
    "credit_ledger",
    "credit_purchases",
    "billing_renewal_runs",
    "membership_renewal_runs",
    "org_membership_billing",
    "org_low_balance_alert_state",
    "org_billing_state",
    "support_donations",
    "billing_accounts",
)


async def purge_org(org_id: str) -> dict[str, int]:
    uuid.UUID(org_id)  # a malformed id must fail loudly, never match "nothing"
    deleted: dict[str, int] = {}
    async with session() as db:
        for child, parent, fk, key in _VIA_PARENT:
            result = await db.execute(
                text(f"DELETE FROM {child} WHERE {fk} IN (SELECT {key} FROM {parent} WHERE org_id = :org)"),  # noqa: S608 — fixed list
                {"org": org_id},
            )
            if result.rowcount:
                deleted[child] = result.rowcount
        for table in ORG_TABLES:
            result = await db.execute(text(f"DELETE FROM {table} WHERE org_id = :org"), {"org": org_id})  # noqa: S608 — fixed list
            if result.rowcount:
                deleted[table] = result.rowcount
        result = await db.execute(text("DELETE FROM outbox WHERE payload->>'orgId' = :org"), {"org": org_id})
        if result.rowcount:
            deleted["outbox"] = result.rowcount
        await db.commit()
    return deleted


def main() -> None:
    orgs = sys.argv[1:]
    if not orgs:
        sys.exit("usage: python -m app.org_purge <org-uuid> [<org-uuid> ...]")

    async def run() -> None:
        init_engine()
        for org in orgs:
            print(org, await purge_org(org))

    asyncio.run(run())


if __name__ == "__main__":
    main()
