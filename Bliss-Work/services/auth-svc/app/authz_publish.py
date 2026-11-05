"""Publishes ``users.authz_version`` to Redis — the other half of
shared/authz_version (read the contract there).

Three duties, all idempotent (versions only ever move forward in Redis):

1. **Immediately after a successful mutating request** (``AuthzPublishMiddleware``):
   publish every user whose version changed since the last scan, BEFORE the
   response leaves. If Redis cannot be reached the response becomes
   503 ``authorization_propagation_pending``: the change is committed and the
   operation is safe to retry (role changes are no-ops the second time, a
   transfer replays by ``operationId``), but the caller is not told "done"
   while stale tokens could still be honoured.
2. **Reconciliation** (``run``): every ~20 s republish every user changed in the
   last 15 minutes and THEN refresh the ``authz:ready`` sentinel. This repairs a
   Redis restart or flush, a failed immediate publish, and a replica that died
   between commit and publish. The sentinel is only refreshed after a complete
   successful pass, so a verifier never trusts an incomplete Redis.
3. **Pub/sub** ``authz:changed`` ("<userId>:<version>") so ws-gateway closes live
   sockets at once instead of at the next ping.

Access tokens live 300 s and keys 2 h, so a 15-minute republish window covers
every token that could still be alive with a margin.
"""
from __future__ import annotations

import asyncio
import os
import time

from prometheus_client import Counter, Gauge
from sqlalchemy import text
from starlette.middleware.base import BaseHTTPMiddleware
from starlette.responses import JSONResponse

from . import service
from .db import engine
from .logging_config import log

from authz_version import CHANNEL, KEY_PREFIX, SENTINEL_KEY

KEY_TTL_SECONDS = 2 * 3600
SENTINEL_TTL_SECONDS = 90
RECONCILE_INTERVAL_SECONDS = 20
RECONCILE_WINDOW_SECONDS = 15 * 60
SCAN_OVERLAP_SECONDS = 30  # commit order != now() order for long transactions

_SET_IF_NEWER = """
local ttl = tonumber(ARGV[1])
for i = 1, #KEYS do
  local cur = redis.call('GET', KEYS[i])
  local v = tonumber(ARGV[i + 1])
  if (not cur) or tonumber(cur) < v then
    redis.call('SET', KEYS[i], ARGV[i + 1], 'EX', ttl)
  else
    redis.call('EXPIRE', KEYS[i], ttl)
  end
end
return #KEYS
"""

PUBLISH_FAILURES = Counter("authz_publish_failures_total", "Failed attempts to publish authorization versions to Redis", ["where"])
LAST_SUCCESS = Gauge("authz_publisher_last_success_timestamp_seconds", "Unix time of the last complete reconcile pass")
PUBLISHED = Counter("authz_versions_published_total", "Authorization versions written to Redis")

_SAFE = frozenset({"GET", "HEAD", "OPTIONS"})


class AuthzPublisher:
    def __init__(self, redis_client) -> None:
        self._redis = redis_client
        self._script = redis_client.register_script(_SET_IF_NEWER) if redis_client is not None else None
        self._watermark: float | None = None  # DB clock_timestamp() epoch of the last scan
        self._lock = asyncio.Lock()

    @property
    def enabled(self) -> bool:
        return self._redis is not None

    async def _scan(self, *, since_epoch: float) -> tuple[dict[str, int], float]:
        async with engine.connect() as conn:
            await service.set_bypass_rls(conn)
            rows = (
                await conn.execute(
                    text(
                        "SELECT id, authz_version, extract(epoch FROM clock_timestamp()) AS now "
                        "FROM users WHERE authz_changed_at >= to_timestamp(:since)"
                    ),
                    {"since": since_epoch},
                )
            ).all()
        now = float(rows[0].now) if rows else None
        if now is None:
            async with engine.connect() as conn:
                now = float((await conn.execute(text("SELECT extract(epoch FROM clock_timestamp())"))).scalar())
        return {str(r.id): int(r.authz_version) for r in rows}, now

    async def publish(self, versions: dict[str, int]) -> None:
        """Write the versions (never lowering one) and announce them. Raises on any Redis failure."""
        if not versions or self._script is None:
            return
        users = list(versions)
        await self._script(
            keys=[KEY_PREFIX + u for u in users],
            args=[KEY_TTL_SECONDS, *[versions[u] for u in users]],
        )
        pipe = self._redis.pipeline(transaction=False)
        for u in users:
            pipe.publish(CHANNEL, f"{u}:{versions[u]}")
        await pipe.execute()
        PUBLISHED.inc(len(users))

    async def flush_pending(self) -> None:
        """Publish everything that changed since the last scan (called by the middleware)."""
        if not self.enabled:
            return
        async with self._lock:
            since = (self._watermark if self._watermark is not None else time.time() - RECONCILE_WINDOW_SECONDS) - SCAN_OVERLAP_SECONDS
            versions, now = await self._scan(since_epoch=since)
            await self.publish(versions)
            self._watermark = now

    async def reconcile(self) -> None:
        """Republish the whole recent window, then — only then — refresh the sentinel."""
        async with self._lock:
            versions, now = await self._scan(since_epoch=time.time() - RECONCILE_WINDOW_SECONDS)
            await self.publish(versions)
            await self._redis.set(SENTINEL_KEY, str(int(now)), ex=SENTINEL_TTL_SECONDS)
            self._watermark = now
        LAST_SUCCESS.set(time.time())

    async def run(self, stop: asyncio.Event) -> None:
        while not stop.is_set():
            try:
                await self.reconcile()
            except Exception as exc:  # noqa: BLE001 - the loop must survive Redis/DB outages
                PUBLISH_FAILURES.labels("reconcile").inc()
                log.error("authz_reconcile_failed", error=str(exc))
            try:
                await asyncio.wait_for(stop.wait(), timeout=RECONCILE_INTERVAL_SECONDS)
            except asyncio.TimeoutError:
                pass


def build_publisher() -> AuthzPublisher:
    url = os.environ.get("AUTHZ_REDIS_URL") or os.environ.get("REDIS_URL", "")
    if not url:
        if os.environ.get("TB_ENV", "").strip().lower() in ("production", "prod"):
            raise RuntimeError("AUTHZ_REDIS_URL (or REDIS_URL) must be set in production")
        return AuthzPublisher(None)
    from redis import asyncio as aioredis

    return AuthzPublisher(
        aioredis.from_url(url, decode_responses=True, socket_timeout=1.0, socket_connect_timeout=1.0, health_check_interval=15)
    )


publisher = build_publisher()


class AuthzPublishMiddleware(BaseHTTPMiddleware):
    """After a successful mutating request, make the new versions visible before replying."""

    async def dispatch(self, request, call_next):
        response = await call_next(request)
        if request.method in _SAFE or response.status_code >= 400 or not publisher.enabled:
            return response
        try:
            await publisher.flush_pending()
        except Exception as exc:  # noqa: BLE001
            PUBLISH_FAILURES.labels("request").inc()
            log.error("authz_publish_failed", path=request.url.path, error=str(exc))
            close = getattr(getattr(response, "body_iterator", None), "aclose", None)
            if close is not None:
                await close()
            return JSONResponse(
                status_code=503,
                content={
                    "error": {
                        "code": "AUTHZ_PROPAGATION_PENDING",
                        "message": "the change was saved but could not be enforced everywhere yet; retry shortly",
                    }
                },
                headers={"Retry-After": "5"},
            )
        return response
