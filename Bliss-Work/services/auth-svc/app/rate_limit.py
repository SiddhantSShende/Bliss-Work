"""Rate limit configuration for auth-svc.

Auth endpoints are the most abuse-prone surface (credential stuffing, account
enumeration, invite spam). We limit them hard at the application layer; in
production this is layered with an edge WAF (see INFRASTRUCTURE.md).

The limiter is in-process by default (slowapi's MemoryStore). For multi-pod
deployment, point slowapi at Redis via SLOWAPI_STORAGE_URI; this still fails
open if Redis is unreachable.

── Every bucket here was one global bucket ──────────────────────────────────
The keys below are only as good as the identity they are keyed on, and both
identities were broken:

  * The IP came from `slowapi.util.get_remote_address` — i.e. the immediate
    peer — which behind our edge is Caddy on every request in the world. So
    "10 logins per minute per IP" was enforced as ten logins per minute for the
    entire platform, and being Redis-backed it did not even vary per pod.

  * The user came from `request.state.principal`, which NOTHING assigned: the
    auth dependency takes a Header and runs long after SlowAPIMiddleware has
    already picked a key. So the `user:` branch was dead code and authenticated
    traffic fell into the (single, global) IP bucket too.

Both now go through app/net.py, and PrincipalMiddleware fills request.state
before the limiter runs. The budgets below were always sized as per-caller
numbers; they are finally enforced as per-caller numbers.
"""
from __future__ import annotations

import time

from fastapi import Request
from fastapi.responses import JSONResponse
from resilient_limiter import ResilientLimiter
from slowapi.errors import RateLimitExceeded
from starlette.middleware.base import BaseHTTPMiddleware

from .config import settings
from .logging_config import log
from .net import client_ip, rate_limit_key

# NOTE: slowapi.util.get_remote_address is deliberately NOT used anywhere in
# this service. It returns request.client.host, which behind our edge is Caddy's
# address on every request — see app/net.py for the full argument. Reintroducing
# it silently turns every per-IP budget below into a single global one.

_STORAGE_OPTIONS = {"socket_timeout": 0.25, "socket_connect_timeout": 0.25}

