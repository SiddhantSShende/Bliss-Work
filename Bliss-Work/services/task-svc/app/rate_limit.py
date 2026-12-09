"""Rate limit configuration for task-svc — mirrors auth-svc/app/rate_limit.py.

Task creation and state mutation are limited per-user since these turn into
fan-out events; an org_admin who scripts a million `createTask` calls is the
worst case to plan for.
"""
from __future__ import annotations

from fastapi import Request
from fastapi.responses import JSONResponse
from resilient_limiter import ResilientLimiter
from slowapi.errors import RateLimitExceeded

from client_ip import rate_limit_key as _rate_limit_key

from .config import settings


# NOTE: slowapi.util.get_remote_address is deliberately NOT used here. It
# returns request.client.host, which behind our edge is Caddy's address on
# every request — see services/shared/client_ip/client_ip.py. Reintroducing
# it silently turns the per-caller budget below into a single global one.
def rate_limit_key(request: Request) -> str:
    return _rate_limit_key(request, settings.trusted_proxy_hops)


_STORAGE_OPTIONS = {"socket_timeout": 0.25, "socket_connect_timeout": 0.25}

limiter = ResilientLimiter(
    key_func=rate_limit_key,
    default_limits=["600/minute"],  # global per-key safety net
    headers_enabled=True,
    # Redis storage makes the ceiling honest across replicas. Without it slowapi
    # keeps its buckets in process memory, so every limit here silently
    # multiplies by the replica count — and worse, becomes non-deterministic,
    # since what a caller actually gets depends on how the load balancer
    # happened to spread their requests. docker-compose.prod.yml runs this
    # service with two replicas behind Caddy, so that is not hypothetical.
    # Falls back to in-process when no Redis is configured, which is the correct
    # behaviour for a single instance.
    #
    # The limiter fails OPEN on a Redis blip (ResilientLimiter, RL-01): serving unlimited beats
    # 500-ing every request because the limiter's store is unreachable.
    storage_uri=settings.slowapi_storage_uri or settings.redis_url or "memory://",
    # RL-01: ResilientLimiter (services/shared/resilience/resilient_limiter.py) replaces slowapi's swallow_errors, which
    # left `request.state.view_rate_limit` unset when the store failed and turned every request into a 500 AFTER the
    # handler had run. A store outage now degrades to a per-process limiter; unrelated exceptions are not swallowed.
    # slowapi's limiter is SYNCHRONOUS and runs on the event loop. redis-py's
    # default socket_timeout is None (block forever), so a Redis that accepts TCP
    # but stops answering froze the whole replica — every request, not just
    # limited ones. Bound each storage call; the resulting TimeoutError is
    # answered by ResilientLimiter's local fallback (fail open). Same 0.25 s as
    # authz_version / SensitiveRateLimitMiddleware. Regression:
    # tests/test_rate_limit_stall.py.
    storage_options=_STORAGE_OPTIONS,
)


async def rate_limit_handler(request: Request, exc: RateLimitExceeded) -> JSONResponse:
    rid = request.headers.get("x-request-id") or ""
    body = {
        "error": {
            "code": "rate_limited",
            "message": "too many requests",
            "requestId": rid,
        }
    }
    response = JSONResponse(status_code=429, content=body)
    response.headers["Retry-After"] = "60"
    response.headers["X-Request-Id"] = rid
    return response
