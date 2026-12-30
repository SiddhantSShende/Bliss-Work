"""Overload protection and event-loop health for auth-svc.

Duplicated in task-svc/app/overload.py on purpose (services stay independently deployable).

Why this exists
---------------
auth-svc serves every request on ONE asyncio event loop. Measured under load, the loop was saturated at
~50-65 req/s; past that, requests queued without bound, latencies went to tens of seconds, and anything that
needed the loop in time (notably the authorization check's 250 ms Redis read) failed. Two controls:

* ``AdmissionControlMiddleware`` bounds the number of requests in flight. A request over the bound is
  refused at once with ``503 service_overloaded`` + ``Retry-After`` - cheap for the server, immediate for
  the caller, and it keeps the requests already admitted fast. There is deliberately NO waiting queue:
  a queue only converts overload into latency, and the HTTP server's own accept backlog plus the
  caller's timeout already provide the only buffering that is safe.
* ``LoopLagMonitor`` measures how late the loop wakes a timer. That is the direct symptom of starvation,
  exported as a metric and used by the authorization guard to classify timeouts honestly.

Health, readiness and metrics endpoints are never refused: an overloaded pod must stay observable.
"""
from __future__ import annotations

import asyncio
import json
import time
import uuid
from collections import deque
from typing import Any

from prometheus_client import Counter, Gauge, Histogram

SERVICE = "auth-svc"

_INFLIGHT = Gauge(
    "http_inflight_requests", "Requests currently being served (admitted)", ["service"], multiprocess_mode="livesum"
)
_REJECTED = Counter(
    "overload_rejected_total", "Requests refused by overload protection", ["service", "reason"]
)
_LAG = Gauge(
    "event_loop_lag_seconds", "Worst event-loop wake-up delay over the last 5 seconds", ["service"],
    multiprocess_mode="livemax",
)
_LAG_HIST = Histogram(
    "event_loop_lag_observed_seconds",
    "Event-loop wake-up delay samples (50 ms timer)",
    ["service"],
    buckets=(0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0),
)

_DECISIONS = Counter(
    "admission_decisions_total",
    "Admission decisions of the in-flight bound, by traffic class (priority = login/session paths, normal = the rest)",
    ["service", "class", "decision"],
)


def record_rejection(reason: str, service: str = SERVICE) -> None:
    """Count a request refused for a capacity reason (``max_inflight``, ``db_pool`` ...)."""
    _REJECTED.labels(service, reason).inc()


EXEMPT_PATHS = frozenset({"/healthz", "/readyz", "/metrics"})


class LoopLagMonitor:
    """Samples event-loop scheduling delay with a 50 ms timer."""

    def __init__(self, *, service: str = SERVICE, interval: float = 0.05, threshold: float = 0.1) -> None:
        self._service = service
        self._interval = interval
        self._threshold = threshold
        self._samples: deque[tuple[float, float]] = deque()  # (monotonic time, lag)
        self._task: asyncio.Task | None = None

    def start(self) -> None:
        if self._task is None or self._task.done():
            self._task = asyncio.get_running_loop().create_task(self._run(), name="loop-lag-monitor")

    async def stop(self) -> None:
        if self._task is not None:
            self._task.cancel()
            try:
                await self._task
            except (asyncio.CancelledError, Exception):  # noqa: BLE001
                pass
            self._task = None

    async def _run(self) -> None:
        loop = asyncio.get_running_loop()
        expected = loop.time() + self._interval
        while True:
            await asyncio.sleep(self._interval)
            now = loop.time()
            lag = max(0.0, now - expected)
            mono = time.monotonic()
            self._samples.append((mono, lag))
            while self._samples and mono - self._samples[0][0] > 5.0:
                self._samples.popleft()
            _LAG_HIST.labels(self._service).observe(lag)
            _LAG.labels(self._service).set(max(l for _, l in self._samples))
            expected = loop.time() + self._interval

    def recent_max(self, window: float = 1.0) -> float:
        cutoff = time.monotonic() - window
        return max((l for t, l in self._samples if t >= cutoff), default=0.0)

    def is_overloaded(self) -> bool:
        """True when the loop has recently been slow to wake a timer."""
        return self.recent_max(1.0) > self._threshold


