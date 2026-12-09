"""RL-01 wiring: THIS service's real `app.rate_limit.limiter` must fail open (HTTP 200, handler runs once, rate-limit headers
present) when its store is unreachable, and must be bounded + not swallowing unrelated errors. The shared behaviour itself is tested in
services/shared/resilience/tests/test_resilient_limiter.py; this file guards the per-service configuration (identical in every service)."""
from __future__ import annotations

import pytest
from fastapi import FastAPI
from slowapi.errors import RateLimitExceeded
from slowapi.middleware import SlowAPIMiddleware
from starlette.testclient import TestClient

from app import rate_limit as rl
from resilient_limiter import ResilientLimiter


class _DeadStore:
    def _boom(self, *a, **k):
        raise ConnectionRefusedError("redis down")

    hit = test = get_window_stats = clear = _boom


def test_service_limiter_is_the_resilient_one_with_bounded_storage_calls():
    assert isinstance(rl.limiter, ResilientLimiter)
    assert rl.limiter._swallow_errors is False, "unrelated exceptions must surface, not be swallowed"
    assert 0 < rl._STORAGE_OPTIONS["socket_timeout"] <= 1.0
    assert 0 < rl._STORAGE_OPTIONS["socket_connect_timeout"] <= 1.0
    assert rl.limiter._headers_enabled is True


def test_service_limiter_fails_open_with_200_when_the_store_is_down(monkeypatch):
    monkeypatch.setattr(rl.limiter.failopen, "_primary", _DeadStore())
    side: list[int] = []
    app = FastAPI()
    app.state.limiter = rl.limiter
    app.add_exception_handler(RateLimitExceeded, rl.rate_limit_handler)
    app.add_middleware(SlowAPIMiddleware)

    @app.post("/rl01-write")
    def write():
        side.append(1)
        return {"n": len(side)}

    with TestClient(app, raise_server_exceptions=False) as c:
        r = c.post("/rl01-write")
        r2 = c.post("/rl01-write")
    assert r.status_code == 200 and r2.status_code == 200, (r.status_code, r2.status_code)
    assert side == [1, 1], "each request ran exactly once"
    assert "x-ratelimit-limit" in {k.lower() for k in r.headers}
    assert rl.limiter.failopen.degraded
