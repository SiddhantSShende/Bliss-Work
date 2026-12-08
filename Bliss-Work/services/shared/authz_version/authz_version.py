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

Organization suspension (AEIV billing). auth-svc also publishes ``orgsusp:{orgId}``
(value ``1``, short TTL, refreshed every reconcile pass) for every organization
whose subscription is SUSPENDED / DELETION_PENDING / DELETED. The key rides in the
SAME MGET as the user version — no extra round trip — and is trusted on exactly
the same terms (an absent key means "not suspended" only while the sentinel is
present). A flagged organization is refused with 403 ``organization_suspended``
for every role, except that a service built with ``allow_admins=True`` (auth-svc,
for the subscription page; notification-svc, for billing notices) lets owners and
administrators through. ``super_admin`` is never affected.

Decision (identical in every service; Go twin: services/shared/authzver):

  claim ``av`` older than Redis                     -> StaleAuthorization (401)
  claim ``av`` missing/invalid (non-super-admin)    -> StaleAuthorization (401)
  Redis unreachable or sentinel missing:
      token holds org_admin, or method is not safe  -> AuthzUnavailable (503), FAIL CLOSED
      otherwise (member token, GET/HEAD/OPTIONS)    -> allowed, counted as ``degraded_allow``

WHY the check failed is recorded precisely (metric ``result`` suffix and the ``reason`` log field), because
"Redis is down" and "this process is too busy to read Redis' answer" need opposite responses:

  redis_unreachable   connection refused/reset, DNS, pool refusal      -> Redis (or the network) is down
  redis_timeout       the call timed out while this event loop was responsive  -> Redis is slow
  service_overloaded  the call timed out because THIS process's event loop was starved
                      (the timer fired late). Redis is not implicated and is NOT marked down.
  sentinel_missing / corrupt_version  as before

