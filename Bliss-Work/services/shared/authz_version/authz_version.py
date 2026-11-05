"""Stale-authorization rejection shared by every service that verifies auth-svc JWTs.

An access token embeds the holder's roles for up to its TTL (300 s), so a
demoted, suspended or removed person keeps their old powers until it expires.
auth-svc therefore keeps a monotonically increasing ``authz_version`` per user
(``users.authz_version``, bumped by database triggers on every role, status or
ownership change and on security-sensitive session revocation), stamps it into
the token as the ``av`` claim, and publishes the CURRENT value to Redis. This
module is the one place every Python service decides what to do with the pair.

Redis layout (written only by auth-svc, see app/authz_publish.py):

  ``authz:v:{userId}``  latest version for a user that changed recently (2 h TTL)
  ``authz:ready``       sentinel, refreshed every ~20 s by auth-svc AFTER it has
                        republished every user changed in the last 15 minutes

The sentinel is what makes an empty key trustworthy. A missing user key means
"unchanged" ONLY while the sentinel is present; a flushed or replaced Redis loses
the sentinel, so it can never silently re-validate a revoked token.

Decision (identical in every service; Go twin: services/shared/authzver):

  claim ``av`` older than Redis                     -> StaleAuthorization (401)
  claim ``av`` missing/invalid (non-super-admin)    -> StaleAuthorization (401)
  Redis unreachable or sentinel missing:
      token holds org_admin, or method is not safe  -> AuthzUnavailable (503), FAIL CLOSED
      otherwise (member token, GET/HEAD/OPTIONS)    -> allowed, counted as ``degraded_allow``

The only fallback is therefore an ordinary member's read, bounded by the token's
own expiry — the pre-existing guarantee. Stale ADMINISTRATIVE power never
survives a Redis problem. ``super_admin`` tokens belong to no ``users`` row and
carry no version; they are not revocable this way and are passed through.
"""
from __future__ import annotations

import time
from typing import Callable, Mapping

try:  # metrics are optional: a service without prometheus_client still works
    from prometheus_client import Counter

    _CHECKS = Counter(
        "authz_check_total", "Authorization-version checks by outcome", ["service", "result"]
    )
except Exception:  # pragma: no cover - exercised only where prometheus_client is absent
    _CHECKS = None

KEY_PREFIX = "authz:v:"
SENTINEL_KEY = "authz:ready"
CHANNEL = "authz:changed"
SAFE_METHODS = frozenset({"GET", "HEAD", "OPTIONS"})
PRIVILEGED_ROLES = frozenset({"org_admin"})


class AuthzError(Exception):
    status_code = 401
    code = "stale_authorization"

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


class StaleAuthorization(AuthzError):
    """The token was minted before the holder's authorization last changed."""

    status_code = 401
    code = "stale_authorization"


class AuthzUnavailable(AuthzError):
    """Authorization freshness cannot be established and the request is privileged."""

    status_code = 503
    code = "authorization_unavailable"


def is_production(environment: str) -> bool:
    return (environment or "").strip().lower() in ("production", "prod")


def guard_from_env(service: str) -> "AuthzGuard":
    """The guard every service builds at import time: ``AUTHZ_REDIS_URL`` (else
    ``REDIS_URL``) and ``TB_ENV`` straight from the environment, so a service
    needs no new setting to adopt it."""
    import os

    return build_guard(
        os.environ.get("AUTHZ_REDIS_URL") or os.environ.get("REDIS_URL", ""),
        environment=os.environ.get("TB_ENV", "development"),
        service=service,
    )


def build_guard(url: str, *, environment: str, service: str) -> "AuthzGuard":
    """Create the guard from settings. An unset URL is a startup failure in
    production (a service that cannot see revocations must not run), and an
    explicit disabled guard elsewhere so dev/test stacks without Redis work."""
    if not url:
        if is_production(environment):
            raise RuntimeError("AUTHZ_REDIS_URL (or REDIS_URL) must be set in production: authorization revocation needs Redis")
        return AuthzGuard(None, service=service)
    from redis import asyncio as aioredis

    client = aioredis.from_url(
        url,
        decode_responses=True,
        socket_timeout=0.25,
        socket_connect_timeout=0.25,
        health_check_interval=15,
    )
    return AuthzGuard(client, service=service)


class AuthzGuard:
    """``await guard.check(claims, method)`` after the JWT signature verified."""

    def __init__(
        self,
        redis,
        *,
        service: str = "unknown",
        fail_fast_seconds: float = 1.0,
        require_claim: bool = True,
        clock: Callable[[], float] = time.monotonic,
    ) -> None:
        self._redis = redis
        self._service = service
        self._fail_fast = fail_fast_seconds
        self._require_claim = require_claim
        self._clock = clock
        self._down_until = 0.0

    @property
    def enabled(self) -> bool:
        return self._redis is not None

    def _count(self, result: str) -> None:
        if _CHECKS is not None:
            _CHECKS.labels(self._service, result).inc()

    async def check(self, claims: Mapping, method: str) -> None:
        roles = claims.get("roles") or []
        if "super_admin" in roles:
            return
        if self._redis is None:
            return  # explicitly disabled (non-production only; see build_guard)
        av = claims.get("av")
        if not isinstance(av, int) or isinstance(av, bool) or av < 1:
            if self._require_claim:
                self._count("missing_av")
                raise StaleAuthorization("missing_av")
            av = 0
        strict = any(r in PRIVILEGED_ROLES for r in roles) or (method or "POST").upper() not in SAFE_METHODS
        sub = str(claims.get("sub") or "")
        if not sub:
            raise StaleAuthorization("missing_sub")

        try:
            if self._clock() < self._down_until:
                raise ConnectionError("authz redis marked down")
            sentinel, current = await self._redis.mget(SENTINEL_KEY, KEY_PREFIX + sub)
        except Exception as exc:  # noqa: BLE001 - any Redis failure is "cannot establish freshness"
            self._down_until = self._clock() + self._fail_fast
            return self._degraded(strict, "redis_unreachable", exc)
        if sentinel is None:
            return self._degraded(strict, "sentinel_missing", None)
        try:
            if current is not None and av < int(current):
                self._count("stale")
                raise StaleAuthorization("stale_version")
        except ValueError:
            return self._degraded(strict, "corrupt_version", None)
        self._count("ok")

    def _degraded(self, strict: bool, reason: str, exc: BaseException | None) -> None:
        if strict:
            self._count("fail_closed_" + reason)
            raise AuthzUnavailable(reason) from exc
        self._count("degraded_allow_" + reason)
