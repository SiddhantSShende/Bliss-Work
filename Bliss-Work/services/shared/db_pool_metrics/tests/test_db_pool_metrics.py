"""Tests for instrument_pool_acquire_duration (Phase 5.6).

Needs a real Postgres (the acquisition path is what's under test, and a
fake Querier can't reproduce a real pool_timeout/overflow exhaustion).
Set TEST_DATABASE_URL to an asyncpg-reachable DSN to run these; skipped
otherwise, matching every other service's own scratch-DB test convention in
this repo. Never points at production — only ever a scratch/throwaway DB the
caller provides.
"""
from __future__ import annotations

import os

import pytest

pytest.importorskip("sqlalchemy")
pytest.importorskip("asyncpg")

from sqlalchemy import exc as sa_exc  # noqa: E402
from sqlalchemy import text  # noqa: E402
from sqlalchemy.ext.asyncio import create_async_engine  # noqa: E402

from db_pool_metrics import (  # noqa: E402
    DB_POOL_ACQUIRE_DURATION,
    DB_POOL_ACQUIRE_TIMEOUTS,
    instrument_pool,
    instrument_pool_acquire_duration,
)

DSN = os.environ.get("TEST_DATABASE_URL")
pytestmark = pytest.mark.skipif(not DSN, reason="set TEST_DATABASE_URL to a scratch Postgres to run these")


def _asyncpg_dsn() -> str:
    assert DSN is not None
    return DSN.replace("postgresql://", "postgresql+asyncpg://", 1)


def _hist_count(service: str, pool: str) -> float:
    for metric in DB_POOL_ACQUIRE_DURATION.collect():
        for s in metric.samples:
            if s.name.endswith("_count") and s.labels.get("service") == service and s.labels.get("pool") == pool:
                return s.value
    return 0.0


def _timeout_count(service: str, pool: str) -> float:
    for metric in DB_POOL_ACQUIRE_TIMEOUTS.collect():
        for s in metric.samples:
            if s.name.endswith("_total") and s.labels.get("service") == service and s.labels.get("pool") == pool:
                return s.value
    return 0.0


@pytest.mark.asyncio
async def test_successful_acquisition_is_recorded_and_works_normally():
    service = "test-db-pool-metrics-success"
    engine = create_async_engine(_asyncpg_dsn(), pool_size=2, max_overflow=0)
    try:
        instrument_pool(engine, service=service)
        instrument_pool_acquire_duration(engine, service=service)

        before = _hist_count(service, "primary")
        async with engine.begin() as conn:
            result = await conn.execute(text("SELECT 1"))
            assert result.scalar() == 1
        after = _hist_count(service, "primary")

        assert after == before + 1
    finally:
        await engine.dispose()


@pytest.mark.asyncio
async def test_transaction_semantics_are_unchanged_rollback_still_rolls_back():
    service = "test-db-pool-metrics-txn"
    engine = create_async_engine(_asyncpg_dsn(), pool_size=2, max_overflow=0)
    try:
        instrument_pool_acquire_duration(engine, service=service)

        async with engine.begin() as conn:
            await conn.execute(text("CREATE TABLE IF NOT EXISTS pool_metrics_rollback_t (id int)"))
            await conn.execute(text("DELETE FROM pool_metrics_rollback_t"))

        with pytest.raises(RuntimeError):
            async with engine.begin() as conn:
                await conn.execute(text("INSERT INTO pool_metrics_rollback_t (id) VALUES (1)"))
                raise RuntimeError("force rollback")

        async with engine.connect() as conn:
            count = (await conn.execute(text("SELECT count(*) FROM pool_metrics_rollback_t"))).scalar()
        assert count == 0
    finally:
        await engine.dispose()


@pytest.mark.asyncio
async def test_pool_exhaustion_still_times_out_and_is_counted():
    service = "test-db-pool-metrics-timeout"
    engine = create_async_engine(_asyncpg_dsn(), pool_size=1, max_overflow=0, pool_timeout=0.2)
    try:
        instrument_pool_acquire_duration(engine, service=service)
        timeouts_before = _timeout_count(service, "primary")

        holder = await engine.connect()
        try:
            with pytest.raises(sa_exc.TimeoutError):
                async with engine.connect():
                    pass
        finally:
            await holder.close()

        assert _timeout_count(service, "primary") == timeouts_before + 1
    finally:
        await engine.dispose()


@pytest.mark.asyncio
async def test_no_additional_queries_are_issued_by_the_instrumentation():
    """The wrapper must only time _do_get, never itself talk to the DB —
    confirmed by counting actual statement executions via SQLAlchemy's own
    `before_cursor_execute` event for one connect + one SELECT."""
    from sqlalchemy import event

    service = "test-db-pool-metrics-no-extra-queries"
    engine = create_async_engine(_asyncpg_dsn(), pool_size=2, max_overflow=0)
    try:
        instrument_pool_acquire_duration(engine, service=service)

        executed: list[str] = []

        @event.listens_for(engine.sync_engine, "before_cursor_execute")
        def _record(conn, cursor, statement, parameters, context, executemany):
            executed.append(statement)

        async with engine.connect() as conn:
            await conn.execute(text("SELECT 1"))

        assert len(executed) == 1, f"expected exactly 1 statement, instrumentation issued extra queries: {executed}"
    finally:
        await engine.dispose()
