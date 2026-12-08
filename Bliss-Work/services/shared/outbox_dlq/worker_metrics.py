"""Worker runtime metrics: worker_queue_depth, worker_cpu_seconds, worker_rss_bytes.

Definitions (kept identical in the Go and Rust implementations — see
docs/OBSERVABILITY-ALERTS.md (Worker metrics section)):

  worker_queue_depth{service,worker,runtime}  gauge
      Items waiting for a worker: the last value the worker reported. The
      outbox workers report a BOUNDED count (capped, see PendingDepthSampler) of
      rows with published_at IS NULL AND dead_lettered_at IS NULL, sampled at
      most once per `min_interval` — it includes rows that are leased by an
      in-flight publish (they are still unpublished) and excludes published and
      dead-lettered rows. A worker that has never reported emits no series.
      Saturates at `cap`: a value equal to the cap means "at least cap".

  worker_cpu_seconds_total{service,worker="process",runtime}  counter (seconds)
      Cumulative user+system CPU time of the PROCESS (all threads), from
      time.process_time(). Process-level accounting: one series per process, not
      per worker, so two workers in one process are not double counted.

  worker_rss_bytes{service,worker="process",runtime}  gauge (bytes)
      Resident set size of the PROCESS from /proc/self/statm. Linux only: on
      other platforms the series is omitted (peak RSS from getrusage is a
      different quantity and is deliberately NOT substituted).

CPU and RSS are computed when Prometheus scrapes (a custom collector), so there
is no polling thread, no timer, and no work on the event loop between scrapes.
Labels are bounded: service and worker are fixed strings chosen in code.
The counter family is `worker_cpu_seconds`; its sample is `worker_cpu_seconds_total`
(the Prometheus convention). The Go and Rust implementations expose the same
sample name, so one PromQL expression works across all three runtimes.
"""
from __future__ import annotations

import os
import threading
import time
import weakref
from typing import Awaitable, Callable, Iterable

from prometheus_client import REGISTRY
from prometheus_client.core import CounterMetricFamily, GaugeMetricFamily, Metric  # noqa: F401

RUNTIME = "python"
QUEUE_DEPTH = "worker_queue_depth"
CPU_SECONDS = "worker_cpu_seconds"
RSS_BYTES = "worker_rss_bytes"

_PAGE_SIZE = os.sysconf("SC_PAGE_SIZE") if hasattr(os, "sysconf") else 4096


def read_rss_bytes(statm_path: str = "/proc/self/statm") -> int | None:
    """Resident set size in bytes, or None when /proc is unavailable."""
    try:
        with open(statm_path) as f:
            return int(f.read().split()[1]) * _PAGE_SIZE
    except (OSError, ValueError, IndexError):
        return None


def read_cpu_seconds() -> float:
    """Cumulative user+system CPU seconds of this process (all threads)."""
    return time.process_time()


class QueueDepth:
    """A thread-safe depth value owned by one worker."""

    __slots__ = ("service", "worker", "_value", "_lock")

    def __init__(self, service: str, worker: str) -> None:
        self.service = service
        self.worker = worker
        self._value: int | None = None
        self._lock = threading.Lock()

    def set(self, depth: int) -> None:
        with self._lock:
            self._value = max(0, int(depth))

    def get(self) -> int | None:
        with self._lock:
            return self._value


class _WorkerCollector:
    def __init__(self, service: str, cpu: Callable[[], float], rss: Callable[[], int | None]) -> None:
        self.service = service
        self._cpu = cpu
        self._rss = rss
        self._depths: dict[tuple[str, str], QueueDepth] = {}
        self._lock = threading.Lock()

    def queue(self, worker: str) -> QueueDepth:
        with self._lock:
            key = (self.service, worker)
            if key not in self._depths:
                self._depths[key] = QueueDepth(self.service, worker)
            return self._depths[key]

    def describe(self) -> Iterable[Metric]:
        return []

    def collect(self) -> Iterable[Metric]:
        depth = GaugeMetricFamily(
            QUEUE_DEPTH,
            "Items waiting for a worker (bounded, last value reported by the worker).",
            labels=["service", "worker", "runtime"],
        )
        with self._lock:
            queues = list(self._depths.values())
        for q in queues:
            v = q.get()
            if v is not None:
                depth.add_metric([q.service, q.worker, RUNTIME], v)
        yield depth

        cpu = CounterMetricFamily(
            CPU_SECONDS,
            "Cumulative user+system CPU seconds of the worker process.",
            labels=["service", "worker", "runtime"],
        )
        cpu.add_metric([self.service, "process", RUNTIME], self._cpu())
        yield cpu

        rss_value = self._rss()
        rss = GaugeMetricFamily(
            RSS_BYTES, "Resident set size of the worker process in bytes.", labels=["service", "worker", "runtime"]
        )
        if rss_value is not None:
            rss.add_metric([self.service, "process", RUNTIME], rss_value)
        yield rss


# registry -> {service -> collector}; weak so a discarded registry (tests) never leaks a stale entry
_collectors: "weakref.WeakKeyDictionary" = weakref.WeakKeyDictionary()
_install_lock = threading.Lock()


def install(
    service: str,
    *,
    registry=REGISTRY,
    cpu: Callable[[], float] = read_cpu_seconds,
    rss: Callable[[], int | None] = read_rss_bytes,
) -> _WorkerCollector:
    """Register the collector for `service` once per (registry, service); idempotent."""
    with _install_lock:
        per_registry = _collectors.setdefault(registry, {})
        existing = per_registry.get(service)
        if existing is not None:
            return existing
        collector = _WorkerCollector(service, cpu, rss)
        registry.register(collector)
        per_registry[service] = collector
        return collector


def queue_depth(service: str, worker: str, *, registry=REGISTRY) -> QueueDepth:
    """The depth handle for one worker (installs the collector if needed)."""
    return install(service, registry=registry).queue(worker)


# ── bounded pending-count for the outbox workers ─────────────────────────────
# The predicate is the claimable index's (published_at IS NULL AND
# dead_lettered_at IS NULL). LIMIT inside the subquery stops the scan after
# `cap` rows, so the cost is bounded by the cap, never the table size.
PENDING_SQL = (
    "SELECT count(*) FROM (SELECT 1 FROM outbox "
    "WHERE published_at IS NULL AND dead_lettered_at IS NULL LIMIT :cap) AS pending"
)


async def count_pending(conn, cap: int) -> int:
    """Bounded outbox backlog on an open SQLAlchemy async connection/session."""
    from sqlalchemy import text  # local: keeps the module importable without sqlalchemy for tests

    return int((await conn.execute(text(PENDING_SQL), {"cap": cap})).scalar_one())


class PendingDepthSampler:
    """Samples the outbox backlog at most once per `min_interval` seconds."""

    def __init__(
        self,
        service: str,
        worker: str = "outbox",
        *,
        cap: int = 10_000,
        min_interval: float = 5.0,
        clock: Callable[[], float] = time.monotonic,
        registry=REGISTRY,
    ) -> None:
        self.depth = queue_depth(service, worker, registry=registry)
        self.cap = cap
        self.min_interval = min_interval
        self._clock = clock
        self._last: float | None = None

    def due(self) -> bool:
        return self._last is None or (self._clock() - self._last) >= self.min_interval

    async def maybe_sample(self, count_pending: Callable[[int], Awaitable[int]]) -> None:
        """Run `count_pending(cap)` if due. Never raises: metrics must not break a worker."""
        if not self.due():
            return
        self._last = self._clock()
        try:
            self.depth.set(await count_pending(self.cap))
        except Exception:  # noqa: BLE001 - a failed sample keeps the previous value
            return
