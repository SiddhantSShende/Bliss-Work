"""RL-01 regression tests: a rate-limit STORE failure must degrade to a local limiter, never to HTTP 500.

Run from a service sandbox (they carry slowapi/limits/fastapi/redis):
    tools/dev/python-svc-sandbox.sh task-svc ../shared/resilience/tests/test_resilient_limiter.py

Layers
  A. FailOpenStrategy unit tests with a fake clock and a fake primary (no network).
  B. ASGI end-to-end through the real SlowAPIMiddleware with: connection refused, a listener that never answers,
     and (when AUTHZ_TEST_REDIS_URL is set) a REAL Redis behind a freezable proxy, including recovery and concurrency.
  C. Characterisation of the upstream defect with the stock slowapi Limiter (documents the bug this fixes).
"""
from __future__ import annotations

import os
import socket
import threading
import time
import urllib.parse
import uuid

import pytest
from fastapi import Depends, FastAPI, Header, HTTPException
from limits import parse
from limits.errors import StorageError
from limits.storage import MemoryStorage
from limits.strategies import FixedWindowRateLimiter
from slowapi import Limiter
from slowapi.errors import RateLimitExceeded
from slowapi.middleware import SlowAPIMiddleware
from starlette.responses import JSONResponse
from starlette.testclient import TestClient

from resilient_limiter import FailOpenStrategy, ResilientLimiter

ITEM = parse("3/minute")


# ───────────────────────────── A. unit ─────────────────────────────
class _Clock:
    def __init__(self) -> None:
        self.t = 1000.0

    def __call__(self) -> float:
        return self.t


class _Primary:
    """A fake `limits` strategy that can be told to fail with a given exception."""

    def __init__(self) -> None:
        self.fail: BaseException | None = None
        self.calls = 0
        self.gate: threading.Event | None = None  # set -> calls block until released
        self.entered = threading.Event()
        self._real = FixedWindowRateLimiter(MemoryStorage())

    def _do(self, name, *a, **k):
        self.calls += 1
        self.entered.set()
        if self.gate is not None:
            self.gate.wait(5)
        if self.fail is not None:
            raise self.fail
        return getattr(self._real, name)(*a, **k)

    def hit(self, *a, **k):
        return self._do("hit", *a, **k)

    def test(self, *a, **k):
        return self._do("test", *a, **k)

    def get_window_stats(self, *a, **k):
        return self._do("get_window_stats", *a, **k)

    def clear(self, *a, **k):
        return self._do("clear", *a, **k)


def _strategy(**kw):
    clock = _Clock()
    p = _Primary()
    s = FailOpenStrategy(p, FixedWindowRateLimiter(MemoryStorage()), open_seconds=5.0, clock=clock, **kw)
    return s, p, clock


@pytest.mark.parametrize(
    "exc",
    [
        StorageError("boom"),
        ConnectionRefusedError("refused"),
        TimeoutError("timed out"),
        socket.timeout("read timed out"),
        OSError("network unreachable"),
        __import__("redis").exceptions.ConnectionError("down"),
        __import__("redis").exceptions.TimeoutError("slow"),
    ],
)
def test_every_storage_unavailable_signal_degrades_to_the_local_limiter(exc):
    s, p, _ = _strategy()
    p.fail = exc
    assert s.hit(ITEM, "k") is True  # answered, not raised
    assert s.degraded and s.trips == 1 and s.fallback_calls == 1


def test_healthy_primary_is_used_untouched_and_limits_are_real():
    s, p, _ = _strategy()
    assert [s.hit(ITEM, "k") for _ in range(4)] == [True, True, True, False]
    assert p.calls == 4 and not s.degraded and s.fallback_calls == 0


def test_local_fallback_still_enforces_the_limit_while_the_store_is_down():
    s, p, _ = _strategy()
    p.fail = ConnectionRefusedError()
    assert [s.hit(ITEM, "k") for _ in range(5)] == [True, True, True, False, False]
    assert s.get_window_stats(ITEM, "k")[1] == 0  # remaining, from the same local window


def test_breaker_stops_touching_the_store_while_open():
    s, p, clock = _strategy()
    p.fail = TimeoutError()
    s.hit(ITEM, "a")
    assert p.calls == 1
    for i in range(50):
        s.hit(ITEM, f"k{i}")
        clock.t += 0.05  # still inside the 5 s window
    assert p.calls == 1, "a frozen Redis must cost ONE timeout per window, not one per request"


