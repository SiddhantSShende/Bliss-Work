"""Migration 0045: the audit hash-chain "last row" lookup is served by an index.

write_audit() and the audit_log_chain_guard trigger both run
    SELECT seq, entry_hash FROM audit_log WHERE org_id = $1 ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1
under the per-org advisory lock. Before 0045 no index matched that ordering, so the planner read every audit row
(measured 171-267 ms at 1M rows) on every write. This pins the index and the plan shape, and checks the rollback.
"""
from __future__ import annotations

import pathlib
import uuid

import asyncpg
import pytest

from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures)

pytestmark = pytest.mark.integration

ROOT = pathlib.Path(__file__).resolve().parents[2]  # services/auth-svc
LAST_ROW_SQL = (
    "SELECT seq, entry_hash FROM audit_log WHERE org_id = $1 "
    "ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1"
)


async def _seed(conn: asyncpg.Connection, org: uuid.UUID, n: int) -> None:
    await conn.execute(
        """
        INSERT INTO audit_log (id, org_id, action, seq, entry_hash)
        SELECT gen_random_uuid(), $1, 'test.seed', g, decode(md5(g::text) || md5(g::text), 'hex')
          FROM generate_series(1, $2::int) g
        """,
        org,
        n,
    )


async def test_last_row_lookup_uses_the_desc_index_without_a_sort(pg_dsn: str) -> None:
    conn = await asyncpg.connect(pg_dsn)
    try:
        org = uuid.uuid4()
        await _seed(conn, org, 3000)
        await _seed(conn, uuid.uuid4(), 3000)
        await conn.execute("ANALYZE audit_log")
        # enable_seqscan=off asks "CAN an index produce this order?", independent of cost
        # tuning on a small table. Before 0045 the answer was no (the plan had a Sort node).
        await conn.execute("SET enable_seqscan = off")
        plan = "\n".join(r[0] for r in await conn.fetch("EXPLAIN " + LAST_ROW_SQL.replace("$1", f"'{org}'")))
        assert "audit_log_org_seq_desc" in plan, plan
        assert "Sort" not in plan, plan
        row = await conn.fetchrow(LAST_ROW_SQL, org)
        assert row["seq"] == 3000
    finally:
        await conn.close()


async def test_index_definition_matches_the_query_ordering(pg_dsn: str) -> None:
    conn = await asyncpg.connect(pg_dsn)
    try:
        definition = await conn.fetchval("SELECT indexdef FROM pg_indexes WHERE indexname = 'audit_log_org_seq_desc'")
        assert definition is not None
        assert "(org_id, seq DESC NULLS LAST, id DESC)" in definition
        assert "WHERE" not in definition  # a partial index would not serve a query that omits the predicate
    finally:
        await conn.close()


async def test_migration_is_idempotent_and_rollback_drops_the_index(pg_dsn: str) -> None:
    conn = await asyncpg.connect(pg_dsn)
    try:
        up = (ROOT / "migrations/0045_audit_log_last_row_index.sql").read_text()
        down = (ROOT / "rollback/0045_audit_log_last_row_index_down.sql").read_text()
        await conn.execute(up)  # second application: IF NOT EXISTS, must not fail
        await conn.execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations ("
            "filename text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())"
        )
        await conn.execute(down)
        assert await conn.fetchval("SELECT to_regclass('audit_log_org_seq_desc')") is None
        await conn.execute(up)  # and it can be re-applied after a rollback
        assert await conn.fetchval("SELECT to_regclass('audit_log_org_seq_desc')") is not None
    finally:
        await conn.close()
