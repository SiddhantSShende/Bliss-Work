"""The boot-time migration lock must actually serialise concurrent replicas.

Regression for 2026-11-25: two auth-svc replicas started together, both logged
`running_migration 0035_billing_sync_runs.sql` in the same millisecond, and one
died with `duplicate key value violates unique constraint "pg_type_typname_nsp_index"`
(billing-svc: `column "payment_provider" ... already exists`). The advisory lock
was taken on the raw asyncpg connection BEFORE SQLAlchemy had opened a
transaction, so it was released as soon as its own statement finished.

Needs a Postgres superuser DSN in TEST_DATABASE_URL (it creates and drops its own
scratch database); skipped otherwise.
"""
from __future__ import annotations

import asyncio
import os
import uuid
from urllib.parse import urlsplit, urlunsplit

import asyncpg
import pytest
from sqlalchemy import text
from sqlalchemy.ext.asyncio import create_async_engine

from app import db as app_db

DSN = os.environ.get("TEST_DATABASE_URL")
pytestmark = pytest.mark.skipif(not DSN, reason="TEST_DATABASE_URL not set")


def _with_database(dsn: str, name: str) -> str:
    parts = urlsplit(dsn)
    return urlunsplit(parts._replace(path=f"/{name}"))


@pytest.fixture
async def scratch_engine(monkeypatch):
    """A brand-new empty database, with app.db pointed at it."""
    name = f"migtest_{uuid.uuid4().hex[:12]}"
    admin = await asyncpg.connect(DSN)
    await admin.execute(f'CREATE DATABASE "{name}"')
    sa_url = _with_database(DSN, name).replace("postgresql://", "postgresql+asyncpg://", 1)
    engine = create_async_engine(sa_url, pool_size=8)
    monkeypatch.setattr(app_db, "engine", engine)
    try:
        yield engine
    finally:
        await engine.dispose()
        await admin.execute(f'DROP DATABASE IF EXISTS "{name}" WITH (FORCE)')
        await admin.close()


@pytest.fixture
def probe_dir(tmp_path, monkeypatch):
    # CREATE TABLE IF NOT EXISTS is the statement that failed in production: it is
    # idempotent but NOT concurrency-safe, so overlapping runs collide. The sleep
    # keeps the first runner inside its critical section long enough for the
    # others to arrive.
    (tmp_path / "0001_probe.sql").write_text(
        "CREATE TABLE IF NOT EXISTS lock_probe (id uuid PRIMARY KEY, note text);\n"
        "SELECT pg_sleep(0.4);\n"
        "INSERT INTO lock_probe (id, note) VALUES (gen_random_uuid(), 'ran');\n"
    )
    monkeypatch.setattr(app_db, "MIGRATIONS_DIR", tmp_path)
    return tmp_path


async def test_concurrent_boots_run_each_migration_exactly_once(scratch_engine, probe_dir):
    results = await asyncio.gather(*(app_db.run_migrations() for _ in range(4)), return_exceptions=True)
    assert [r for r in results if isinstance(r, Exception)] == []
    async with scratch_engine.connect() as c:
        runs = (await c.execute(text("SELECT count(*) FROM lock_probe"))).scalar_one()
        ledger = (await c.execute(text("SELECT count(*) FROM schema_migrations"))).scalar_one()
    # Serialised: the first replica runs the file, the rest find it in the ledger.
    assert runs == 1
    assert ledger == 1


async def test_lock_is_held_while_a_migration_runs(scratch_engine, probe_dir):
    """A second connection can see the advisory lock mid-migration — the direct
    symptom of the bug was that nothing was ever visible in pg_locks."""
    seen = 0

    async def observe():
        nonlocal seen
        for _ in range(30):
            async with scratch_engine.connect() as c:
                n = (
                    await c.execute(
                        text("SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND granted")
                    )
                ).scalar_one()
            seen = max(seen, n)
            await asyncio.sleep(0.03)

    await asyncio.gather(app_db.run_migrations(), observe())
    assert seen >= 1


async def test_a_failing_migration_rolls_back_the_whole_boot(scratch_engine, probe_dir):
    """One transaction means a later failure leaves no half-applied ledger."""
    (probe_dir / "0002_boom.sql").write_text("SELECT 1/0;\n")
    with pytest.raises(Exception):
        await app_db.run_migrations()
    async with scratch_engine.connect() as c:
        left = (
            await c.execute(text("SELECT to_regclass('public.schema_migrations') IS NOT NULL"))
        ).scalar_one()
        ledger = (
            (await c.execute(text("SELECT count(*) FROM schema_migrations"))).scalar_one() if left else 0
        )
    assert ledger == 0


async def test_the_real_migration_suite_applies_in_one_locked_transaction(scratch_engine, monkeypatch):
    """All of auth-svc's shipped migrations (PL/pgSQL bodies, RLS, triggers) must
    still apply under a single transaction, concurrently, on an empty database."""
    monkeypatch.setattr(app_db, "MIGRATIONS_DIR", app_db.Path(app_db.__file__).resolve().parent.parent / "migrations")
    results = await asyncio.gather(app_db.run_migrations(), app_db.run_migrations(), return_exceptions=True)
    assert [r for r in results if isinstance(r, Exception)] == []
    async with scratch_engine.connect() as c:
        n = (await c.execute(text("SELECT count(*) FROM schema_migrations"))).scalar_one()
    assert n == len(list(app_db.MIGRATIONS_DIR.glob("*.sql")))
