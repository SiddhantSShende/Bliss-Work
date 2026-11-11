"""PERF-BE-01: `_fetch`'s per-org-batch of 5 queries, against a real Postgres.

    TELEMETRY_DATABASE_URL=postgresql://telemetry_user:pw@host/telemetrydb \\
        python -m pytest tests/integration/test_reconcile_store_batching.py -q

Needs a real database because the thing under test IS the query plan: whether
the JOIN-against-unnest-pairs form in `_fetch` actually returns the same rows a
true per-org loop would (a genuine pairwise match, not an independent-array-
filter approximation - see `test_batched_fetch_rejects_cross_org_collision_on_shared_user_id`),
and does it in a flat number of round trips regardless of how many distinct
orgs are in the chunk.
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

from sqlalchemy import event, text  # noqa: E402

from app.db import dispose_engine, get_engine, init_engine, run_migrations, session as db_session, set_bypass_rls  # noqa: E402
from app.reconcile_store import _fetch, reconcile_users_day, rollup_reconciled  # noqa: E402

DAY = date(2026, 6, 15)
DAY_START = datetime(2026, 6, 15, tzinfo=timezone.utc)


@pytest_asyncio.fixture(loop_scope="module", scope="module", autouse=True)
async def _schema():
    # Schema setup only - NOT the full app lifespan. The app's sweeper/roller/
    # Kafka consumer background tasks also touch user_sessions/activity_intervals
    # on their own schedule, which would contaminate this file's round-trip counts.
    init_engine()
    await run_migrations()
    yield
    await dispose_engine()


class _QueryCounter:
    """Counts real statements sent to Postgres, keyed by which table they touch."""

    def __init__(self):
        self.by_table: dict[str, int] = {}
        self._listening = False

    def _before_cursor_execute(self, conn, cursor, statement, parameters, context, executemany):
        for table in (
            "activity_intervals",
            "user_sessions",
            "meeting_stints",
            "activity_ingest_counters",
            "activity_devices",
        ):
            if table in statement:
                self.by_table[table] = self.by_table.get(table, 0) + 1
                return

    def __enter__(self):
        event.listen(get_engine().sync_engine, "before_cursor_execute", self._before_cursor_execute)
        self._listening = True
        return self

    def __exit__(self, *exc):
        if self._listening:
            event.remove(get_engine().sync_engine, "before_cursor_execute", self._before_cursor_execute)

    @property
    def total(self) -> int:
        return sum(self.by_table.values())


async def _seed_interval(db, org: str, user: str, started: datetime, ended: datetime, state="ACTIVE"):
    await db.execute(
        text(
            "INSERT INTO activity_intervals "
            "(id, org_id, user_id, device_id, session_id, source, state, started_at, ended_at, confidence, evidence) "
            "VALUES (:id, :org, :user, :dev, :sess, 'cursor_primary', :state, :s, :e, 90, '{key}')"
        ),
        {
            "id": str(uuid.uuid4()), "org": org, "user": user,
            "dev": str(uuid.uuid4()), "sess": str(uuid.uuid4()),
            "state": state, "s": started, "e": ended,
        },
    )


@pytest.mark.asyncio(loop_scope="module")
async def test_batched_fetch_covers_many_distinct_orgs_in_flat_round_trips():
    """The actual PERF-BE-01 scenario: a chunk of pairs spanning many small orgs
    should still cost ~5 round trips total (one per table), not 5 per org."""
    pairs = []
    async with db_session() as db:
        await set_bypass_rls(db)
        for _ in range(8):
            org, user = str(uuid.uuid4()), str(uuid.uuid4())
            await _seed_interval(db, org, user, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
            pairs.append((org, user))
        await db.commit()

    async with db_session() as db:
        await set_bypass_rls(db)
        with _QueryCounter() as qc:
            intervals, sessions, stints, open_until, counters, shared = await _fetch(
                db, pairs, int(DAY_START.timestamp() * 1000), int((DAY_START + timedelta(days=1)).timestamp() * 1000), DAY
            )
    # One query per table, regardless of 8 distinct orgs: not 5 * 8 = 40.
    assert qc.by_table == {
        "activity_intervals": 1, "user_sessions": 1, "meeting_stints": 1,
        "activity_ingest_counters": 1, "activity_devices": 1,
    }, qc.by_table
    # And every org's interval actually came back — batching didn't drop anyone.
    got_pairs = {(str(r.org_id), str(r.user_id)) for r in intervals}
    assert got_pairs == set(pairs)


@pytest.mark.asyncio(loop_scope="module")
async def test_batched_fetch_does_not_leak_across_orgs():
    """org_id = ANY() AND user_id = ANY() must not return a row for a (org,user)
    combination that was never actually requested, even when multiple orgs and
    users are batched into the same two arrays."""
    org_a, org_b = str(uuid.uuid4()), str(uuid.uuid4())
    user_a, user_b = str(uuid.uuid4()), str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        await _seed_interval(db, org_a, user_a, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
        await _seed_interval(db, org_b, user_b, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
        await db.commit()

    async with db_session() as db:
        await set_bypass_rls(db)
        # Ask only for (org_a, user_a) and (org_b, user_b) - never (org_a, user_b).
        intervals, *_ = await _fetch(
            db, [(org_a, user_a), (org_b, user_b)],
            int(DAY_START.timestamp() * 1000), int((DAY_START + timedelta(days=1)).timestamp() * 1000), DAY,
        )
    got_pairs = {(str(r.org_id), str(r.user_id)) for r in intervals}
    assert got_pairs == {(org_a, user_a), (org_b, user_b)}


@pytest.mark.asyncio(loop_scope="module")
async def test_batched_fetch_rejects_cross_org_collision_on_shared_user_id():
    """Adversarial case the independent-array-filter form (`org_id = ANY(:orgs)
    AND user_id = ANY(:uids)`) could not see: the SAME literal user_id value
    existing under TWO DIFFERENT org_ids (never produced by any real write path
    today, since auth-svc mints one uuid per person-per-org — but nothing in
    this table's own schema forbids it). A real per-pair match must exclude
    the other org's row for that id even though both its org_id and its
    user_id individually appear somewhere in the requested arrays; only the
    JOIN-against-unnest-pairs form enforces this at the database level."""
    org_a, org_b = str(uuid.uuid4()), str(uuid.uuid4())
    shared_user_id = str(uuid.uuid4())  # same id, both orgs - the adversarial part.
    real_org_b_user = str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        # org_a's legitimate row for shared_user_id - this one SHOULD come back.
        await _seed_interval(db, org_a, shared_user_id, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
        # org_b's genuine row for its own real member - also requested, should come back.
        await _seed_interval(db, org_b, real_org_b_user, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
        # org_b's row for the SAME shared_user_id value - never requested, must never come back.
        await _seed_interval(db, org_b, shared_user_id, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
        await db.commit()

    async with db_session() as db:
        await set_bypass_rls(db)
        # Request ONLY (org_a, shared_user_id) and (org_b, real_org_b_user) - never
        # (org_b, shared_user_id), even though org_b is in `orgs` and shared_user_id
        # is in `uids` at the same time.
        intervals, *_ = await _fetch(
            db, [(org_a, shared_user_id), (org_b, real_org_b_user)],
            int(DAY_START.timestamp() * 1000), int((DAY_START + timedelta(days=1)).timestamp() * 1000), DAY,
        )
    got_pairs = {(str(r.org_id), str(r.user_id)) for r in intervals}
    assert got_pairs == {(org_a, shared_user_id), (org_b, real_org_b_user)}
    assert (org_b, shared_user_id) not in got_pairs


@pytest.mark.asyncio(loop_scope="module")
async def test_batched_fetch_empty_pairs():
    async with db_session() as db:
        await set_bypass_rls(db)
        intervals, sessions, stints, open_until, counters, shared = await _fetch(
            db, [], int(DAY_START.timestamp() * 1000), int((DAY_START + timedelta(days=1)).timestamp() * 1000), DAY
        )
    assert intervals == [] and sessions == [] and stints == [] and counters == [] and shared == []


@pytest.mark.asyncio(loop_scope="module")
async def test_batched_fetch_duplicate_org_in_pairs():
    """Two different users in the SAME org, both in the pairs list: the org
    appears twice in the `orgs` array passed to ANY() - must not double-count
    or drop either user's interval."""
    org = str(uuid.uuid4())
    user_a, user_b = str(uuid.uuid4()), str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        await _seed_interval(db, org, user_a, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
        await _seed_interval(db, org, user_b, DAY_START + timedelta(minutes=5), DAY_START + timedelta(minutes=15))
        await db.commit()

    async with db_session() as db:
        await set_bypass_rls(db)
        intervals, *_ = await _fetch(
            db, [(org, user_a), (org, user_b)],
            int(DAY_START.timestamp() * 1000), int((DAY_START + timedelta(days=1)).timestamp() * 1000), DAY,
        )
    got_pairs = {(str(r.org_id), str(r.user_id)) for r in intervals}
    assert got_pairs == {(org, user_a), (org, user_b)}


@pytest.mark.asyncio(loop_scope="module")
async def test_rollup_reconciled_writes_across_many_orgs_in_one_pass():
    """End-to-end: rollup_reconciled() for a day with several small orgs still
    writes a correct activity_daily row per person, batched or not."""
    orgs_users = []
    async with db_session() as db:
        await set_bypass_rls(db)
        for _ in range(5):
            org, user = str(uuid.uuid4()), str(uuid.uuid4())
            await _seed_interval(db, org, user, DAY_START + timedelta(hours=1), DAY_START + timedelta(hours=2))
            orgs_users.append((org, user))
        await db.commit()

    async with db_session() as db:
        await set_bypass_rls(db)
        written = await rollup_reconciled(db, DAY)
        await db.commit()
    assert written >= 5

    async with db_session() as db:
        await set_bypass_rls(db)
        for org, user in orgs_users:
            row = (
                await db.execute(
                    text(
                        "SELECT rec_active_ms, reconciled_at FROM activity_daily "
                        "WHERE org_id = :o AND user_id = :u AND day = :d"
                    ),
                    {"o": org, "u": user, "d": DAY},
                )
            ).first()
            assert row is not None, f"no activity_daily row written for {org}/{user}"
            assert row.rec_active_ms == 3_600_000, row.rec_active_ms  # exactly 1h ACTIVE
            assert row.reconciled_at is not None


@pytest.mark.asyncio(loop_scope="module")
async def test_reconcile_users_day_single_org_unaffected():
    """reconcile_users_day (single-org public API) must behave exactly as before:
    it already only ever sees one org, so this batch must not change its output."""
    org = str(uuid.uuid4())
    user_a, user_b = str(uuid.uuid4()), str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        await _seed_interval(db, org, user_a, DAY_START + timedelta(hours=1), DAY_START + timedelta(hours=1, minutes=30))
        await _seed_interval(db, org, user_b, DAY_START + timedelta(hours=2), DAY_START + timedelta(hours=2, minutes=45))
        await db.commit()

    async with db_session() as db:
        await set_bypass_rls(db)
        totals = await reconcile_users_day(db, org, [user_a, user_b], DAY)
    assert set(totals) == {user_a, user_b}
    assert totals[user_a].active_ms == 30 * 60_000
    assert totals[user_b].active_ms == 45 * 60_000


@pytest.mark.asyncio(loop_scope="module")
async def test_shared_devices_scoped_correctly_when_orgs_batched():
    """_SHARED_DEVICES must only flag a shared device within the SAME org, even
    when two different orgs sharing array slots are fetched in one call."""
    org_a, org_b = str(uuid.uuid4()), str(uuid.uuid4())
    user1, user2, user3 = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
    device = str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        # user1 and user2 share a device WITHIN org_a -> both should be flagged.
        await db.execute(
            text(
                "INSERT INTO activity_devices (org_id, user_id, device_id, first_seen_at, last_seen_at) "
                "VALUES (:o, :u, :d, now(), now())"
            ),
            {"o": org_a, "u": user1, "d": device},
        )
        await db.execute(
            text(
                "INSERT INTO activity_devices (org_id, user_id, device_id, first_seen_at, last_seen_at) "
                "VALUES (:o, :u, :d, now(), now())"
            ),
            {"o": org_a, "u": user2, "d": device},
        )
        # user3 in org_b has the SAME device id, but a different org - must NOT
        # be flagged as shared with org_a's users.
        await db.execute(
            text(
                "INSERT INTO activity_devices (org_id, user_id, device_id, first_seen_at, last_seen_at) "
                "VALUES (:o, :u, :d, now(), now())"
            ),
            {"o": org_b, "u": user3, "d": device},
        )
        await db.commit()

    async with db_session() as db:
        await set_bypass_rls(db)
        *_, shared = await _fetch(
            db, [(org_a, user1), (org_a, user2), (org_b, user3)],
            int(DAY_START.timestamp() * 1000), int((DAY_START + timedelta(days=1)).timestamp() * 1000), DAY,
        )
    shared_by = {(str(r.org_id), str(r.user_id)): int(r.n) for r in shared}
    assert shared_by == {(org_a, user1): 1, (org_a, user2): 1}
    assert (org_b, user3) not in shared_by