def test_probe_after_the_window_recovers_when_the_store_is_back():
    s, p, clock = _strategy()
    p.fail = TimeoutError()
    s.hit(ITEM, "a")
    p.fail = None
    clock.t += 5.01
    assert s.hit(ITEM, "fresh") is True
    assert not s.degraded, "a successful probe must close the breaker"
    assert p.calls == 2
    s.hit(ITEM, "fresh")
    assert p.calls == 3, "after recovery traffic goes to the store again"


def test_failed_probe_reopens_for_another_window():
    s, p, clock = _strategy()
    p.fail = TimeoutError()
    s.hit(ITEM, "a")
    clock.t += 5.01
    s.hit(ITEM, "b")  # probe, fails
    assert p.calls == 2 and s.degraded
    clock.t += 1.0
    s.hit(ITEM, "c")
    assert p.calls == 2, "breaker re-opened"
    assert s.trips == 1, "one outage = one trip (counted on the transition, not per probe)"


@pytest.mark.parametrize("exc", [ValueError("bug"), KeyError("k"), RuntimeError("x"), AssertionError("a")])
def test_unrelated_exceptions_are_not_swallowed_and_do_not_trip_the_breaker(exc):
    s, p, _ = _strategy()
    p.fail = exc
    with pytest.raises(type(exc)):
        s.hit(ITEM, "k")
    assert not s.degraded and s.trips == 0 and s.fallback_calls == 0


def test_a_non_storage_error_during_a_probe_does_not_wedge_the_breaker():
    s, p, clock = _strategy()
    p.fail = TimeoutError()
    s.hit(ITEM, "a")
    clock.t += 5.01
    p.fail = ValueError("bug during probe")
    with pytest.raises(ValueError):
        s.hit(ITEM, "b")
    p.fail = None
    assert s.hit(ITEM, "c") is True, "a later caller must be able to probe again"
    assert not s.degraded


def test_only_one_caller_probes_at_a_time():
    s, p, clock = _strategy()
    p.fail = TimeoutError()
    s.hit(ITEM, "a")
    clock.t += 5.01
    p.fail = None
    p.gate = threading.Event()
    p.entered.clear()
    t = threading.Thread(target=lambda: s.hit(ITEM, "probe"))
    t.start()
    assert p.entered.wait(2)
    before = p.calls
    assert s.hit(ITEM, "other") is True  # served locally while the probe is in flight
    assert p.calls == before, "a second caller must not also hit the (possibly frozen) store"
    p.gate.set()
    t.join(5)
    assert not s.degraded


def test_concurrent_requests_during_an_outage_all_get_answers():
    s, p, _ = _strategy()
    p.fail = TimeoutError()
    results: list[bool] = []
    errors: list[BaseException] = []
    start = threading.Barrier(32)

    def worker(i: int) -> None:
        start.wait()
        try:
            for j in range(20):
                results.append(s.hit(parse("1000/minute"), f"k{i}"))
        except BaseException as e:  # noqa: BLE001
            errors.append(e)

    ts = [threading.Thread(target=worker, args=(i,)) for i in range(32)]
    [t.start() for t in ts]
    [t.join(10) for t in ts]
    assert not errors and len(results) == 640 and all(results)
    assert s.trips == 1
    assert p.calls <= 32, f"only the first wave may reach the dead store, got {p.calls}"


def test_clear_never_raises_into_a_request_path():
    s, p, _ = _strategy()
    p.fail = TimeoutError()
    s.clear(ITEM, "k")


# ───────────────────────────── B. ASGI end-to-end ─────────────────────────────
def _free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


_OPTS = {"socket_timeout": 0.25, "socket_connect_timeout": 0.25}


def _handler(request, exc):
    return JSONResponse({"detail": "rate limited"}, status_code=429, headers={"Retry-After": "60"})


def _app(limiter, sidefx: list):
    app = FastAPI()
    app.state.limiter = limiter
    app.add_exception_handler(RateLimitExceeded, _handler)
    app.add_middleware(SlowAPIMiddleware)

    def need_auth(authorization: str | None = Header(default=None)):
        if authorization != "Bearer good":
            raise HTTPException(401, "unauthenticated")

    @app.get("/x")
    def x():
        return {"ok": True}

    @app.post("/write")
    def write():
        sidefx.append(1)
        return {"written": len(sidefx)}

    @app.get("/secret", dependencies=[Depends(need_auth)])
    def secret():
        return {"secret": 1}

    return app


