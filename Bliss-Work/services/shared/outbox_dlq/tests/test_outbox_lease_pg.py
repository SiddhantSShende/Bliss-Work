"""Outbox lease/fencing failure injection against REAL PostgreSQL (OUTBOX_PG_DSN; skipped otherwise).

Models the worker-failure matrix at the SQL layer, with two independent connections as two workers:
  A claims -> A dies (never completes) -> lease expires -> B reclaims -> A's late completion is fenced out.
These are at-least-once semantics: a row published by a worker that died before completing is re-published.
"""
from __future__ import annotations

import os
import uuid

import pytest

DSN = os.environ.get("OUTBOX_PG_DSN")
pytestmark = pytest.mark.skipif(not DSN, reason="OUTBOX_PG_DSN not set")

import outbox_dlq as dlq  # noqa: E402

DDL = [
    """CREATE TABLE outbox (id uuid PRIMARY KEY, topic text NOT NULL, kafka_key text NOT NULL, payload jsonb NOT NULL,
       created_at timestamptz NOT NULL DEFAULT now(), published_at timestamptz, lease_owner text, lease_until timestamptz,
       publish_attempts int NOT NULL DEFAULT 0, publish_error text, dead_lettered_at timestamptz)""",
]


@pytest.fixture
async def workers():
    from sqlalchemy import text
    from sqlalchemy.ext.asyncio import create_async_engine

    eng = create_async_engine(DSN)
    schema = f"lease_{uuid.uuid4().hex[:8]}"
    a, b, admin = await eng.connect(), await eng.connect(), await eng.connect()
    for c in (a, b, admin):
        await c.execute(text(f"CREATE SCHEMA IF NOT EXISTS {schema}")) if c is admin else None
    await admin.commit()
    for c in (a, b, admin):
        await c.execute(text(f"SET search_path TO {schema}"))
        await c.commit()
    for ddl in DDL:
        await admin.execute(text(ddl))
    await admin.commit()
    yield a, b, admin
    for c in (a, b, admin):
        await c.rollback()
    await admin.execute(text(f"DROP SCHEMA {schema} CASCADE"))
    await admin.commit()
    for c in (a, b, admin):
        await c.close()
    await eng.dispose()


async def _seed(admin, n):
    from sqlalchemy import text

    ids = [str(uuid.uuid4()) for _ in range(n)]
    for i in ids:
        await admin.execute(text("INSERT INTO outbox (id, topic, kafka_key, payload) VALUES (:i,'t','k','{}'::jsonb)"), {"i": i})
    await admin.commit()
    return ids


async def _row(admin, i):
    from sqlalchemy import text

    await admin.rollback()
    return (await admin.execute(text("SELECT published_at, lease_owner, lease_until, publish_attempts, dead_lettered_at "
                                     "FROM outbox WHERE id=:i"), {"i": i})).one()


async def _expire(admin, ids):
    from sqlalchemy import text

    await admin.execute(text("UPDATE outbox SET lease_until = now() - interval '1 second' WHERE id = ANY(:ids)"), {"ids": ids})
    await admin.commit()


async def test_second_worker_cannot_claim_leased_rows(workers):
    a, b, admin = workers
    ids = await _seed(admin, 3)
    owner_a, rows_a = await dlq.claim_rows(a, 10); await a.commit()
    owner_b, rows_b = await dlq.claim_rows(b, 10); await b.commit()
    assert len(rows_a) == 3 and rows_b == []          # duplicate worker ownership attempt gets nothing
    assert owner_a != owner_b


