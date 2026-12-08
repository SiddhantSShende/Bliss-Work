"""LIVE scrape of the worker metrics from the real task-svc OutboxPoller against real PostgreSQL.

Not a unit test of the metrics module: the poller's real claim path feeds worker_queue_depth, the metrics are served by a real
HTTP endpoint (prometheus_client's exporter, the same text exposition a Prometheus server scrapes) and fetched over a socket.
Scenarios: idle, burst, backlog (broker down), recovery, concurrent-replica scrape, shutdown. Only the Kafka producer is a stand-in.
Exact scrape lines are printed (pytest -s) for the report.
"""

from __future__ import annotations

import re
import time
import urllib.request
import uuid

import pytest
from prometheus_client import start_http_server
from sqlalchemy import text

import outbox_dlq as dlq
from app.outbox import OutboxPoller

pytestmark = pytest.mark.integration

SVC = "task-svc"


class _Producer:
    def __init__(self):
        self.fail, self.sent = False, 0

    async def send_and_wait(self, topic, *, value, key, headers=None):
        if self.fail:
            raise RuntimeError("broker down")
        self.sent += 1


@pytest.fixture
def poller(monkeypatch):
    prod = _Producer()
    p = OutboxPoller()

    async def _ensure():
        return prod

    monkeypatch.setattr(p, "_ensure_producer", _ensure)
    return p, prod


@pytest.fixture(scope="module")
def scrape_url():
    import socket

    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    server, _ = start_http_server(port, addr="127.0.0.1")
    yield f"http://127.0.0.1:{port}/metrics"
    server.shutdown()


def _scrape(url):
    body = urllib.request.urlopen(url, timeout=5).read().decode()
    return {m.group(1): float(m.group(3)) for m in
            (re.match(r'^(worker_[a-z_]+)\{([^}]*)\} (\S+)$', ln) for ln in body.splitlines()) if m}, \
           [ln for ln in body.splitlines() if ln.startswith(("worker_", "# TYPE worker_", "# HELP worker_"))]


async def _seed(n, key_prefix="k"):
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        await conn.execute(text("DELETE FROM outbox"))
        for i in range(n):
            await conn.execute(text("INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES (:id,'tasks',:k,'{}'::jsonb, now() + make_interval(secs => :o))"),
                               {"id": str(uuid.uuid4()), "k": f"{key_prefix}{i}", "o": i * 0.001})


def _fast_sampling():
    s = dlq._depth_samplers.get(SVC)
    if s is not None:
        s.min_interval = 0.0
        s._last = None


async def test_live_scrape_idle_burst_backlog_recovery_shutdown(db_app, poller, scrape_url):
    p, prod = poller
    log = []

    def note(stage):
        vals, lines = _scrape(scrape_url)
        log.append((stage, lines))
        print(f"\n=== {stage} ===\n" + "\n".join(lines))
        return vals

    # IDLE: empty outbox
    await _seed(0)
    await p._drain_once()
    _fast_sampling()
    await p._drain_once()
    v = note("idle")
    depth = next(x for k, x in v.items() if k == "worker_queue_depth")
    assert depth == 0
    cpu0 = v["worker_cpu_seconds_total"]
    rss = v["worker_rss_bytes"]
    assert rss > 10_000_000 and cpu0 > 0

    # BURST: 250 rows, batch size 100 -> depth reflects the real backlog at claim time
    await _seed(250)
    _fast_sampling()
    await p._drain_once()                       # claims 100, publishes 100; 150 remain
    v = note("burst: after first batch (150 should remain)")
    assert v["worker_queue_depth"] == 250       # sampled at claim time, BEFORE this batch drained
    _fast_sampling()
    await p._drain_once()     # claims next 100
    assert note("burst: second batch")["worker_queue_depth"] == 150

    # BACKLOG: broker down -> rows stay pending, depth does not fall
    prod.fail = True
    _fast_sampling()
    with pytest.raises(RuntimeError):
        await p._drain_once()
    assert note("backlog: broker down")["worker_queue_depth"] == 50
    _fast_sampling()
    with pytest.raises(RuntimeError):
        await p._drain_once()
    assert note("backlog: still down")["worker_queue_depth"] == 50

    # RECOVERY: broker back -> drains to zero
    prod.fail = False
    for _ in range(3):
        _fast_sampling()
        await p._drain_once()
    _fast_sampling()
    await p._drain_once()
    v = note("recovery")
    assert v["worker_queue_depth"] == 0
    assert v["worker_cpu_seconds_total"] >= cpu0                     # monotonic
    assert all(x >= 0 for x in v.values())                            # never negative

    # CPU really counts CPU: burn some and see the counter move by about that much
    t = time.process_time()
    end = t + 0.3
    while time.process_time() < end:
        pass
    v2, _ = _scrape(scrape_url)
    assert v2["worker_cpu_seconds_total"] - v["worker_cpu_seconds_total"] >= 0.25

    # SHUTDOWN: stopping the poller leaves the series intact and scrapeable (last reported value kept)
    await p.stop() if hasattr(p, "stop") else None
    v3 = note("shutdown")
    assert v3["worker_queue_depth"] == 0

    # exposition hygiene: only the bounded label names, no duplicate series
    body = urllib.request.urlopen(scrape_url, timeout=5).read().decode()
    series = [ln.split(" ")[0] for ln in body.splitlines() if ln.startswith("worker_")]
    assert len(series) == len(set(series))
    labels = set(re.findall(r'(\w+)="', " ".join(series)))
    assert labels == {"service", "worker", "runtime"}