loop_lag = LoopLagMonitor()


class AdmissionControlMiddleware:
    """Refuse requests beyond ``max_inflight`` with 503 + Retry-After (no queue).

    Optional login priority: with ``priority_reserve`` > 0, the last ``priority_reserve`` of the ``max_inflight``
    places are kept for ``priority_paths`` (sign-in and session continuity: login, /auth/me, /auth/refresh). Every
    other path is refused once ``max_inflight - priority_reserve`` requests are in flight, priority paths only at
    ``max_inflight``. The TOTAL bound, the absence of a queue and memory use are unchanged; only WHO is refused first
    changes under saturation. ``priority_reserve`` = 0 (the default) is exactly the previous behaviour.
    """

    def __init__(
        self,
        app,
        *,
        max_inflight: int,
        service: str = SERVICE,
        retry_after: int = 1,
        priority_reserve: int = 0,
        priority_paths: frozenset[str] = frozenset(),
    ) -> None:
        self.app = app
        self.max_inflight = max_inflight
        # never reserve the whole bound: ordinary traffic must keep at least one place
        self._reserve = max(0, min(priority_reserve, max_inflight - 1)) if max_inflight > 0 else 0
        self._priority_paths = priority_paths
        self._service = service
        self._retry_after = str(retry_after)
        self._inflight = 0
        _INFLIGHT.labels(service).set(0)

    @property
    def inflight(self) -> int:
        return self._inflight

    async def __call__(self, scope: dict[str, Any], receive, send) -> None:
        if scope["type"] != "http" or self.max_inflight <= 0 or scope.get("path") in EXEMPT_PATHS:
            await self.app(scope, receive, send)
            return
        priority = scope.get("path") in self._priority_paths
        if self._inflight >= self.max_inflight:
            _REJECTED.labels(self._service, "max_inflight").inc()
            _DECISIONS.labels(self._service, "priority" if priority else "normal", "rejected").inc()
            await self._reject(scope, send)
            return
        if self._reserve and not priority and self._inflight >= self.max_inflight - self._reserve:
            _REJECTED.labels(self._service, "max_inflight_reserve").inc()
            _DECISIONS.labels(self._service, "normal", "rejected_reserve").inc()
            await self._reject(scope, send)
            return
        _DECISIONS.labels(self._service, "priority" if priority else "normal", "admitted").inc()
        self._inflight += 1
        _INFLIGHT.labels(self._service).set(self._inflight)
        try:
            await self.app(scope, receive, send)
        finally:
            self._inflight -= 1
            _INFLIGHT.labels(self._service).set(self._inflight)

    async def _reject(self, scope: dict[str, Any], send) -> None:
        rid = ""
        for k, v in scope["headers"]:
            if k == b"x-request-id":
                # Echoed back in a header and a JSON body: keep printable ASCII only (no control
                # characters, no 8-bit bytes), then let json.dumps do the string escaping.
                rid = "".join(c for c in v.decode("latin-1")[:128] if " " <= c <= "~")
                break
        rid = rid or uuid.uuid4().hex
        body = json.dumps(
            {
                "error": {
                    "code": "service_overloaded",
                    "message": "service is temporarily overloaded, retry shortly",
                    "requestId": rid,
                }
            },
            separators=(",", ":"),
        ).encode()
        await send(
            {
                "type": "http.response.start",
                "status": 503,
                "headers": [
                    (b"content-type", b"application/json"),
                    (b"content-length", str(len(body)).encode()),
                    (b"retry-after", self._retry_after.encode()),
                    (b"x-request-id", rid.encode("latin-1", "ignore")),
                ],
            }
        )
        await send({"type": "http.response.body", "body": body})