All of them are fail-CLOSED for privileged requests exactly as before; only the diagnosis and the fail-fast
window differ. The window is armed by a failure of Redis itself (the first two), and never re-armed by calls
that were merely refused because of it, so a recovered Redis is probed again one window later even under
steady traffic (this matches the Go twin and rust-services' ProbeAfterWindow policy).

The only fallback is therefore an ordinary member's read, bounded by the token's
own expiry — the pre-existing guarantee. Stale ADMINISTRATIVE power never
survives a Redis problem. ``super_admin`` tokens belong to no ``users`` row and
carry no version; they are not revocable this way and are passed through.
"""
from __future__ import annotations

import asyncio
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
ORG_KEY_PREFIX = "orgsusp:"
ORG_CHANNEL = "orgsusp:changed"  # payload "<orgId>:1" (suspended) or "<orgId>:0" (restored)
SENTINEL_KEY = "authz:ready"
CHANNEL = "authz:changed"
SAFE_METHODS = frozenset({"GET", "HEAD", "OPTIONS"})
PRIVILEGED_ROLES = frozenset({"org_admin"})
# Socket/connect timeout for the guard's own Redis client, and the slack beyond it after which a
# timeout is attributed to a starved event loop rather than to Redis (see AuthzGuard._classify).
REDIS_OP_TIMEOUT_S = 0.25
LATE_TIMER_SLACK_S = 0.1


class AuthzError(Exception):
    status_code = 401
    code = "stale_authorization"
    # Seconds a client should wait before retrying; None = not a transient condition. Services that
    # build their HTTP response from this error may emit it as ``Retry-After``.
    retry_after: int | None = None

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


class StaleAuthorization(AuthzError):
    """The token was minted before the holder's authorization last changed."""

    status_code = 401
    code = "stale_authorization"


class OrgSuspended(AuthzError):
    """The organization's subscription is suspended: its members are locked out."""

    status_code = 403
    code = "organization_suspended"


class AuthzUnavailable(AuthzError):
    """Authorization freshness cannot be established and the request is privileged."""

    status_code = 503
    code = "authorization_unavailable"
    retry_after = 1


def is_production(environment: str) -> bool:
    return (environment or "").strip().lower() in ("production", "prod")


def guard_from_env(service: str, *, allow_admins: bool = False) -> "AuthzGuard":
    """The guard every service builds at import time: ``AUTHZ_REDIS_URL`` (else
    ``REDIS_URL``) and ``TB_ENV`` straight from the environment, so a service
    needs no new setting to adopt it."""
    import os

    return build_guard(
        os.environ.get("AUTHZ_REDIS_URL") or os.environ.get("REDIS_URL", ""),
        environment=os.environ.get("TB_ENV", "development"),
        service=service,
        allow_admins=allow_admins,
    )


def build_guard(url: str, *, environment: str, service: str, allow_admins: bool = False) -> "AuthzGuard":
    """Create the guard from settings. An unset URL is a startup failure in
    production (a service that cannot see revocations must not run), and an
    explicit disabled guard elsewhere so dev/test stacks without Redis work."""
    if not url:
        if is_production(environment):
            raise RuntimeError("AUTHZ_REDIS_URL (or REDIS_URL) must be set in production: authorization revocation needs Redis")
        return AuthzGuard(None, service=service, allow_admins=allow_admins)
    from redis import asyncio as aioredis

    client = aioredis.from_url(
        url,
        decode_responses=True,
        socket_timeout=REDIS_OP_TIMEOUT_S,
        socket_connect_timeout=REDIS_OP_TIMEOUT_S,
        health_check_interval=15,
    )
    return AuthzGuard(client, service=service, allow_admins=allow_admins, redis_op_timeout=REDIS_OP_TIMEOUT_S)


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
        allow_admins: bool = False,
        redis_op_timeout: float = REDIS_OP_TIMEOUT_S,
        overload_probe: Callable[[], bool] | None = None,
    ) -> None:
        self._allow_admins = allow_admins
        self._redis_op_timeout = redis_op_timeout
        # Optional: returns True while this process is overloaded (e.g. event-loop lag above a
        # threshold). Combined with the late-timer heuristic; either one attributes a timeout to us.
        self.overload_probe = overload_probe
        self._down_reason = "redis_unreachable"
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

        now = self._clock()
        if now < self._down_until:
            # Inside the fail-fast window: refuse (or degrade) without touching Redis, and WITHOUT
            # re-arming the window - otherwise steady traffic would keep a recovered Redis "down".
            return self._degraded(strict, self._down_reason, None)
        try:
            sentinel, current, org_flag = await self._redis.mget(
                SENTINEL_KEY, KEY_PREFIX + sub, ORG_KEY_PREFIX + str(claims.get("org_id") or "-")
            )
        except Exception as exc:  # noqa: BLE001 - any Redis failure is "cannot establish freshness"
            reason = self._classify(exc, self._clock() - now)
            if reason != "service_overloaded":
                # Only a failure of Redis itself opens the window. A timeout caused by this process
                # being too busy proves nothing about Redis, and opening the window would turn one
                # slow event-loop tick into a second of refusals for every request.
                self._down_until = self._clock() + self._fail_fast
                self._down_reason = reason
            return self._degraded(strict, reason, exc)
        if sentinel is None:
            return self._degraded(strict, "sentinel_missing", None)
        try:
            if current is not None and av < int(current):
                self._count("stale")
                raise StaleAuthorization("stale_version")
        except ValueError:
            return self._degraded(strict, "corrupt_version", None)
        if org_flag is not None and not (self._allow_admins and "org_admin" in roles):
            self._count("org_suspended")
            raise OrgSuspended("organization_suspended")
        self._count("ok")

    def _classify(self, exc: BaseException, elapsed: float) -> str:
        """Why did the Redis call fail? See the module docstring for the three outcomes."""
        timed_out = isinstance(exc, (asyncio.TimeoutError, TimeoutError))
        if not timed_out:
            try:
                from redis.exceptions import TimeoutError as RedisTimeout

                timed_out = isinstance(exc, RedisTimeout)
            except Exception:  # pragma: no cover - redis always present when a guard exists
                pass
        if not timed_out:
            return "redis_unreachable"
        # A genuine Redis timeout fires at ~redis_op_timeout. If it fired much later, the event loop
        # was not running: the reply was probably already in the socket buffer.
        late = elapsed > self._redis_op_timeout + LATE_TIMER_SLACK_S
        probe = self.overload_probe
        try:
            busy = bool(probe()) if probe is not None else False
        except Exception:  # noqa: BLE001 - a broken probe must not change the decision
            busy = False
        return "service_overloaded" if (late or busy) else "redis_timeout"

    async def org_suspended(self, org_id: str) -> bool:
        """For code paths with no JWT (signed links, background workers): is this
        organization flagged? Fails OPEN on any Redis problem (the commercial
        control must not take a healthy org down when Redis blips) and says so in
        the metrics; the JWT paths above keep their own stricter posture."""
        if self._redis is None or not org_id:
            return False
        try:
            return (await self._redis.get(ORG_KEY_PREFIX + str(org_id))) is not None
        except Exception:  # noqa: BLE001
            self._count("org_flag_unavailable")
            return False

    async def suspended_orgs(self) -> list[str]:
        """Every organization currently flagged, for background workers that sweep
        ACROSS organizations and must leave suspended ones alone (their rows stay
        untouched and are picked up after renewal). Excluding them in the query
        itself, rather than skipping rows after fetching, means a suspended org's
        backlog can never crowd the healthy ones out of a LIMITed batch. Fails OPEN
        (empty list) on any Redis problem, like ``org_suspended``."""
        if self._redis is None:
            return []
        try:
            return [k[len(ORG_KEY_PREFIX):] async for k in self._redis.scan_iter(match=ORG_KEY_PREFIX + "*", count=500)]
        except Exception:  # noqa: BLE001
            self._count("org_flag_unavailable")
            return []

    def _degraded(self, strict: bool, reason: str, exc: BaseException | None) -> None:
        if strict:
            self._count("fail_closed_" + reason)
            raise AuthzUnavailable(reason) from exc
        self._count("degraded_allow_" + reason)