def _limiter(uri, key=lambda request: "k", cls=ResilientLimiter, **kw):
    return cls(key_func=key, default_limits=["3/minute"], headers_enabled=True, storage_uri=uri, storage_options=dict(_OPTS), **kw)


def test_connection_refused_redis_serves_200_and_still_limits_locally():
    lim = _limiter(f"redis://127.0.0.1:{_free_port()}/0")
    with TestClient(_app(lim, [])) as c:
        codes = [c.get("/x").status_code for _ in range(5)]
    assert codes == [200, 200, 200, 429, 429], codes
    assert lim.failopen.degraded


def test_responses_during_an_outage_still_carry_rate_limit_headers():
    lim = _limiter(f"redis://127.0.0.1:{_free_port()}/0")
    with TestClient(_app(lim, [])) as c:
        r = c.get("/x")
    assert r.status_code == 200 and r.headers.get("x-ratelimit-limit") == "3" and r.headers.get("x-ratelimit-remaining") == "2"


def test_side_effects_run_exactly_once_and_the_caller_is_told_the_truth():
    side: list = []
    lim = _limiter(f"redis://127.0.0.1:{_free_port()}/0")
    with TestClient(_app(lim, side)) as c:
        r = c.post("/write")
    assert r.status_code == 200 and r.json() == {"written": 1} and side == [1]


def test_authentication_is_not_bypassed_by_the_failopen_path():
    lim = _limiter(f"redis://127.0.0.1:{_free_port()}/0")
    with TestClient(_app(lim, [])) as c:
        assert c.get("/secret").status_code == 401
        assert c.get("/secret", headers={"Authorization": "Bearer good"}).status_code == 200


def test_unrelated_exception_in_the_key_function_surfaces_before_the_handler_runs():
    side: list = []

    def bad_key(request):
        raise RuntimeError("bug in key func")

    lim = _limiter("memory://", key=bad_key)
    with TestClient(_app(lim, side), raise_server_exceptions=False) as c:
        r = c.post("/write")
    assert r.status_code == 500 and side == [], "a genuine bug must fail loudly and BEFORE side effects"


def test_stalled_redis_listener_costs_one_timeout_then_answers_immediately():
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(64)
    held: list[socket.socket] = []
    stop = threading.Event()

    def accept():
        srv.settimeout(0.2)
        while not stop.is_set():
            try:
                held.append(srv.accept()[0])
            except (socket.timeout, OSError):
                continue

    threading.Thread(target=accept, daemon=True).start()
    try:
        lim = _limiter(f"redis://127.0.0.1:{srv.getsockname()[1]}/0")
        with TestClient(_app(lim, [])) as c:
            first = time.perf_counter()
            assert c.get("/x").status_code == 200
            first = time.perf_counter() - first
            t0 = time.perf_counter()
            codes = [c.get("/x").status_code for _ in range(30)]
            rest = time.perf_counter() - t0
        assert first < 2.0, first
        assert all(code in (200, 429) for code in codes)
        assert rest < 1.0, f"30 requests took {rest:.2f}s: the breaker is not keeping requests off the stalled store"
    finally:
        stop.set()
        srv.close()
        for h in held:
            h.close()


def test_concurrent_http_requests_during_an_outage_never_500():
    lim = _limiter(f"redis://127.0.0.1:{_free_port()}/0", key=lambda request: request.headers.get("x-k", "k"))
    codes: list[int] = []
    with TestClient(_app(lim, [])) as c:
        def w(i):
            for j in range(10):
                codes.append(c.get("/x", headers={"x-k": f"u{i}-{j}"}).status_code)

        ts = [threading.Thread(target=w, args=(i,)) for i in range(8)]
        [t.start() for t in ts]
        [t.join(20) for t in ts]
    assert len(codes) == 80 and set(codes) == {200}, set(codes)


