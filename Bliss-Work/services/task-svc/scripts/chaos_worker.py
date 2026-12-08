"""Process run INSIDE the offline toolbox container by outbox-chaos.py. TEST TOOL — never run against a real database.

modes:  migrate | seed N | worker | stats
env:    TASK_DB (app DSN), OWNER_DB (owner DSN, migrate/seed), KAFKA (bootstrap)
"""
import asyncio
import json
import os
import signal
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import chaos_dsn_guard  # noqa: E402

# Fail closed BEFORE the app is imported or any mode runs: every DSN in the environment must be the throwaway database.
chaos_dsn_guard.enforce(
    {"migrate": ("OWNER_DB",), "seed": ("OWNER_DB",), "stats": ("OWNER_DB",), "worker": ("TASK_DB",)}, sys.argv[1:2]
)
sys.path.insert(0, "/src/services/task-svc")
from app.config import settings  # noqa: E402

mode = sys.argv[1]
settings.kafka_brokers = os.environ.get("KAFKA", "kafka:9092")


async def migrate():
    settings.task_database_url = os.environ["OWNER_DB"]
    from app.db import init_engine, get_engine, run_migrations
    from sqlalchemy import text
    init_engine()
    await run_migrations()
    async with get_engine().begin() as c:
        await c.execute(text("DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='task_app') THEN CREATE ROLE task_app LOGIN PASSWORD 'app-pw' NOSUPERUSER NOBYPASSRLS; END IF; END $$"))
        await c.execute(text("GRANT USAGE ON SCHEMA public TO task_app"))
        await c.execute(text("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO task_app"))
    print("migrated", flush=True)


async def seed(n):
    settings.task_database_url = os.environ["OWNER_DB"]
    from app.db import init_engine, get_engine
    from sqlalchemy import text
    import uuid
    init_engine()
    async with get_engine().begin() as c:
        await c.execute(text("DELETE FROM outbox"))
        seqs = {}
        for i in range(n):
            k = f"key{i % 10}"
            seqs[k] = seqs.get(k, -1) + 1
            await c.execute(text("INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES (:id,'tasks',:k,CAST(:p AS jsonb), now() + make_interval(secs => :o))"),
                            {"id": str(uuid.uuid4()), "k": k, "p": json.dumps({"key": k, "seq": seqs[k], "i": i}), "o": i * 0.001})
    print("seeded", n, flush=True)


async def stats_loop(every=2.0):
    from app.db import get_engine
    from sqlalchemy import text
    while True:
        try:
            async with get_engine().connect() as c:
                r = (await c.execute(text("SELECT count(*) FILTER (WHERE published_at IS NOT NULL), count(*) FILTER (WHERE published_at IS NULL AND dead_lettered_at IS NULL), "
                     "count(*) FILTER (WHERE dead_lettered_at IS NOT NULL), count(*) FILTER (WHERE lease_owner IS NOT NULL AND published_at IS NULL), coalesce(max(publish_attempts),0) FROM outbox"))).one()
            print(json.dumps({"t": round(time.time(), 1), "published": r[0], "pending": r[1], "dead": r[2], "leased_unpublished": r[3], "max_attempts": r[4]}), flush=True)
        except Exception as e:  # noqa: BLE001
            print(json.dumps({"t": round(time.time(), 1), "stats_error": type(e).__name__}), flush=True)
        await asyncio.sleep(every)


def _install_ack_loss(batches: int) -> None:
    """Kafka acknowledgement ambiguity, injected at the poller's sender seam (the real AIOKafkaProducer still talks to the real broker).

    For the first `batches` drains the record in the MIDDLE of the batch IS written to the broker, but the caller is told the send failed
    (as if the ack was lost / timed out). Records before it are genuinely acked; records after it are NotAttempted (the real sender's
    contract after a failure). Expected under at-least-once: that row is republished later (a duplicate), nothing is lost, nothing reordered."""
    import app.outbox as ob
    from kafka_lazy_producer import NotAttempted
    state = {"left": batches}
    real = ob.send_batch_stop_on_failure

    async def lossy(producer, records):
        records = list(records)
        if state["left"] <= 0 or len(records) < 3:
            return await real(producer, records)
        state["left"] -= 1
        k = len(records) // 2
        outcomes = await real(producer, records[: k + 1])         # rows 0..k really written and acked by the broker
        if any(o is not None for o in outcomes):
            return outcomes + [NotAttempted("earlier record failed")] * (len(records) - len(outcomes))
        print(json.dumps({"injected": "ack_lost", "row_index": k, "batch": len(records)}), flush=True)
        return outcomes[:k] + [TimeoutError("injected: broker wrote the record but the ack was lost")] + \
            [NotAttempted("earlier record failed: ack lost")] * (len(records) - k - 1)

    ob.send_batch_stop_on_failure = lossy


