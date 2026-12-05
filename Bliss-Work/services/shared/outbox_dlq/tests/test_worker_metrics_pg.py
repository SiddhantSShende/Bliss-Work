"""Real-Postgres check of the bounded backlog count and the claim_rows hook.

Skipped unless OUTBOX_PG_DSN is set (postgresql+asyncpg://...). Creates and drops
its own `outbox` table in a scratch schema, so it can run against any throwaway DB.
"""
from __future__ import annotations

import os
import uuid
from datetime import datetime, timezone

import pytest

PAST = datetime(2026, 1, 1, tzinfo=timezone.utc)
DSN = os.environ.get("OUTBOX_PG_DSN")
pytestmark = pytest.mark.skipif(not DSN, reason="OUTBOX_PG_DSN not set")

import outbox_dlq as dlq  # noqa: E402
import worker_metrics as wm  # noqa: E402

DDL = """
CREATE TABLE outbox (
  id uuid PRIMARY KEY, topic text NOT NULL, kafka_key text NOT NULL, payload jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), published_at timestamptz,
  lease_owner text, lease_until timestamptz,
  publish_attempts int NOT NULL DEFAULT 0, publish_error text, dead_lettered_at timestamptz);
CREATE INDEX ON outbox (created_at) WHERE published_at IS NULL AND dead_lettered_at IS NULL;
"""


@pytest.fixture
async def db():
    from sqlalchemy import text
    from sqlalchemy.ext.asyncio import create_async_engine

    eng = create_async_engine(DSN)
    async with eng.connect() as c:
        await c.execute(text("DROP SCHEMA IF EXISTS wm_test CASCADE"))
        await c.execute(text("CREATE SCHEMA wm_test"))
        await c.execute(text("SET search_path TO wm_test"))
        for stmt in DDL.strip().split(";\n"):
            if stmt.strip():
                await c.execute(text(stmt))
        await c.commit()
        yield c
        await c.rollback()
        await c.execute(text("DROP SCHEMA wm_test CASCADE"))
        await c.commit()
    await eng.dispose()


async def _insert(c, n, **cols):
    from sqlalchemy import text

    for _ in range(n):
        await c.execute(
            text("INSERT INTO outbox (id, topic, kafka_key, payload, published_at, dead_lettered_at, lease_owner, lease_until) "
                 "VALUES (:id,'t','k','{}'::jsonb,:pub,:dead,:lo,:lu)"),
            {"id": str(uuid.uuid4()), "pub": cols.get("pub"), "dead": cols.get("dead"),
             "lo": cols.get("lo"), "lu": cols.get("lu")},
        )


async def test_count_pending_excludes_published_and_dead_lettered_includes_leased(db):
    await _insert(db, 4)                                   # pending
    await _insert(db, 2, lo="w")                  # leased marker (still unpublished => pending)
    await _insert(db, 3, pub=PAST)  # published
    await _insert(db, 5, dead=PAST)      # dead-lettered
    assert await wm.count_pending(db, 10_000) == 6


async def test_count_pending_saturates_at_cap(db):
    await _insert(db, 30)
    assert await wm.count_pending(db, 10) == 10


async def test_claim_rows_refreshes_the_gauge_and_is_rate_limited(db):
    from prometheus_client import REGISTRY

    svc = f"pgtest-{uuid.uuid4().hex[:6]}"
    await _insert(db, 7)
    owner, rows = await dlq.claim_rows(db, 3, service=svc)
    assert len(rows) == 3
    assert REGISTRY.get_sample_value("worker_queue_depth", {"service": svc, "worker": "outbox", "runtime": "python"}) == 7
    await _insert(db, 5)
    await dlq.claim_rows(db, 3, service=svc)  # within the 5 s window: gauge unchanged
    assert REGISTRY.get_sample_value("worker_queue_depth", {"service": svc, "worker": "outbox", "runtime": "python"}) == 7


async def test_failed_count_does_not_abort_the_claim_transaction(db):
    """The depth query runs in a SAVEPOINT: breaking it must not poison the claim."""
    from sqlalchemy import text

    await _insert(db, 2)
    real = wm.PENDING_SQL
    wm.PENDING_SQL = "SELECT count(*) FROM no_such_table"
    try:
        svc = f"pgtest-{uuid.uuid4().hex[:6]}"
        owner, rows = await dlq.claim_rows(db, 5, service=svc)
    finally:
        wm.PENDING_SQL = real
    assert len(rows) == 2
    await db.execute(text("SELECT 1"))  # transaction still usable


async def test_claim_rows_lease_update_runs_on_asyncpg_and_sets_a_future_lease(db):
    """Regression: `(:seconds || ' seconds')::interval` raised 'expected str, got int' on asyncpg."""
    from sqlalchemy import text

    await _insert(db, 2)
    owner, rows = await dlq.claim_rows(db, 5)
    assert len(rows) == 2
    got = (await db.execute(text(
        "SELECT count(*) FROM outbox WHERE lease_owner = :o AND lease_until > now() + interval '20 seconds' "
        "AND lease_until <= now() + interval '31 seconds'"), {"o": owner})).scalar_one()
    assert got == 2