class _FreezableProxy:
    def __init__(self, target_url: str) -> None:
        u = urllib.parse.urlsplit(target_url)
        self._target = (u.hostname, u.port or 6379)
        self._frozen = threading.Event()
        self._closed = False
        self._socks: list[socket.socket] = []
        self._srv = socket.socket()
        self._srv.bind(("127.0.0.1", 0))
        self._srv.listen(32)
        threading.Thread(target=self._accept, daemon=True).start()

    url = property(lambda self: f"redis://127.0.0.1:{self._srv.getsockname()[1]}/0")

    def freeze(self):
        self._frozen.set()

    def thaw(self):
        self._frozen.clear()

    def close(self):
        self._closed = True
        self._frozen.clear()
        for s in [self._srv, *self._socks]:
            try:
                s.close()
            except OSError:
                pass

    def _accept(self):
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

    def _pump(self, src, dst):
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


needs_redis = pytest.mark.skipif(not os.environ.get("AUTHZ_TEST_REDIS_URL"), reason="needs a real Redis (AUTHZ_TEST_REDIS_URL)")


@needs_redis
def test_real_redis_freeze_failopen_and_recovery_end_to_end():
    proxy = _FreezableProxy(os.environ["AUTHZ_TEST_REDIS_URL"])
    key = {"k": f"rl01-{uuid.uuid4()}"}
    lim = _limiter(proxy.url, key=lambda request: key["k"], breaker_open_seconds=1.0)
    try:
        with TestClient(_app(lim, [])) as c:
            assert [c.get("/x").status_code for _ in range(4)] == [200, 200, 200, 429], "limit is real while Redis works"
            assert not lim.failopen.degraded

            proxy.freeze()
            key["k"] = f"rl01-{uuid.uuid4()}"
            durs, codes = [], []
            for _ in range(8):
                t = time.perf_counter()
                codes.append(c.get("/x").status_code)
                durs.append(time.perf_counter() - t)
            assert 500 not in codes and codes[:3] == [200, 200, 200], codes
            assert lim.failopen.degraded and max(durs) < 2.0, durs

            proxy.thaw()
            deadline = time.time() + 15
            ok = False
            while time.time() < deadline:
                key["k"] = f"rl01-{uuid.uuid4()}"
                if [c.get("/x").status_code for _ in range(4)] == [200, 200, 200, 429] and not lim.failopen.degraded:
                    ok = True
                    break
                time.sleep(0.3)
            assert ok, "distributed limiting did not resume after Redis thawed"
    finally:
        proxy.close()


@needs_redis
def test_real_redis_concurrent_requests_while_freezing_and_thawing_never_500():
    proxy = _FreezableProxy(os.environ["AUTHZ_TEST_REDIS_URL"])
    lim = _limiter(proxy.url, key=lambda request: request.headers.get("x-k", "k"), breaker_open_seconds=0.5)
    codes: list[int] = []
    stop = threading.Event()
    try:
        with TestClient(_app(lim, [])) as c:
            def w(i):
                n = 0
                while not stop.is_set():
                    n += 1
                    codes.append(c.get("/x", headers={"x-k": f"{uuid.uuid4()}"}).status_code)

            ts = [threading.Thread(target=w, args=(i,)) for i in range(6)]
            [t.start() for t in ts]
            for _ in range(3):
                time.sleep(0.6)
                proxy.freeze()
                time.sleep(1.2)
                proxy.thaw()
            time.sleep(0.8)
            stop.set()
            [t.join(15) for t in ts]
        assert len(codes) > 50 and 500 not in set(codes), {x: codes.count(x) for x in set(codes)}
    finally:
        stop.set()
        proxy.close()


# ───────────────────────────── C. upstream defect characterisation ─────────────────────────────
def test_UPSTREAM_stock_slowapi_swallow_errors_turns_a_store_outage_into_500_after_the_handler_ran():
    """Documents the defect that RL-01 fixes (slowapi 0.1.9). If a slowapi upgrade makes this fail, re-evaluate whether
    ResilientLimiter is still needed (its other properties - local fallback, breaker, bounded latency - remain)."""
    side: list = []
    stock = Limiter(
        key_func=lambda request: "k",
        default_limits=["3/minute"],
        headers_enabled=True,
        storage_uri=f"redis://127.0.0.1:{_free_port()}/0",
        swallow_errors=True,
        storage_options=dict(_OPTS),
    )
    with TestClient(_app(stock, side), raise_server_exceptions=False) as c:
        r = c.post("/write")
    assert r.status_code == 500, "expected the upstream defect (AttributeError: view_rate_limit)"
    assert side == [1], "...and the handler's side effect had already happened"