async def _pool_hog(hold_s: float, delay_s: float) -> None:
    """IN-PROCESS connection-pool exhaustion: check out EVERY connection the worker's engine will hand out (pool_size + max_overflow) and
    hold them, as a pile of slow request handlers sharing the engine would. The poller then queues on pool_timeout (30 s)."""
    from app.db import get_engine
    await asyncio.sleep(delay_s)
    eng = get_engine()
    held = []
    cap = eng.pool.size() + eng.pool._max_overflow
    t0 = time.time()
    while len(held) < cap:
        try:
            held.append(await eng.connect())      # waits for the poller to hand connections back; greedy
        except Exception:  # noqa: BLE001 — the pool's own 30 s checkout timeout: keep what we hold and keep trying
            await asyncio.sleep(0.05)
    print(json.dumps({"injected": "pool_exhausted", "held": len(held), "cap": cap, "after_s": round(time.time() - t0, 2)}), flush=True)
    await asyncio.sleep(hold_s)
    for c in held:
        await c.close()
    print(json.dumps({"injected": "pool_released", "t": round(time.time(), 1)}), flush=True)


async def worker():
    settings.task_database_url = os.environ["TASK_DB"]
    from app.db import init_engine
    from app.outbox import OutboxPoller
    init_engine()
    if int(os.environ.get("CHAOS_ACK_LOSS_BATCHES", "0")):
        _install_ack_loss(int(os.environ["CHAOS_ACK_LOSS_BATCHES"]))
    p = OutboxPoller()
    await p.start()
    stop = asyncio.Event()

    def _term():
        print(json.dumps({"event": "signal_received", "t": round(time.time(), 2)}), flush=True)
        stop.set()
    for s in (signal.SIGTERM, signal.SIGINT):
        asyncio.get_running_loop().add_signal_handler(s, _term)
    hog = None
    if float(os.environ.get("CHAOS_POOL_HOG_S", "0")):
        hog = asyncio.create_task(_pool_hog(float(os.environ["CHAOS_POOL_HOG_S"]), float(os.environ.get("CHAOS_POOL_HOG_DELAY", "1.5"))))
    print("worker_started pid", os.getpid(), flush=True)
    await stop.wait()
    if hog and not hog.done():
        hog.cancel()
    await p.stop()
    print(json.dumps({"event": "worker_stopped", "t": round(time.time(), 2)}), flush=True)


async def stats():
    settings.task_database_url = os.environ["OWNER_DB"]
    from app.db import init_engine
    init_engine()
    await asyncio.wait_for(stats_loop(0.1), timeout=0.5) if False else None
    from app.db import get_engine
    from sqlalchemy import text
    async with get_engine().connect() as c:
        r = (await c.execute(text("SELECT count(*) FILTER (WHERE published_at IS NOT NULL), count(*) FILTER (WHERE published_at IS NULL AND dead_lettered_at IS NULL), "
             "count(*) FILTER (WHERE dead_lettered_at IS NOT NULL), count(*) FILTER (WHERE lease_owner IS NOT NULL AND published_at IS NULL), coalesce(max(publish_attempts),0) FROM outbox"))).one()
    print(json.dumps({"published": r[0], "pending": r[1], "dead": r[2], "leased_unpublished": r[3], "max_attempts": r[4]}), flush=True)


asyncio.run({"migrate": migrate, "seed": lambda: seed(int(sys.argv[2])), "worker": worker, "stats": stats}[mode]())