limiter = ResilientLimiter(
    key_func=rate_limit_key,
    # default_limits applies to EVERY route via SlowAPIMiddleware. We use it
    # because the route-level @limiter.limit decorator breaks FastAPI body
    # parsing in services that use `from __future__ import annotations`
    # (pydantic 2 forward-ref resolution gets confused). Per-route caps that
    # need to differ from this global one live in middleware.py's custom
    # logic — which is also why the Go services apply per-route budgets.
    default_limits=["120/minute"],
    headers_enabled=True,  # adds X-RateLimit-{Limit,Remaining,Reset}
    # Redis storage makes the limit honest across pods; falls back to REDIS_URL
    # (so just setting that one var makes BOTH this limiter and the sensitive
    # middleware distributed), then to in-process "memory://" (per-pod).
    # Failing open keeps the service up (fails OPEN on a Redis blip) rather
    # than 500-ing every request when the store is unreachable.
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
    """Emit the canonical error envelope on 429."""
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


# ── Per-endpoint tight limits for abuse-prone auth surfaces ──────────────────
# (METHOD, path) -> (max_requests, window_seconds). Login / org-creation /
# refresh are the highest-value abuse targets (credential stuffing, signup spam,
# refresh-token grinding), so they get a far tighter per-IP budget than the
# global 120/min default. Implemented as a small middleware because slowapi's
# per-route @limiter.limit decorator breaks FastAPI body parsing under
# `from __future__ import annotations` (see module docstring). In-process per pod
# (same trade-off as the slowapi MemoryStore); back with Redis for a multi-pod
# honest limit.
_SENSITIVE_LIMITS: dict[tuple[str, str], tuple[int, int]] = {
    ("POST", "/auth/login"): (10, 60),
    # Single-credential surface (routes/super_admin.py) — no identity-level
    # lockout backstop like /auth/login has, so this per-IP budget is the
    # only throttle on guessing it. Tighter than /auth/login on purpose.
    ("POST", "/auth/super-admin/login"): (5, 60),
    ("POST", "/auth/org/ownership/transfer"): (5, 60),
    ("POST", "/auth/org/delete"): (5, 60),
    ("POST", "/auth/org/delete/cancel"): (10, 60),
    ("POST", "/auth/orgs"): (5, 60),
    ("POST", "/auth/billing/handover"): (10, 60),
    ("POST", "/auth/billing/refresh"): (6, 60),
    ("POST", "/auth/refresh"): (30, 60),
    # Email-secret flows: tight per-IP budgets so an attacker can't spray reset
    # links / grind reset tokens / spam verification resends. Per-account abuse
    # is separately bounded by single-use short-TTL tokens + prior-token
    # invalidation (see routes/account_service.py).
    ("POST", "/auth/password/forgot"): (3, 60),
    ("POST", "/auth/password/reset"): (5, 60),
    # Authenticated change-password: a current-password guessing surface
    # exactly like /auth/mfa/disable, so it gets the same tight budget (the
    # identity lockout in change_password_tx is the per-account backstop).
    ("POST", "/auth/password/change"): (5, 60),
    # Self-service account deletion (MSA-10): irreversible AND a password/second-factor guessing surface, so the same tight
    # per-IP budget as password change; the identity lockout (service.record_failed_attempts) is the per-account backstop.
    ("POST", "/auth/account/delete"): (5, 60),
    # Support form: fixed destination, so it isn't a credential-guessing
    # surface, but an authenticated endpoint that queues an outbound email
    # still needs a budget tighter than the global default or it's a spam/
    # mail-bomb vector against the one support inbox.
    ("POST", "/auth/support"): (3, 60),
    # Peek endpoint, same budget as the email-verify/invites-verify peeks
    # below — was missing here even though it's the same shape (GET, no
    # session, checks a single-use token's validity) as both.
    ("GET", "/auth/password/reset/verify"): (10, 60),
    ("POST", "/auth/email/resend"): (3, 60),
    ("POST", "/auth/email/verify"): (10, 60),
    ("GET", "/auth/email/verify/peek"): (10, 60),
    # Invite acceptance gates a password guess exactly like /auth/login does
    # (see the lockout wiring in invites_service.py's accept_invite_tx), so it
    # gets the same budget. /verify is a peek endpoint, same budget as the
    # email-verify peek above. See docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 5.
    ("POST", "/auth/invites/accept"): (10, 60),
    ("GET", "/auth/invites/verify"): (10, 60),
    # Bulk invite: up to MAX_BATCH_EMAILS invites fan out from ONE call, so the
    # global 120/min default (sized for single-item requests) is far too loose
    # here — an admin account sending a few hundred invites per batch has no
    # legitimate reason to submit more than a handful of batches in 5 minutes.
    ("POST", "/auth/invites/batch"): (5, 300),
    # Parse-only (no invite is created here), but it drives a LibreOffice
    # conversion in the doc-converter sandbox per call — bounded tighter than
    # the batch-send endpoint itself.
    ("POST", "/auth/invites/import/parse"): (10, 60),
    # MFA (Phase 7). challenge/verify is the highest-value target — a 6-digit
    # TOTP code or a backup code is exactly the kind of low-entropy secret a
    # per-IP budget exists for — so it gets the same budget as /auth/login,
    # which it gates behind. Enrollment endpoints get a lighter but still
    # present limit: they're reachable pre-session via the restricted
    # enrollment credential, so they are not otherwise behind any budget at
    # all.
    ("POST", "/auth/mfa/challenge/verify"): (10, 60),
    ("POST", "/auth/mfa/totp/enroll/confirm"): (10, 60),
    ("POST", "/auth/mfa/disable"): (5, 60),
    ("POST", "/auth/mfa/totp/backup-codes/regenerate"): (5, 60),
    # CAPTCHA generation is otherwise free (no auth, no cost to the caller),
    # so it needs its own budget or it becomes a DoS/enumeration vector in its
    # own right — see CAPTCHA_RATE_LIMIT_PER_MINUTE in config.py. Read from
    # settings (not hardcoded) like every other CAPTCHA knob.
    ("GET", "/auth/captcha"): (settings.captcha_rate_limit_per_minute, 60),
    # Admin diagnostic scan (app/admin/routes.py:scan_alerts) fans out ~6-8
    # queries across auth/telemetry/billing on every call. It's gated by
    # alerts:manage authz, not abuse-prone like the rest of this table, but it
    # has no business being called more than a few times a minute by a human
    # operator, and the global 120/minute default is far looser than that. Key
    # is IP (not principal) only because this mechanism is IP-keyed throughout;
    # see the module docstring for why that's fine here (authenticated admin
    # traffic is not NAT'd the way anonymous auth traffic can be).
    ("POST", "/admin/v1/alerts/scan"): (10, 60),
}

_MAX_BUCKETS = 100_000  # bound memory under an IP-rotating flood
_MAX_WINDOW = 60


class SensitiveRateLimitMiddleware(BaseHTTPMiddleware):
    """Per-IP fixed-window limiter for the most abuse-prone auth endpoints.

    Redis-backed when REDIS_URL/SLOWAPI_STORAGE_URI is set (honest across pods);
    otherwise an in-process dict (per-pod). On any Redis error we fall back to
    the in-process path so a Redis blip degrades to per-pod limiting rather than
    failing fully open."""

    def __init__(self, app) -> None:
        super().__init__(app)
        self._buckets: dict[tuple[str, str, str], tuple[int, float]] = {}
        self._redis = None
        uri = settings.redis_url or settings.slowapi_storage_uri
        if uri.startswith(("redis://", "rediss://")):
            try:
                import redis.asyncio as aioredis

                # Short timeouts: a slow/unreachable Redis must not pin the auth
                # hot path — we time out and fall back to the in-process limiter.
                self._redis = aioredis.from_url(
                    uri, socket_timeout=0.25, socket_connect_timeout=0.25
                )
            except Exception as exc:  # noqa: BLE001 - fall back to in-process
                log.warning("ratelimit_redis_init_failed", error=str(exc))
                self._redis = None

    async def dispatch(self, request: Request, call_next):
        rule = _SENSITIVE_LIMITS.get((request.method, request.url.path))
        if rule is None:
            return await call_next(request)
        limit, window = rule
        ip = client_ip(request)
        allowed, retry_after = await self._check(request.method, request.url.path, ip, limit, window)
        if not allowed:
            rid = request.headers.get("x-request-id") or ""
            response = JSONResponse(
                status_code=429,
                content={
                    "error": {"code": "rate_limited", "message": "too many requests", "requestId": rid}
                },
            )
            response.headers["Retry-After"] = str(retry_after)
            response.headers["X-Request-Id"] = rid
            return response
        return await call_next(request)

    async def _check(self, method: str, path: str, ip: str, limit: int, window: int) -> tuple[bool, int]:
        """Return (allowed, retry_after_seconds)."""
        if self._redis is not None:
            try:
                key = f"authrl:{method}:{path}:{ip}"
                count = await self._redis.incr(key)
                if count == 1:
                    await self._redis.expire(key, window)
                    ttl = window
                else:
                    ttl = await self._redis.ttl(key)
                    if ttl < 0:  # missing TTL (shouldn't happen) — re-arm it
                        await self._redis.expire(key, window)
                        ttl = window
                if count > limit:
                    return False, max(1, int(ttl))
                return True, 0
            except Exception as exc:  # noqa: BLE001 - degrade to in-process
                log.warning("ratelimit_redis_error", error=str(exc))
        return self._check_inprocess(method, path, ip, limit, window)

    def _check_inprocess(self, method: str, path: str, ip: str, limit: int, window: int) -> tuple[bool, int]:
        now = time.monotonic()
        key = (method, path, ip)
        count, start = self._buckets.get(key, (0, now))
        if now - start >= window:  # window elapsed: reset
            count, start = 0, now
        count += 1
        self._buckets[key] = (count, start)
        if len(self._buckets) > _MAX_BUCKETS:
            self._purge_expired(now)
        if count > limit:
            return False, max(1, int(window - (now - start)))
        return True, 0

    def _purge_expired(self, now: float) -> None:
        stale = [k for k, (_, start) in self._buckets.items() if now - start >= _MAX_WINDOW]
        for k in stale:
            self._buckets.pop(k, None)
