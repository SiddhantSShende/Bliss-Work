"""SQLAlchemy connection-pool gauges, shared across every Python service.

── What this is for ──────────────────────────────────────────────────────────
Every Python service's engine (see auth-svc/app/db.py and its siblings) was
sized deliberately (pool_size=5, max_overflow=5 — see that file's comment for
the cross-service arithmetic) but nothing exposed how close any replica
actually runs to that ceiling. "FATAL: sorry, too many clients already" is the
failure the sizing exists to prevent, and the sizing note itself says the real
budget is per-replica-set, not per-process — which makes watching the gauges
materially more useful than re-deriving the arithmetic from memory.

── Why gauge callbacks, not a poller or pool-event hooks ────────────────────
`QueuePool.checkedout()` / `.checkedin()` / `.overflow()` are cheap, exact,
O(1) reads of the pool's own counters — there is nothing to poll on a timer or
accumulate via events, so Gauge.set_function registers a callback evaluated at
SCRAPE time and never runs on the hot path. For an async engine the public
pool lives at `engine.sync_engine.pool` (the async engine docs: AsyncEngine
delegates pool management to its underlying sync Engine).

── Why acquisition waiting/timeouts/latency are NOT here ────────────────────
SQLAlchemy's pool `checkout` event fires only on a SUCCESSFUL checkout, after
the wait is already over, and a `pool_timeout` expiry raises
`sqlalchemy.exc.TimeoutError` directly out of `Pool.connect()` with no
public event at all — there is no documented, non-invasive way to see how many
callers are currently queued or how long a checkout waited. Getting at that
would mean monkey-patching private QueuePool internals (`_pool.queue`-style
access), which is exactly the kind of invasive hook the task that added this
module said to avoid. Left uninstrumented for all six Python services; a
timeout still surfaces today as a `TimeoutError` in that service's own error
logs/Sentry.
"""
from __future__ import annotations

from sqlalchemy.ext.asyncio import AsyncEngine
from sqlalchemy.pool import Pool
from prometheus_client import Gauge

# Bounded labels only: `service` is one of a handful of compile-time-known
# service names passed by each caller (same convention as
# shared/outbox_dlq's OUTBOX_DEAD_LETTERED_TOTAL) and `pool` distinguishes a
# service's secondary pool (e.g. a read replica) from its primary. Never pass
# anything request- or caller-derived here.
DB_POOL_CHECKED_OUT = Gauge(
    "db_pool_checked_out",
    "Pooled connections currently checked out (in use) by the application.",
    ["service", "pool"],
)
DB_POOL_IDLE = Gauge(
    "db_pool_idle",
    "Pooled connections open and sitting idle, available for immediate checkout.",
    ["service", "pool"],
)
DB_POOL_MAX_CAPACITY = Gauge(
    "db_pool_max_capacity",
    "Maximum connections this pool can hand out at once (pool_size + max_overflow).",
    ["service", "pool"],
)


def instrument_pool(engine: AsyncEngine, service: str, pool: str = "primary") -> None:
    """Register scrape-time gauges for `engine`'s connection pool.

    Call once per engine, after it is created. Idempotent per (service, pool)
    label pair is NOT guaranteed by prometheus_client (re-registering the same
    labels just overwrites the callback), so call this exactly once per engine
    — each service's db.py creates its engine exactly once (guarded by the
    existing `if _engine is None` / module-level singleton), so this is a
    non-issue in practice.
    """
    sync_pool: Pool = engine.sync_engine.pool
    max_overflow = getattr(sync_pool, "_max_overflow", 0)

    DB_POOL_CHECKED_OUT.labels(service=service, pool=pool).set_function(
        lambda: float(sync_pool.checkedout())
    )
    DB_POOL_IDLE.labels(service=service, pool=pool).set_function(
        lambda: float(sync_pool.checkedin())
    )
    DB_POOL_MAX_CAPACITY.labels(service=service, pool=pool).set_function(
        lambda: float(sync_pool.size() + max_overflow)
    )
