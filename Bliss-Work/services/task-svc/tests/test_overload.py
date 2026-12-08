"""Admission control and event-loop lag monitoring (app/overload.py).

Drives the raw ASGI interface so there is no framework between the test and the code under test.
The same file lives in auth-svc/tests (the module is duplicated on purpose; only SERVICE differs).
"""
from __future__ import annotations

import asyncio
import json
import time

import pytest

from app.overload import AdmissionControlMiddleware, LoopLagMonitor

pytestmark = pytest.mark.asyncio


def scope(path="/x", headers=()):
    return {"type": "http", "path": path, "headers": list(headers), "method": "GET"}


class Sink:
    def __init__(self):
        self.messages = []

    async def __call__(self, message):
        self.messages.append(message)

    @property
    def status(self):
        return next(m["status"] for m in self.messages if m["type"] == "http.response.start")

    @property
    def headers(self):
        h = next(m["headers"] for m in self.messages if m["type"] == "http.response.start")
        return {k.decode(): v.decode() for k, v in h}

    @property
    def body(self):
        return b"".join(m.get("body", b"") for m in self.messages if m["type"] == "http.response.body")


async def _receive():
    return {"type": "http.request", "body": b"", "more_body": False}


def gated_app():
    """An app that parks every request until released, so in-flight count is controllable."""
    gate = asyncio.Event()
    started = []

    async def app(scope, receive, send):
        started.append(scope["path"])
        await gate.wait()
        await send({"type": "http.response.start", "status": 200, "headers": []})
        await send({"type": "http.response.body", "body": b"ok"})

    return app, gate, started


async def test_requests_up_to_the_bound_are_admitted_and_the_next_is_refused_fast():
    app, gate, started = gated_app()
    mw = AdmissionControlMiddleware(app, max_inflight=2)
    sinks = [Sink() for _ in range(3)]
    t1 = asyncio.create_task(mw(scope(), _receive, sinks[0]))
    t2 = asyncio.create_task(mw(scope(), _receive, sinks[1]))
    await asyncio.sleep(0.01)
    assert mw.inflight == 2

    t0 = time.perf_counter()
    await mw(scope(headers=[(b"x-request-id", b"abc123")]), _receive, sinks[2])
    assert time.perf_counter() - t0 < 0.05  # refused, not queued
    assert sinks[2].status == 503
    assert sinks[2].headers["retry-after"] == "1"
    assert sinks[2].headers["x-request-id"] == "abc123"
    body = json.loads(sinks[2].body)
    assert body["error"]["code"] == "service_overloaded"
    assert body["error"]["requestId"] == "abc123"
    assert len(started) == 2  # the refused request never reached the application

    gate.set()
    await asyncio.gather(t1, t2)
    assert sinks[0].status == sinks[1].status == 200
    assert mw.inflight == 0


async def test_capacity_is_returned_after_every_outcome_including_errors_and_cancellation():
    async def boom(scope, receive, send):
        raise RuntimeError("handler bug")

    mw = AdmissionControlMiddleware(boom, max_inflight=1)
    for _ in range(3):
        with pytest.raises(RuntimeError):
            await mw(scope(), _receive, Sink())
    assert mw.inflight == 0

    app, gate, _ = gated_app()
    mw = AdmissionControlMiddleware(app, max_inflight=1)
    t = asyncio.create_task(mw(scope(), _receive, Sink()))
    await asyncio.sleep(0.01)
    assert mw.inflight == 1
    t.cancel()  # client disconnect
    with pytest.raises(asyncio.CancelledError):
        await t
    assert mw.inflight == 0
    gate.set()
    sink = Sink()
    await mw(scope(), _receive, sink)  # a slot is available again
    assert sink.status == 200


@pytest.mark.parametrize("path", ["/healthz", "/readyz", "/metrics"])
async def test_health_and_metrics_are_never_refused(path):
    app, gate, started = gated_app()
    mw = AdmissionControlMiddleware(app, max_inflight=1)
    busy = asyncio.create_task(mw(scope("/work"), _receive, Sink()))
    await asyncio.sleep(0.01)
    gate.set()
    sink = Sink()
    await mw(scope(path), _receive, sink)
    assert sink.status == 200
    await busy


async def test_non_http_scopes_pass_through_untouched():
    seen = []

    async def app(scope, receive, send):
        seen.append(scope["type"])

    mw = AdmissionControlMiddleware(app, max_inflight=1)
    await mw({"type": "lifespan"}, _receive, Sink())
    assert seen == ["lifespan"]


async def test_a_bound_of_zero_disables_the_limit():
    app, gate, started = gated_app()
    mw = AdmissionControlMiddleware(app, max_inflight=0)
    tasks = [asyncio.create_task(mw(scope(), _receive, Sink())) for _ in range(20)]
    await asyncio.sleep(0.01)
    assert len(started) == 20
    gate.set()
    await asyncio.gather(*tasks)


async def test_a_hostile_request_id_cannot_break_out_of_the_json_body():
    app, gate, _ = gated_app()
    mw = AdmissionControlMiddleware(app, max_inflight=1)
    busy = asyncio.create_task(mw(scope(), _receive, Sink()))
    await asyncio.sleep(0.01)
    sink = Sink()
    await mw(scope(headers=[(b"x-request-id", b'"},"injected":{"a":"\\')]), _receive, sink)
    parsed = json.loads(sink.body)  # still valid JSON
    assert set(parsed) == {"error"}
    gate.set()
    await busy


async def test_loop_lag_monitor_sees_a_blocked_loop_and_recovers():
    m = LoopLagMonitor(interval=0.02, threshold=0.1)
    m.start()
    try:
        await asyncio.sleep(0.15)
        assert not m.is_overloaded()
        time.sleep(0.4)  # block the loop the way a CPU-bound handler would
        await asyncio.sleep(0.1)
        assert m.recent_max(1.0) >= 0.3
        assert m.is_overloaded()
        await asyncio.sleep(1.3)  # the window slides past the stall
        assert not m.is_overloaded()
    finally:
        await m.stop()


async def test_loop_lag_monitor_stop_is_idempotent():
    m = LoopLagMonitor(interval=0.02)
    await m.stop()  # never started
    m.start()
    await m.stop()
    await m.stop()