async def test_worker_death_after_lease_then_expiry_reclaim_and_stale_completion_is_fenced(workers):
    a, b, admin = workers
    ids = await _seed(admin, 2)
    owner_a, rows_a = await dlq.claim_rows(a, 10); await a.commit()     # A leases, then "dies" (no completion)
    await _expire(admin, ids)                                            # lease expiry
    owner_b, rows_b = await dlq.claim_rows(b, 10); await b.commit()
    assert {str(r.id) for r in rows_b} == set(ids)                       # expired lease reclaimed, same event ids
    # A comes back from the dead and tries to finish: fenced out, nothing published by A's token
    assert await dlq.complete_rows(a, ids, owner_a) == 0; await a.commit()
    assert (await _row(admin, ids[0])).published_at is None
    assert await dlq.complete_rows(b, ids, owner_b) == 2; await b.commit()
    r = await _row(admin, ids[0])
    assert r.published_at is not None and r.lease_owner is None


async def test_death_after_publish_before_completion_republishes_at_least_once_with_same_identity(workers):
    """Worker A publishes to Kafka, dies before complete_rows -> the row is still unpublished, so it is re-claimed and
    re-published: a DUPLICATE with the SAME row id (the event identity consumers dedupe on). At-least-once, not exactly-once."""
    a, b, admin = workers
    (eid,) = await _seed(admin, 1)
    _, rows_a = await dlq.claim_rows(a, 1); await a.commit()
    published_by_a = [str(r.id) for r in rows_a]            # "Kafka publish" happened; process dies here
    await _expire(admin, [eid])
    owner_b, rows_b = await dlq.claim_rows(b, 1); await b.commit()
    published_by_b = [str(r.id) for r in rows_b]
    assert published_by_a == published_by_b == [eid]        # same identity published twice
    assert await dlq.complete_rows(b, [eid], owner_b) == 1; await b.commit()


async def test_unexpired_lease_is_not_stolen(workers):
    a, b, admin = workers
    ids = await _seed(admin, 1)
    _, _ = await dlq.claim_rows(a, 10); await a.commit()
    _, rows_b = await dlq.claim_rows(b, 10); await b.commit()
    assert rows_b == []


async def test_release_failure_is_fenced_counted_and_clears_only_the_owners_lease(workers):
    a, b, admin = workers
    (eid,) = await _seed(admin, 1)
    owner_a, _ = await dlq.claim_rows(a, 1); await a.commit()
    await _expire(admin, [eid])
    owner_b, _ = await dlq.claim_rows(b, 1); await b.commit()
    await dlq.release_failed_rows(a, [eid], owner_a, RuntimeError("late"), service="t"); await a.commit()   # stale: no effect
    r = await _row(admin, eid)
    assert r.publish_attempts == 0 and r.lease_owner == owner_b
    await dlq.release_failed_rows(b, [eid], owner_b, RuntimeError("broker down"), service="t"); await b.commit()
    r = await _row(admin, eid)
    assert r.publish_attempts == 1 and r.lease_owner is None and r.published_at is None   # retried later, not lost


async def test_poison_row_is_dead_lettered_after_max_attempts_and_never_claimed_again(workers):
    from sqlalchemy import text

    a, b, admin = workers
    (eid,) = await _seed(admin, 1)
    await admin.execute(text("UPDATE outbox SET publish_attempts = :n WHERE id = :i"), {"n": dlq.MAX_PUBLISH_ATTEMPTS - 1, "i": eid})
    await admin.commit()
    owner, _ = await dlq.claim_rows(a, 1); await a.commit()
    assert await dlq.release_failed_rows(a, [eid], owner, RuntimeError("poison"), service="t") == 1; await a.commit()
    assert (await _row(admin, eid)).dead_lettered_at is not None
    _, rows = await dlq.claim_rows(b, 10); await b.commit()
    assert rows == []                                        # quarantined, not retried forever
    assert (await _row(admin, eid)).published_at is None     # kept for inspection, never deleted


async def test_concurrent_claims_never_overlap_under_skip_locked(workers):
    import asyncio

    a, b, admin = workers
    ids = await _seed(admin, 40)
    (oa, ra), (ob, rb) = await asyncio.gather(dlq.claim_rows(a, 25), dlq.claim_rows(b, 25))
    await a.commit(); await b.commit()
    sa, sb = {str(r.id) for r in ra}, {str(r.id) for r in rb}
    assert sa.isdisjoint(sb) and len(sa | sb) == 40


