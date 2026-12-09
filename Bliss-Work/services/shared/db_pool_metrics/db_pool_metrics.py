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

── Acquisition duration (Phase 5.6) ─────────────────────────────────────────
The note above (from when this module was first added) still holds for the
PUBLIC event API: `checkout` fires only after a successful wait, and a
`pool_timeout` expiry raises `TimeoutError` straight out of `Pool.connect()`
with no public "wait started" event either side of it.

`instrument_pool_acquire_duration` below closes this gap a different way:
it wraps the pool's own `_do_get()` — the single synchronous entry point
EVERY checkout (reused-idle, newly-opened, or overflow) actually goes
through, called from the async adapter via greenlet either way. This is a
leading-underscore method, not a private internals poke of the kind the
note above warns against (no `_pool.queue`, no reaching into asyncio/greenlet
machinery) — it is the same technique OpenTelemetry's own SQLAlchemy
instrumentor and comparable APM integrations use for exactly this gap,
because there is, as above, no public alternative. The wrapper calls through
to the original `_do_get` unconditionally and returns/raises exactly what it
would have — no transaction, checkout, or retry/timeout behavior changes;
only a timer is added around it. One edge case: `_do_get` recurses into
itself for the "overflow full, non-blocking retry" path (see
`QueuePool._do_get`'s own source) — each recursive call re-enters the
wrapper too, so that one rare transient-capacity case can record more than
one histogram observation for a single logical acquire. Documented, not
engineered around: it only affects that narrow path, and overcounting a
retry loop as multiple samples is not a correctness problem for a latency
histogram, only a minor double-count risk in that one case.
"""
from __future__ import annotations

import asyncio
import os
import time

from sqlalchemy import exc
from sqlalchemy.ext.asyncio import AsyncEngine
from sqlalchemy.pool import Pool
from prometheus_client import Counter, Gauge, Histogram

# Bounded labels only: `service` is one of a handful of compile-time-known
# service names passed by each caller (same convention as
# shared/outbox_dlq's OUTBOX_DEAD_LETTERED_TOTAL) and `pool` distinguishes a
# service's secondary pool (e.g. a read replica) from its primary. Never pass
# anything request- or caller-derived here.
DB_POOL_CHECKED_OUT = Gauge(
    "db_pool_checked_out",
    "Pooled connections currently checked out (in use) by the application.",
    ["service", "pool"],
    multiprocess_mode="livesum",
)
DB_POOL_IDLE = Gauge(
    "db_pool_idle",
    "Pooled connections open and sitting idle, available for immediate checkout.",
    ["service", "pool"],
    multiprocess_mode="livesum",
)
DB_POOL_MAX_CAPACITY = Gauge(
    "db_pool_max_capacity",
    "Maximum connections this pool can hand out at once (pool_size + max_overflow).",
    ["service", "pool"],
    multiprocess_mode="livesum",
)
DB_POOL_ACQUIRE_DURATION = Histogram(
    "db_pool_acquire_duration_seconds",
    "Time spent in one checkout attempt (Pool._do_get): a cache hit against an "
    "idle connection, opening a new one, or waiting for capacity — whichever "
    "actually happened. Boundary: the same single call every checkout (reused, "
    "new, or overflow) goes through, start to return/raise.",
    ["service", "pool"],
    # Narrower low buckets than DefBuckets: a reused idle connection is
    # expected to resolve in microseconds, and distinguishing that from a
    # multi-millisecond new-connection open or a real wait is the entire
    # point of this histogram.
    buckets=(.0001, .00025, .0005, .001, .0025, .005, .01, .025, .05, .1, .25, .5, 1, 2.5, 5, 10, 30),
)
DB_POOL_ACQUIRE_TIMEOUTS = Counter(
    "db_pool_acquire_timeouts_total",
    "Checkout attempts that exhausted pool_size + max_overflow and timed out "
    "(sqlalchemy.exc.TimeoutError) rather than ever acquiring a connection.",
    ["service", "pool"],
)


# Multi-process serving (PROMETHEUS_MULTIPROC_DIR set, see each service's app/multiproc.py): a scrape-time
# callback is never seen by the file-based collector, so the gauges are written periodically instead
# (`run_pool_sampler`) and merged across workers with livesum (the container's total).
_SAMPLED: list[tuple[str, str, Pool, int]] = []


def _multiprocess() -> bool:
    return bool(os.environ.get("PROMETHEUS_MULTIPROC_DIR"))


def sample_pools() -> None:
    """Write the current pool counters to the (multiprocess) gauges. O(1) per pool."""
    for service, pool, sync_pool, max_overflow in _SAMPLED:
        DB_POOL_CHECKED_OUT.labels(service=service, pool=pool).set(float(sync_pool.checkedout()))
        DB_POOL_IDLE.labels(service=service, pool=pool).set(float(sync_pool.checkedin()))
        DB_POOL_MAX_CAPACITY.labels(service=service, pool=pool).set(float(sync_pool.size() + max_overflow))


async def run_pool_sampler(stop: asyncio.Event, interval: float = 5.0) -> None:
    """Keep the pool gauges fresh in multiprocess mode (never started single-process)."""
    while not stop.is_set():
        try:
            sample_pools()
        except Exception:  # noqa: BLE001 - metrics must never take a worker down
            pass
        try:
            await asyncio.wait_for(stop.wait(), interval)
        except asyncio.TimeoutError:
            pass


def instrument_pool(engine: AsyncEngine, service: str, pool: str = "primary") -> None:
    """Register scrape-time gauges for `engine`'s connection pool.

    Call once per engine, after it is created. Idempotent per (service, pool)
    label pair is NOT guaranteed by prometheus_client (re-registering the same
    labels just overwrites the callback), so call this exactly once per engine
    — each service's db.py creates its engine exactly once (guarded by the
    existing `if _engine is None` / module-level singleton), so this is a
    non-issue in practice.

    In multiprocess mode the values are written by `run_pool_sampler` instead
    (callbacks are invisible to the file-based collector).
    """
    sync_pool: Pool = engine.sync_engine.pool
    max_overflow = getattr(sync_pool, "_max_overflow", 0)

    if _multiprocess():
        _SAMPLED[:] = [s for s in _SAMPLED if (s[0], s[1]) != (service, pool)]
        _SAMPLED.append((service, pool, sync_pool, max_overflow))
        sample_pools()
        return

    DB_POOL_CHECKED_OUT.labels(service=service, pool=pool).set_function(
        lambda: float(sync_pool.checkedout())
    )
    DB_POOL_IDLE.labels(service=service, pool=pool).set_function(
        lambda: float(sync_pool.checkedin())
    )
    DB_POOL_MAX_CAPACITY.labels(service=service, pool=pool).set_function(
        lambda: float(sync_pool.size() + max_overflow)
    )


def instrument_pool_acquire_duration(engine: AsyncEngine, service: str, pool: str = "primary") -> None:
    """Wrap `engine`'s pool so every checkout attempt records its own
    duration — see this module's docstring for why `_do_get` (not a public
    event) is the hook, and its one documented edge case (recursive retries
    under transient overflow pressure each recording their own sample).

    Call once per engine, same as `instrument_pool` (and typically right
    next to it) — wrapping `_do_get` twice would time the already-wrapped
    call, double-counting every acquire. `engine`/`AsyncEngine` itself can't
    be monkeypatched this way (it's `__slots__`-based and `connect`/`begin`
    are read-only instance attributes); the underlying `Pool` object is not,
    which is why this reaches one level down to `engine.sync_engine.pool`
    exactly as `instrument_pool` already does.

    Never raises on its own and never changes what `_do_get` returns or
    raises — a metrics-recording failure must not be able to break a real
    checkout, so the timing/observe calls are the only new code in the
    wrapped path, with no new error handling that could swallow or alter
    the original outcome.
    """
    sync_pool: Pool = engine.sync_engine.pool
    duration = DB_POOL_ACQUIRE_DURATION.labels(service=service, pool=pool)
    timeouts = DB_POOL_ACQUIRE_TIMEOUTS.labels(service=service, pool=pool)
    original_do_get = sync_pool._do_get

    def _timed_do_get():
        start = time.monotonic()
        try:
            return original_do_get()
        except exc.TimeoutError:
            timeouts.inc()
            raise
        finally:
            duration.observe(time.monotonic() - start)

    sync_pool._do_get = _timed_do_get
