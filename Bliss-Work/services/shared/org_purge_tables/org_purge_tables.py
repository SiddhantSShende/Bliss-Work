"""Shared body of every `org.deleted` consumer: delete one org's rows from a
fixed list of that service's own tables.

Four services (integrations-svc, telemetry-svc, task-svc, sticky-svc) each
react to auth-svc's org-deletion job by wiping their own org-scoped tables,
and until now each carried its own copy of the same loop — bypass RLS,
`DELETE FROM {table} WHERE org_id = :org` per table, log what was actually
removed. Only the table list differs per service, so that is the one thing
callers supply.
"""

from __future__ import annotations

from typing import Awaitable, Callable, Protocol

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession


class Logger(Protocol):
    """The subset of structlog's bound-logger interface this module needs —
    every service's `log` object already satisfies this structurally."""

    def warning(self, event: str, **kw: object) -> None: ...


async def purge_org_tables(
    session: Callable[[], AsyncSession],
    set_bypass_rls: Callable[[AsyncSession], Awaitable[None]],
    log: Logger,
    org_id: str,
    tables: tuple[str, ...],
    *,
    outbox: bool = False,
) -> None:
    """Delete `org_id`'s rows from each of `tables`, in the given order, in one
    transaction, and log which tables actually had rows removed.

    Idempotent: re-running this for an org that is already gone — a redelivery
    after a consumer-group rebalance — is a harmless no-op DELETE per table
    (and a no-op tombstone insert).
    """
    # Tombstone FIRST, in its own committed transaction (see migrations/*_purged_orgs_guard.sql): from this
    # moment the database refuses every INSERT/UPDATE that would put a row back for this org, so a delayed
    # event, a background job or a stale access token cannot recreate what the deletes below remove. It
    # commits before the deletes so that a crash part-way leaves the org guarded AND still to be purged
    # (the redelivered event finishes the job); the reverse order could leave a purged org unguarded.
    async with session() as db:
        await set_bypass_rls(db)
        await db.execute(
            text("INSERT INTO purged_orgs (org_id) VALUES (:org) ON CONFLICT (org_id) DO NOTHING"),
            {"org": org_id},
        )
        await db.commit()
    async with session() as db:
        # Acting on an org we were TOLD about rather than one derived from a
        # request, so there is no request org to scope to — bypass, or every
        # delete below silently matches zero rows.
        await set_bypass_rls(db)
        deleted: dict[str, int] = {}
        for table in tables:
            result = await db.execute(
                text(f"DELETE FROM {table} WHERE org_id = :org"),  # noqa: S608 — fixed table list
                {"org": org_id},
            )
            if result.rowcount:
                deleted[table] = result.rowcount
        if outbox:
            # The outbox has no org_id column; the event payload carries it. Published rows are plaintext JSON
            # copies of what the tables above held, and unpublished ones would announce changes to an
            # organization that no longer exists, so both go.
            result = await db.execute(
                text("DELETE FROM outbox WHERE payload->>'orgId' = :org"),
                {"org": org_id},
            )
            if result.rowcount:
                deleted["outbox"] = result.rowcount
        await db.commit()
    log.warning("org_purged", org_id=org_id, deleted=deleted)
