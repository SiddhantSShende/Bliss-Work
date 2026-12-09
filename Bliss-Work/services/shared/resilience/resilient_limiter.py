"""A slowapi ``Limiter`` whose storage failures fail OPEN, correctly, and fall back to a local limiter.

WHY THIS EXISTS (RL-01, round 4)
  Every Python service configured ``Limiter(..., swallow_errors=True, headers_enabled=True)`` behind
  ``SlowAPIMiddleware`` and believed that made a Redis outage "fail open". It does not, in slowapi 0.1.9:

    1. ``Limiter.__evaluate_limits`` sets ``request.state.view_rate_limit`` only AFTER ``limiter.hit()`` returns.
    2. ``hit()`` raises when Redis is down/frozen; ``swallow_errors`` logs "Failed to rate limit. Swallowing
       error" and returns normally, so the attribute is never set.
    3. ``SlowAPIMiddleware.dispatch`` then runs the real handler and afterwards reads
       ``request.state.view_rate_limit`` to add X-RateLimit-* headers -> ``AttributeError`` -> HTTP 500.

  Result: the endpoint's side effects HAPPEN and the caller is told it failed (they retry -> duplicates), for
  EVERY request on EVERY service, for as long as the store is unreachable. The outage of an optional
  dependency became a full outage of the API, i.e. the opposite of the comment next to ``swallow_errors``.

WHAT THIS DOES
  * ``hit/test/get_window_stats/clear`` go to the real (Redis) strategy while it works, unchanged.
  * A storage failure (redis/OS/timeout/limits StorageError - and ONLY those) trips a small breaker:
    for ``open_seconds`` the call is answered by an in-process fixed-window limiter instead
    (per-process, so a fleet is allowed ~N x the budget while Redis is down - degraded, not unlimited).
  * While the breaker is open Redis is not touched at all, so a frozen Redis costs one socket timeout per
    ``open_seconds`` instead of one per request (the limiter is synchronous and runs ON the event loop).
  * After ``open_seconds`` exactly one caller probes Redis; success closes the breaker, failure re-opens it.
  * Any other exception (a bug in a key function, a malformed limit...) is NOT caught here.  ``swallow_errors``
    is left False so such a bug surfaces BEFORE the handler runs instead of being logged and then crashing
    the response.
  * Nothing here touches authentication or authorization: it only decides how many requests per window
    one key may make.
"""
from __future__ import annotations

import logging
import threading
import time
from typing import Callable

from limits.errors import StorageError
from limits.storage import MemoryStorage
from slowapi import Limiter

try:  # redis-py is present wherever a redis:// limiter is configured; keep this import optional
    from redis.exceptions import RedisError as _RedisError
except Exception:  # pragma: no cover - redis not installed (memory:// only deployments)
    _RedisError = StorageError  # type: ignore[assignment,misc]

log = logging.getLogger("resilient_limiter")

# The complete list of "the store is unavailable" signals. OSError covers ConnectionError/TimeoutError/socket.timeout.
STORAGE_UNAVAILABLE: tuple[type[BaseException], ...] = (StorageError, _RedisError, OSError)


class FailOpenStrategy:
    """Wraps a ``limits`` rate-limit strategy with a breaker + in-process fallback. Thread-safe."""

    def __init__(
        self,
        primary,
        fallback,
        *,
        open_seconds: float = 5.0,
        clock: Callable[[], float] = time.monotonic,
    ) -> None:
        self._primary = primary
        self._fallback = fallback
        self._open_seconds = float(open_seconds)
        self._clock = clock
        self._lock = threading.Lock()
        self._open_until = 0.0  # breaker open while clock() < this
        self._tripped = False  # True from first failure until a probe succeeds
        self._probing = False  # a single caller is testing the primary
        self.trips = 0  # observable counters (tests, diagnostics)
        self.fallback_calls = 0

    # -- state ----------------------------------------------------------------------------------------------
    @property
    def degraded(self) -> bool:
        return self._tripped

    def _use_primary(self) -> tuple[bool, bool]:
        """(use_primary, is_probe)."""
        with self._lock:
            if not self._tripped:
                return True, False
            if self._clock() < self._open_until or self._probing:
                return False, False
            self._probing = True
            return True, True

    def _trip(self, exc: BaseException) -> None:
        with self._lock:
            first = not self._tripped
            self._tripped = True
            self._open_until = self._clock() + self._open_seconds
            self._probing = False
            if first:
                self.trips += 1
        if first:
            log.warning(
                "rate-limit store unavailable (%s: %s): failing OPEN to an in-process limiter for %.1fs windows",
                type(exc).__name__,
                exc,
                self._open_seconds,
            )

    def _recovered(self) -> None:
        with self._lock:
            was = self._tripped
            self._tripped = False
            self._probing = False
            self._open_until = 0.0
        if was:
            log.warning("rate-limit store reachable again: distributed limiting restored")

    # -- delegation -----------------------------------------------------------------------------------------
    def _call(self, name: str, *args, **kwargs):
        use_primary, probe = self._use_primary()
        if use_primary:
            try:
                result = getattr(self._primary, name)(*args, **kwargs)
            except STORAGE_UNAVAILABLE as exc:
                self._trip(exc)
            except BaseException:
                if probe:
                    with self._lock:
                        self._probing = False
                raise
            else:
                if self._tripped:
                    self._recovered()
                return result
        self.fallback_calls += 1
        return getattr(self._fallback, name)(*args, **kwargs)

    def hit(self, item, *identifiers, cost: int = 1) -> bool:
        return self._call("hit", item, *identifiers, cost=cost)

    def test(self, item, *identifiers, cost: int = 1) -> bool:
        return self._call("test", item, *identifiers, cost=cost)

    def get_window_stats(self, item, *identifiers):
        return self._call("get_window_stats", item, *identifiers)

    def clear(self, item, *identifiers) -> None:
        # clear() is an administrative reset: never let it blow up a request path
        try:
            self._call("clear", item, *identifiers)
        except STORAGE_UNAVAILABLE:  # pragma: no cover - _call already handles; kept for non-wrapped backends
            pass


class ResilientLimiter(Limiter):
    """Drop-in ``slowapi.Limiter``: same constructor, but storage outages degrade to a local limiter.

    ``swallow_errors`` is forced to False on purpose (see module docstring). The wrapper is installed lazily
    around whatever strategy slowapi built, so ``strategy=``, ``storage_uri=`` and ``storage_options=`` keep working.
    """

    def __init__(self, *args, breaker_open_seconds: float = 5.0, **kwargs) -> None:
        kwargs["swallow_errors"] = False
        super().__init__(*args, **kwargs)
        primary = self._limiter
        self._resilient = FailOpenStrategy(
            primary, type(primary)(MemoryStorage()), open_seconds=breaker_open_seconds
        )

    @property
    def limiter(self):  # type: ignore[override]
        # slowapi's own property switches to its in-memory fallback only when explicitly configured; we are always wrapped.
        return self._resilient

    @property
    def failopen(self) -> FailOpenStrategy:
        return self._resilient
