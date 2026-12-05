"""`rollup_reconciled` persists the half-hour slots (migration 0015) against a real Postgres.

    TELEMETRY_DATABASE_URL=postgresql+asyncpg://user:pw@host/db python -m pytest tests/integration/test_rec_by_slot_rollup.py -q

What only a real database can show: the `rec_by_slot` column exists after the migrations, the upsert writes it,
the slots sum to `rec_active_ms` (overlapping sources counted once), a second run changes nothing, and an
interval that crosses UTC midnight lands in both days' slots.
"""
from __future__ import annotations

import os
import uuid
from datetime import date, datetime, timedelta, timezone

import pytest

pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

if not os.getenv("TELEMETRY_DATABASE_URL"):
    pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)

pytest_asyncio = pytest.importorskip("pytest_asyncio")

from sqlalchemy import text  # noqa: E402

from app.db import dispose_engine, init_engine, run_migrations, session as db_session, set_bypass_rls  # noqa: E402
from app.reconcile_store import rollup_reconciled  # noqa: E402

DAY = date(2026, 7, 20)
D0 = datetime(2026, 7, 20, tzinfo=timezone.utc)
MIN = 60_000


@pytest_asyncio.fixture(loop_scope="module", scope="module", autouse=True)
async def _schema():
    init_engine()
    await run_migrations()
    yield
    await dispose_engine()


async def _seed(db, org, user, device, source, start, end):
    await db.execute(
        text(
            "INSERT INTO activity_intervals "
            "(id, org_id, user_id, device_id, session_id, source, state, started_at, ended_at, confidence, evidence) "
            "VALUES (:id, :o, :u, :d, :s, :src, 'ACTIVE', :a, :b, 90, '{key}')"
        ),
        {"id": str(uuid.uuid4()), "o": org, "u": user, "d": device, "s": str(uuid.uuid4()), "src": source, "a": start, "b": end},
    )


async def _row(db, org, user, day):
    return (
        await db.execute(
            text("SELECT rec_active_ms, rec_by_slot FROM activity_daily WHERE org_id=:o AND user_id=:u AND day=:d"),
            {"o": org, "u": user, "d": day},
        )
    ).first()


@pytest.mark.asyncio(loop_scope="module")
async def test_slots_are_written_sum_to_active_count_overlap_once_and_survive_a_rerun():
    org, user, dev = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        # 09:00-10:00 cursor + 09:30-10:30 legacy on the same device: 09:30-10:00 is one half hour, not two.
        await _seed(db, org, user, dev, "cursor_primary", D0 + timedelta(hours=9), D0 + timedelta(hours=10))
        await _seed(db, org, user, dev, "legacy_os", D0 + timedelta(hours=9, minutes=30), D0 + timedelta(hours=10, minutes=30))
        # 23:45 -> 00:15 crosses UTC midnight.
        await _seed(db, org, user, dev, "cursor_primary", D0 + timedelta(hours=23, minutes=45), D0 + timedelta(days=1, minutes=15))
        await db.commit()

    for _ in range(2):  # the second pass must change nothing
        async with db_session() as db:
            await set_bypass_rls(db)
            await rollup_reconciled(db, DAY)
            await rollup_reconciled(db, DAY + timedelta(days=1))
            await db.commit()

        async with db_session() as db:
            await set_bypass_rls(db)
            day1, day2 = await _row(db, org, user, DAY), await _row(db, org, user, DAY + timedelta(days=1))
        assert day1 is not None and day2 is not None
        slots1 = {int(k): v for k, v in day1.rec_by_slot.items()}
        assert slots1 == {18: 30 * MIN, 19: 30 * MIN, 20: 30 * MIN, 47: 15 * MIN}, slots1
        assert sum(slots1.values()) == day1.rec_active_ms == 105 * MIN
        assert {int(k): v for k, v in day2.rec_by_slot.items()} == {0: 15 * MIN}
        assert day2.rec_active_ms == 15 * MIN