async def test_failure_releases_the_unattempted_rows_of_the_same_claim_immediately_without_charging_them(workers):
    """Regression: a failed row used to leave every other row of its batch leased for LEASE_SECONDS (30 s stall)."""
    a, b, admin = workers
    ids = await _seed(admin, 3)
    owner_a, rows = await dlq.claim_rows(a, 10); await a.commit()
    failed = str(rows[0].id)
    await dlq.release_failed_rows(a, [failed], owner_a, RuntimeError("poison"), service="t"); await a.commit()
    owner_b, rows_b = await dlq.claim_rows(b, 10); await b.commit()
    assert len(rows_b) == 3                                   # all three claimable at once: nothing is stuck behind the failure
    for i in ids:
        r = await _row(admin, i)
        assert r.publish_attempts == (1 if i == failed else 0)  # only the failing row is charged


async def test_release_never_touches_another_workers_leases(workers):
    a, b, admin = workers
    await _seed(admin, 4)
    owner_a, rows_a = await dlq.claim_rows(a, 2); await a.commit()
    owner_b, rows_b = await dlq.claim_rows(b, 2); await b.commit()
    await dlq.release_failed_rows(a, [str(rows_a[0].id)], owner_a, RuntimeError("x"), service="t"); await a.commit()
    for r in rows_b:
        assert (await _row(admin, str(r.id))).lease_owner == owner_b


async def _seed_keyed(admin, spec):
    """spec: list of (key, seq) in creation order. Returns {(key, seq): id}."""
    from sqlalchemy import text

    out = {}
    for n, (k, seq) in enumerate(spec):
        i = str(uuid.uuid4()); out[(k, seq)] = i
        await admin.execute(text("INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES (:i,'t',:k,CAST(:p AS jsonb), now() + make_interval(secs => :o))"),
                            {"i": i, "k": k, "p": f'{{"seq": {seq}}}', "o": n * 0.001})
    await admin.commit()
    return out


async def test_a_crashed_workers_live_lease_holds_back_only_its_own_key_so_nothing_overtakes_it(workers):
    """Found by the live chaos run: after SIGKILL the survivor claimed the dead worker's LATER rows (the dead worker's
    rows were still leased), publishing newer rows of a key before its older ones. Per-key order must survive a crash."""
    a, b, admin = workers
    ids = await _seed_keyed(admin, [("x", 0), ("y", 0), ("x", 1), ("y", 1), ("x", 2)])
    owner_a, rows_a = await dlq.claim_rows(a, 2); await a.commit()        # A leases (x,0),(y,0) then is killed
    assert {str(r.id) for r in rows_a} == {ids[("x", 0)], ids[("y", 0)]}
    owner_b, rows_b = await dlq.claim_rows(b, 10); await b.commit()
    assert rows_b == [], "x and y both have a live foreign lease on an older row: nothing newer of either may be claimed"
    # a third key is unaffected
    z = await _seed_keyed(admin, [("z", 0)])
    _, rows_z = await dlq.claim_rows(b, 10); await b.commit()
    assert {str(r.id) for r in rows_z} == {z[("z", 0)]}
    # after expiry the older rows come first, in order
    await _expire(admin, list(ids.values()))
    _, rows_after = await dlq.claim_rows(b, 10); await b.commit()
    got = [(r.kafka_key, r.payload["seq"] if isinstance(r.payload, dict) else __import__("json").loads(r.payload)["seq"]) for r in rows_after]
    assert got == [("x", 0), ("y", 0), ("x", 1), ("y", 1), ("x", 2)]


async def test_claim_stays_fast_with_a_large_pending_backlog_and_many_live_leases(workers):
    import time
    from sqlalchemy import text

    a, b, admin = workers
    await admin.execute(text("INSERT INTO outbox (id, topic, kafka_key, payload, created_at) SELECT gen_random_uuid(),'t','k'||(g%500),'{}'::jsonb, now() + make_interval(secs => g*0.0001) FROM generate_series(1,20000) g"))
    await admin.commit()
    await dlq.claim_rows(a, 100); await a.commit()                        # 100 live leases outstanding
    t = time.perf_counter()
    await dlq.claim_rows(b, 100); await b.commit()
    assert time.perf_counter() - t < 1.0, "per-key predicate must not make claims quadratic"


