"""org.deleted must actually purge the org's telemetry rows.

Runs purge_org() against the REAL migrated schema — this is exactly what would
have caught activity_sessions being added by 0005_activity_sessions.sql without
ever being added to org_purge.py's _TABLES: unlike the sibling bugs this
mirrors (services/integrations-svc and services/task-svc's test_org_purge.py),
a MISSING table doesn't make the purge raise — it just silently never deletes
that table's rows, so the plaintext title/app_name/domain columns
0005_activity_sessions.sql documents (an indexed-lookup exception to this
service's usual encrypt-everything convention) would survive an org's
"deletion" forever, unprotected by the crypto-shred that covers every other
table here.

    TELEMETRY_DATABASE_URL=postgresql://taskboard:taskboard_dev_pw@postgres:5432/telemetrydb_scratch \\
        python -m pytest tests/integration/test_org_purge.py -q
"""
from __future__ import annotations

import os
import uuid

import pytest

pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

if not os.getenv("TELEMETRY_DATABASE_URL"):
    pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)

pytest_asyncio = pytest.importorskip("pytest_asyncio")

from sqlalchemy import text  # noqa: E402

from app.db import dispose_engine, init_engine, run_migrations  # noqa: E402
from app.config import settings  # noqa: E402
from crypto import init_cryptor  # noqa: E402

ORG = str(uuid.uuid4())


@pytest_asyncio.fixture(loop_scope="module", scope="module", autouse=True)
async def _migrated_db():
    init_engine()
    await run_migrations()
    # purge_org() clears the cryptor's cached plaintext DEKs for a purged
    # org (Phase 6 fix) — mirror main.py's lifespan, which always inits the
    # cryptor before anything can reach purge_org in production.
    init_cryptor(settings)
    yield
    await dispose_engine()


async def _seed_activity_session(org_id: str) -> str:
    from app.db import session, set_bypass_rls

    session_id = str(uuid.uuid4())
    async with session() as db:
        await set_bypass_rls(db)
        await db.execute(
            text(
                """
                INSERT INTO activity_sessions
                    (id, org_id, user_id, anchor_event_id, started_at, ended_at,
                     duration_ms, kind, app_name)
                VALUES
                    (:id, :org, gen_random_uuid(), gen_random_uuid(), now(), now(),
                     1000, 'app', 'Chrome')
                """
            ),
            {"id": session_id, "org": org_id},
        )
        await db.commit()
    return session_id


async def test_purge_org_removes_activity_sessions():
    from app.org_purge import purge_org
    from app.db import session, set_bypass_rls

    await _seed_activity_session(ORG)

    await purge_org(ORG)  # must not raise, and must not silently skip this table

    async with session() as db:
        await set_bypass_rls(db)
        remaining = (
            await db.execute(
                text("SELECT count(*) AS n FROM activity_sessions WHERE org_id = :o"),
                {"o": ORG},
            )
        ).one()
        assert remaining.n == 0


async def test_purge_org_is_idempotent_on_an_org_with_nothing_to_delete():
    from app.org_purge import purge_org

    # A redelivered org.deleted event, or one for an org with no telemetry data
    # at all, must be a harmless no-op — not an error.
    await purge_org(str(uuid.uuid4()))


# ── Drift guard + "a deleted org stays deleted" (added with migration 0016_purged_orgs_guard) ───────────
async def _org_tables_in_schema() -> set[str]:
    from app.db import session, set_bypass_rls

    async with session() as db:
        await set_bypass_rls(db)
        rows = (
            await db.execute(
                text(
                    "SELECT c.relname FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid "
                    "AND a.attname = 'org_id' AND NOT a.attisdropped "
                    "WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition "
                    "AND c.relnamespace = 'public'::regnamespace AND c.relname <> 'purged_orgs'"
                )
            )
        ).scalars().all()
    return set(rows)


async def test_every_org_scoped_table_is_in_the_purge_list():
    from app.org_purge import _TABLES

    missing = sorted(await _org_tables_in_schema() - set(_TABLES))
    assert not missing, (
        f"org-scoped tables {missing} are not purged by org.deleted, so they outlive their organization. "
        "Add them to _TABLES (children before parents, org_keys last)."
    )


async def _insert_sqlstate(table: str, org_id: str):
    from sqlalchemy.exc import DBAPIError

    from app.db import session, set_bypass_rls

    async with session() as db:
        await set_bypass_rls(db)
        try:
            # Only org_id is supplied: the guard trigger is BEFORE INSERT, so for a deleted org it fires first
            # (23514); for a live org the missing NOT NULL columns are reported instead (23502).
            await db.execute(text(f"INSERT INTO {table} (org_id) VALUES (:o)"), {"o": org_id})
            await db.commit()
            return None
        except DBAPIError as exc:
            await db.rollback()
            return getattr(exc.orig, "sqlstate", None) or getattr(exc.orig, "pgcode", None)


async def test_a_purged_org_cannot_be_recreated_by_a_late_write():
    from app.org_purge import purge_org

    org = str(uuid.uuid4())
    assert await _insert_sqlstate("activity_sessions", org) == "23502"  # a live org: only the NOT NULL columns object
    await purge_org(org)
    assert await _insert_sqlstate("activity_sessions", org) == "23514"  # purged: refused, and 23514 is a PERMANENT error
    await purge_org(org)  # a redelivered org.deleted is still a harmless no-op
    other = str(uuid.uuid4())
    assert await _insert_sqlstate("activity_sessions", other) == "23502"  # another org is unaffected
