"""Unit tests for worker_metrics (isolated CollectorRegistry per test, no real DB)."""

from __future__ import annotations

import asyncio
import threading
import time

import pytest
from prometheus_client import CollectorRegistry, generate_latest

import worker_metrics as wm


def _fresh(service="svc", **kw):
    reg = CollectorRegistry()
    return reg, wm.install(service, registry=reg, **kw)


def _sample(reg, name, **labels):
    return reg.get_sample_value(name, labels)


def test_registers_three_metrics_with_documented_types_and_bounded_labels():
    reg, col = _fresh(cpu=lambda: 1.5, rss=lambda: 4096)
    col.queue("outbox").set(3)
    text = generate_latest(reg).decode()
    assert "# TYPE worker_queue_depth gauge" in text
    assert "# TYPE worker_cpu_seconds_total counter" in text
    assert "# TYPE worker_rss_bytes gauge" in text
    # family worker_cpu_seconds, sample worker_cpu_seconds_total; only the three bounded labels
    assert 'worker_cpu_seconds_total{runtime="python",service="svc",worker="process"} 1.5' in text
    assert 'worker_rss_bytes{runtime="python",service="svc",worker="process"} 4096.0' in text
    assert 'worker_queue_depth{runtime="python",service="svc",worker="outbox"} 3.0' in text


def test_queue_depth_rises_falls_and_returns_to_zero():
    reg, col = _fresh()
    q = col.queue("outbox")
    labels = dict(service="svc", worker="outbox", runtime="python")
    assert _sample(reg, "worker_queue_depth", **labels) is None  # never reported => no series
    for v in (5, 9, 2, 0):
        q.set(v)
        assert _sample(reg, "worker_queue_depth", **labels) == v
    q.set(-4)  # never negative
    assert _sample(reg, "worker_queue_depth", **labels) == 0


def test_install_is_idempotent_and_does_not_double_register():
    reg = CollectorRegistry()
    a = wm.install("svc", registry=reg)
    b = wm.install("svc", registry=reg)  # a second registration would raise ValueError
    assert a is b
    assert a.queue("outbox") is a.queue("outbox")


def test_cpu_counter_is_monotonic_and_reflects_real_cpu_not_wall_clock():
    reg, _ = _fresh(cpu=wm.read_cpu_seconds)
    labels = dict(service="svc", worker="process", runtime="python")
    a = _sample(reg, "worker_cpu_seconds_total", **labels)
    time.sleep(0.2)  # wall time passes, CPU time must not (idle sleep)
    b = _sample(reg, "worker_cpu_seconds_total", **labels)
    assert b >= a
    assert b - a < 0.1
    end = time.process_time() + 0.15
    while time.process_time() < end:  # burn CPU
        pass
    c = _sample(reg, "worker_cpu_seconds_total", **labels)
    assert c - b >= 0.1


def test_rss_is_real_on_linux_and_omitted_when_unsupported():
    rss = wm.read_rss_bytes()
    if rss is not None:
        assert rss > 1_000_000  # a Python process is far above 1 MB resident
    assert wm.read_rss_bytes("/nonexistent/statm") is None
    reg, _ = _fresh(rss=lambda: None)
    assert _sample(reg, "worker_rss_bytes", service="svc", worker="process", runtime="python") is None


def test_concurrent_depth_updates_are_safe():
    reg, col = _fresh()
    q = col.queue("outbox")

    def hammer(n):
        for i in range(2000):
            q.set(n * 10_000 + i)

    ts = [threading.Thread(target=hammer, args=(n,)) for n in range(8)]
    [t.start() for t in ts]
    # scraping while writers run must never raise
    for _ in range(50):
        generate_latest(reg)
    [t.join() for t in ts]
    assert q.get() is not None


def test_sampler_is_rate_limited_and_swallows_failures():
    reg = CollectorRegistry()
    now = [100.0]
    s = wm.PendingDepthSampler("svc", cap=50, min_interval=5.0, clock=lambda: now[0], registry=reg)
    calls = []

    async def count(cap):
        calls.append(cap)
        return 7

    async def run():
        await s.maybe_sample(count)
        await s.maybe_sample(count)  # within interval: skipped
        now[0] += 5.1
        await s.maybe_sample(count)

        async def boom(cap):
            raise RuntimeError("db down")

        now[0] += 5.1
        await s.maybe_sample(boom)  # must not raise, must keep previous value

    asyncio.run(run())
    assert calls == [50, 50]
    assert s.depth.get() == 7


def test_pending_sql_is_bounded_and_uses_the_claimable_predicate():
    assert "LIMIT :cap" in wm.PENDING_SQL
    assert "published_at IS NULL" in wm.PENDING_SQL and "dead_lettered_at IS NULL" in wm.PENDING_SQL


def test_only_the_three_bounded_label_names_exist():
    reg, col = _fresh(cpu=lambda: 1.0, rss=lambda: 1)
    col.queue("outbox").set(1)
    names = {k for m in reg.collect() for s in m.samples for k in s.labels}
    assert names == {"service", "worker", "runtime"}