async def test_release_claim_hands_rows_back_immediately_without_charging_an_attempt(workers):
    a, b, admin = workers
    ids = await _seed(admin, 3)
    owner_a, rows_a = await dlq.claim_rows(a, 10); await a.commit()
    assert len(rows_a) == 3
    # a stranger's token releases nothing (fenced by the owner token)
    assert await dlq.release_claim(b, "someone-else") == 0; await b.commit()
    assert (await _row(admin, ids[0])).lease_owner == owner_a
    # cancellation/shutdown path: release by the real owner
    assert await dlq.release_claim(a, owner_a) == 3; await a.commit()
    r = await _row(admin, ids[0])
    assert r.lease_owner is None and r.lease_until is None and r.publish_attempts == 0 and r.published_at is None
    owner_b, rows_b = await dlq.claim_rows(b, 10); await b.commit()   # the replacement does NOT wait for lease expiry
    assert {str(x.id) for x in rows_b} == set(ids)
    # a published row is never "released" back into the queue
    assert await dlq.complete_rows(b, ids, owner_b) == 3; await b.commit()
    assert await dlq.release_claim(b, owner_b) == 0; await b.commit()


def _factory(conn):
    import contextlib

    @contextlib.asynccontextmanager
    async def _f():
        yield conn

    return _f


async def test_lease_renewal_extends_a_live_claim_and_stops_when_it_ends(workers):
    import asyncio

    from sqlalchemy import text

    a, b, admin = workers
    ids = await _seed(admin, 3)
    owner_a, rows_a = await dlq.claim_rows(a, 10); await a.commit()
    await admin.execute(text("UPDATE outbox SET lease_until = now() + interval '2 seconds' WHERE id = ANY(:ids)"), {"ids": ids}); await admin.commit()
    task = dlq.start_lease_renewal(_factory(a), owner_a, interval=0.2)
    await asyncio.sleep(0.8)
    r = await _row(admin, ids[0])
    assert r.lease_owner == owner_a and r.publish_attempts == 0 and r.published_at is None
    left = (await admin.execute(text("SELECT extract(epoch FROM (lease_until - now())) FROM outbox WHERE id=:i"), {"i": ids[0]})).scalar()
    assert left > 20, f"lease was not renewed (only {left:.1f}s left)"
    # the batch is acknowledged and completed -> nothing left to renew -> the task ends by itself
    task.cancel()
    await asyncio.gather(task, return_exceptions=True)
    assert await dlq.complete_rows(a, ids, owner_a) == 3; await a.commit()


async def test_a_stale_worker_cannot_renew_a_lease_it_lost_and_the_renewal_stops(workers):
    import asyncio

    a, b, admin = workers
    ids = await _seed(admin, 2)
    owner_a, _ = await dlq.claim_rows(a, 10); await a.commit()
    await _expire(admin, ids)                                       # A stalls (e.g. frozen host); its lease expires
    owner_b, rows_b = await dlq.claim_rows(b, 10); await b.commit() # B reclaims
    assert len(rows_b) == 2
    task = dlq.start_lease_renewal(_factory(a), owner_a, interval=0.1)
    await asyncio.wait_for(task, timeout=3)                         # renewal sees 0 rows (fenced) and ends on its own
    r = await _row(admin, ids[0])
    assert r.lease_owner == owner_b                                 # B's ownership untouched
    assert await dlq.renew_lease(a, owner_a) == 0; await a.commit()
    assert await dlq.complete_rows(a, ids, owner_a) == 0; await a.commit()   # and A's late completion is still fenced
    assert await dlq.complete_rows(b, ids, owner_b) == 2; await b.commit()
