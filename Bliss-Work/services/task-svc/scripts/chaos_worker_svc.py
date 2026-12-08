"""Generic variant of chaos_worker.py for billing / sticky / integrations (CHAOS_SVC), run INSIDE the toolbox container by
outbox-chaos.py. TEST TOOL — never run against a real database. Uses the service's REAL OutboxPoller and its real migrations; the
database role is the throwaway superuser (the outbox table carries no RLS).
modes: migrate | seed N | worker | stats      env: CHAOS_SVC, DB (DSN), KAFKA"""
import asyncio
import importlib
import json
import os
import signal
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import chaos_dsn_guard  # noqa: E402

# Fail closed BEFORE the app is imported or any mode runs: every DSN in the environment must be the throwaway database.
chaos_dsn_guard.enforce({m: ("DB",) for m in ("migrate", "seed", "worker", "stats")}, sys.argv[1:2])
SVC = os.environ["CHAOS_SVC"]
MODS = {"billing": ("app.outbox_poller", "billing_database_url"), "sticky": ("app.outbox", "sticky_database_url"),
        "integrations": ("app.outbox", "integrations_database_url"), "auth": ("app.events.poller", "auth_database_url")}
POLLER_MOD, DB_ATTR = MODS[SVC]
sys.path.insert(0, f"/src/services/{SVC}-svc")
os.environ.setdefault("AUTH_DATABASE_URL", os.environ["DB"])   # auth-svc builds its engine at import time
from app.config import settings  # noqa: E402

setattr(settings, DB_ATTR, os.environ["DB"])
settings.kafka_brokers = os.environ.get("KAFKA", "kafka:9092")
mode = sys.argv[1]
SQL_STATS = ("SELECT count(*) FILTER (WHERE published_at IS NOT NULL), count(*) FILTER (WHERE published_at IS NULL AND dead_lettered_at IS NULL), "
             "count(*) FILTER (WHERE dead_lettered_at IS NOT NULL), count(*) FILTER (WHERE lease_owner IS NOT NULL AND published_at IS NULL), coalesce(max(publish_attempts),0) FROM outbox")


def _db():
    from app import db
    if hasattr(db, "init_engine"):
        db.init_engine()
    return db, (db.get_engine() if hasattr(db, "get_engine") else db.engine)


async def migrate():
    db, _ = _db()
    await db.run_migrations()
    print("migrated", flush=True)


async def seed(n):
    import uuid
    from sqlalchemy import text
    _, eng = _db()
    async with eng.begin() as c:
        await c.execute(text("SELECT set_config('app.bypass_rls','on',true)"))
        await c.execute(text("DELETE FROM outbox"))
        seqs = {}
        for i in range(n):
            k = f"key{i % 10}"
            seqs[k] = seqs.get(k, -1) + 1
            await c.execute(text("INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES (:id,'tasks',:k,CAST(:p AS jsonb), now() + make_interval(secs => :o))"),
                            {"id": str(uuid.uuid4()), "k": k, "p": json.dumps({"key": k, "seq": seqs[k], "i": i, "n": i}), "o": i * 0.001})
    print("seeded", n, flush=True)


async def stats():
    from sqlalchemy import text
    _, eng = _db()
    async with eng.connect() as c:
        r = (await c.execute(text(SQL_STATS))).one()
    print(json.dumps({"published": r[0], "pending": r[1], "dead": r[2], "leased_unpublished": r[3], "max_attempts": r[4]}), flush=True)


async def worker():
    _db()
    p = importlib.import_module(POLLER_MOD).OutboxPoller()
    await p.start()
    stop = asyncio.Event()

    def _term():
        print(json.dumps({"event": "signal_received", "t": round(time.time(), 2)}), flush=True)
        stop.set()
    for s in (signal.SIGTERM, signal.SIGINT):
        asyncio.get_running_loop().add_signal_handler(s, _term)
    print("worker_started pid", os.getpid(), flush=True)
    await stop.wait()
    await p.stop()
    print(json.dumps({"event": "worker_stopped", "t": round(time.time(), 2)}), flush=True)


asyncio.run({"migrate": migrate, "seed": lambda: seed(int(sys.argv[2])), "worker": worker, "stats": stats}[mode]())
