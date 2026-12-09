"""Regression: the slowapi limiter must not block forever on a Redis that accepts TCP and never replies.

The limiter is synchronous and runs on the event loop, so an unbounded socket wait froze the whole
replica. The storage call must now fail within a small bound (swallow_errors=True turns that into
fail-open in the request path)."""
from __future__ import annotations

import socket
import threading
import time

from limits import parse
from slowapi import Limiter

from app.rate_limit import _STORAGE_OPTIONS


def test_storage_options_are_bounded() -> None:
    assert 0 < _STORAGE_OPTIONS["socket_timeout"] <= 1.0
    assert 0 < _STORAGE_OPTIONS["socket_connect_timeout"] <= 1.0


def test_limiter_hit_returns_promptly_against_stalled_redis() -> None:
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)
    held: list[socket.socket] = []

    def accept() -> None:
        while True:
            try:
                held.append(srv.accept()[0])  # accept, never answer
            except OSError:
                return

    threading.Thread(target=accept, daemon=True).start()
    try:
        lim = Limiter(
            key_func=lambda r: "k",
            storage_uri=f"redis://127.0.0.1:{srv.getsockname()[1]}/0",
            swallow_errors=True,
            storage_options=dict(_STORAGE_OPTIONS),
        )
        outcome: list[float] = []

        def hit() -> None:
            t = time.perf_counter()
            try:
                lim.limiter.hit(parse("600/minute"), "stall")
            except Exception:  # noqa: BLE001 - the timeout error is the expected outcome
                pass
            outcome.append(time.perf_counter() - t)

        th = threading.Thread(target=hit, daemon=True)
        th.start()
        th.join(timeout=5.0)
        assert not th.is_alive(), "limiter blocked on a stalled Redis (no socket timeout)"
        assert outcome[0] < 2.0
    finally:
        srv.close()
        for c in held:
            c.close()


# ───────────── end-to-end through the ASGI middleware, with Redis freezing and recovering ─────────────
# Needs a real Redis (AUTHZ_TEST_REDIS_URL, provided by tools/dev/python-svc-sandbox.sh); skipped otherwise.
import os
import urllib.parse
import uuid

import pytest


class _FreezableProxy:
    """TCP proxy to a real Redis. freeze() makes it swallow traffic in both directions (connect still succeeds,
    nothing is ever answered): what a stalled-but-alive Redis looks like. thaw() resumes forwarding."""

    def __init__(self, target_url: str) -> None:
        u = urllib.parse.urlsplit(target_url)
        self._target = (u.hostname, u.port or 6379)
        self._frozen = threading.Event()
        self._closed = False
        self._socks: list[socket.socket] = []
        self._srv = socket.socket()
        self._srv.bind(("127.0.0.1", 0))
        self._srv.listen(16)
        threading.Thread(target=self._accept, daemon=True).start()

    @property
    def url(self) -> str:
        return f"redis://127.0.0.1:{self._srv.getsockname()[1]}/0"

    def freeze(self) -> None:
        self._frozen.set()

    def thaw(self) -> None:
        self._frozen.clear()

    def close(self) -> None:
        self._closed = True
        self._frozen.clear()
        for s in [self._srv, *self._socks]:
            try:
                s.close()
            except OSError:
                pass

    def _accept(self) -> None:
        while not self._closed:
            try:
                c, _ = self._srv.accept()
                up = socket.create_connection(self._target, timeout=2)
            except OSError:
                if self._closed:
                    return
                continue
            self._socks += [c, up]
            threading.Thread(target=self._pump, args=(c, up), daemon=True).start()
            threading.Thread(target=self._pump, args=(up, c), daemon=True).start()

    def _pump(self, src: socket.socket, dst: socket.socket) -> None:
        try:
            while not self._closed:
                data = src.recv(65536)
                if not data:
                    break
                while self._frozen.is_set() and not self._closed:
                    time.sleep(0.005)
                dst.sendall(data)
        except OSError:
            pass
        finally:
            try:
                dst.close()
            except OSError:
                pass


def _limited_app(storage_url: str, key_holder: dict):
    from fastapi import FastAPI
    from slowapi.errors import RateLimitExceeded
    from slowapi.middleware import SlowAPIMiddleware

    from resilient_limiter import ResilientLimiter

    from app.rate_limit import _STORAGE_OPTIONS, rate_limit_handler

    # RL-01: built like the services' real limiter. The stock slowapi Limiter(swallow_errors=True) this test used to
    # construct is NOT fail-open (it 500s after the handler ran) — see shared/resilience/resilient_limiter.py.
    lim = ResilientLimiter(
        key_func=lambda request: key_holder["k"],
        default_limits=["3/minute"],
        headers_enabled=True,  # same as the services' configuration
        storage_uri=storage_url,
        storage_options=dict(_STORAGE_OPTIONS),
    )
    app = FastAPI()
    app.state.limiter = lim
    app.add_exception_handler(RateLimitExceeded, rate_limit_handler)
    app.add_middleware(SlowAPIMiddleware)

    @app.get("/x")
    def x():
        return {"ok": True}

    return app


@pytest.mark.skipif(not os.environ.get("AUTHZ_TEST_REDIS_URL"), reason="needs a real Redis (AUTHZ_TEST_REDIS_URL)")
def test_requests_fail_open_quickly_while_redis_is_frozen_and_limits_return_after_recovery() -> None:
    from starlette.testclient import TestClient

    proxy = _FreezableProxy(os.environ["AUTHZ_TEST_REDIS_URL"])
    key = {"k": f"stall-{uuid.uuid4()}"}
    try:
        with TestClient(_limited_app(proxy.url, key)) as client:
            # healthy: the limit is real (3 allowed, 4th refused) — proves the Redis path is exercised at all
            assert [client.get("/x").status_code for _ in range(4)] == [200, 200, 200, 429]

            # frozen: every request must still be answered, promptly, and NEVER with a 5xx. RL-01: the store being
            # unreachable degrades to an in-process limiter (ResilientLimiter), so the first requests are allowed and a
            # key that exceeds its budget is still limited locally (429) — it is not an unlimited free-for-all.
            # (This assertion previously required 200 for all five, which only a limiter that is *entirely* off could
            # satisfy; the stock slowapi swallow_errors path it modelled actually returned HTTP 500.)
            proxy.freeze()
            key["k"] = f"stall-{uuid.uuid4()}"
            durations = []
            codes_frozen = []
            for _ in range(5):
                t = time.perf_counter()
                r = client.get("/x")
                durations.append(time.perf_counter() - t)
                codes_frozen.append(r.status_code)
            assert codes_frozen[:3] == [200, 200, 200], f"limiter must fail open while its store is unreachable: {codes_frozen}"
            assert set(codes_frozen) <= {200, 429}, f"a store outage must never produce a 5xx: {codes_frozen}"
            assert max(durations) < 2.0, f"a request waited {max(durations):.2f}s on a frozen Redis: {durations}"

            # recovered: limiting resumes without restarting anything
            proxy.thaw()
            key["k"] = f"stall-{uuid.uuid4()}"
            deadline = time.time() + 10
            codes: list[int] = []
            while time.time() < deadline:
                key["k"] = f"stall-{uuid.uuid4()}"
                codes = [client.get("/x").status_code for _ in range(4)]
                if codes == [200, 200, 200, 429]:
                    break
                time.sleep(0.25)
            assert codes == [200, 200, 200, 429], f"limiter did not recover after Redis thawed: {codes}"
    finally:
        proxy.close()
