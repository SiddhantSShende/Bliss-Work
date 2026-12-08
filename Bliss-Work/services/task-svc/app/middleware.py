"""HTTP middleware for task-svc — mirrors auth-svc/app/middleware.py.

See the docstring in auth-svc for design notes. We duplicate (instead of
importing across services) to keep services independently deployable.

These are plain ASGI middleware, not ``BaseHTTPMiddleware`` subclasses. Every ``BaseHTTPMiddleware`` layer
wraps the downstream app in an extra task plus a pair of in-memory streams per request; with four layers
that was ~10% of the service's CPU (profiled under load) for no behavioural benefit. Behaviour is unchanged:
same headers, same ``request.state`` keys, same status codes.
"""
from __future__ import annotations

import uuid
from typing import Any

import structlog
from starlette.datastructures import MutableHeaders

HEADER_REQUEST_ID = "X-Request-Id"

# Max request body (bytes). Mirrors the Go services' `mw.MaxBytes(1<<20)`. JSON
# auth/task payloads are tiny, so this bounds a memory/CPU DoS from an oversized
# body. Clients (fetch/axios/browsers) always send Content-Length for a JSON body,
# so the header check is the effective control; a chunked body with no length is
# additionally bounded by the reverse-proxy body limit in prod.
MAX_BODY_BYTES = 1 << 20  # 1 MiB


class BodySizeLimitMiddleware:
    """Reject requests whose declared Content-Length exceeds the cap with 413."""

    def __init__(self, app, max_bytes: int = MAX_BODY_BYTES) -> None:
        self.app = app
        self.max_bytes = max_bytes

    async def __call__(self, scope: dict[str, Any], receive, send) -> None:
        if scope["type"] == "http":
            for k, v in scope["headers"]:
                if k == b"content-length":
                    try:
                        too_big = int(v) > self.max_bytes
                    except ValueError:
                        await _plain(send, 400, "invalid content-length")
                        return
                    if too_big:
                        await _plain(send, 413, "request entity too large")
                        return
                    break
        await self.app(scope, receive, send)


async def _plain(send, status: int, message: str) -> None:
    body = message.encode("ascii")
    await send(
        {
            "type": "http.response.start",
            "status": status,
            "headers": [
                (b"content-type", b"text/plain; charset=utf-8"),
                (b"content-length", str(len(body)).encode()),
            ],
        }
    )
    await send({"type": "http.response.body", "body": body})

SECURITY_HEADERS = {
    "Strict-Transport-Security": "max-age=31536000; includeSubDomains",
    "X-Content-Type-Options": "nosniff",
    "X-Frame-Options": "DENY",
    "Referrer-Policy": "strict-origin-when-cross-origin",
    "Permissions-Policy": "camera=(), microphone=(), geolocation=()",
    "Content-Security-Policy": "default-src 'none'; frame-ancestors 'none'",
}


class RequestIDMiddleware:
    """Stamp X-Request-Id on the response, in structlog's context and in ``request.state.request_id``."""

    def __init__(self, app) -> None:
        self.app = app

    async def __call__(self, scope: dict[str, Any], receive, send) -> None:
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return
        rid = ""
        for k, v in scope["headers"]:
            if k == b"x-request-id":
                rid = v.decode("latin-1")
                break
        if not rid or len(rid) > 128:
            rid = uuid.uuid4().hex
        scope.setdefault("state", {})["request_id"] = rid
        structlog.contextvars.bind_contextvars(request_id=rid)

        async def send_with_id(message) -> None:
            if message["type"] == "http.response.start":
                MutableHeaders(scope=message)[HEADER_REQUEST_ID] = rid
            await send(message)

        try:
            await self.app(scope, receive, send_with_id)
        finally:
            structlog.contextvars.unbind_contextvars("request_id")


class SecurityHeadersMiddleware:
    """Set OWASP-recommended response headers on every response (never overriding one already set)."""

    _RAW = [(k.lower().encode("latin-1"), v.encode("latin-1")) for k, v in SECURITY_HEADERS.items()]

    def __init__(self, app) -> None:
        self.app = app

    async def __call__(self, scope: dict[str, Any], receive, send) -> None:
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return

        async def send_with_headers(message) -> None:
            if message["type"] == "http.response.start":
                present = {k for k, _ in message["headers"]}
                message["headers"] = list(message["headers"]) + [h for h in self._RAW if h[0] not in present]
            await send(message)

        await self.app(scope, receive, send_with_headers)


class PrincipalMiddleware:
    """Verify the bearer token once, before anything needs to know who it is.

    ── Why this is middleware and not (only) a dependency ───────────────────
    The rate limiter buckets by user when it can and by IP otherwise, and it
    runs in SlowAPIMiddleware.dispatch() — which is strictly BEFORE FastAPI
    resolves any dependency. The limiter's `user:` branch therefore read a
    `request.state.principal` that nothing had ever assigned, so every request,
    authenticated or not, fell through to the IP bucket — and that bucket was
    itself global (see app/net.py).

    Verifying here fixes the ordering and costs nothing net: `require_principal`
    reuses what this stores, so a token is verified once per request, not twice.

    ── It must never reject ─────────────────────────────────────────────────
    A missing, malformed or expired token leaves `request.state.principal`
    unset and the request continues. Authorization stays entirely with
    `require_principal`, which produces the canonical 401 with the right error
    envelope on routes that need it — and public routes (health, metrics) keep
    working, which they would not if this refused anything.
    """

    def __init__(self, app) -> None:
        self.app = app

    async def __call__(self, scope: dict[str, Any], receive, send) -> None:
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return
        auth = None
        for k, v in scope["headers"]:
            if k == b"authorization":
                auth = v.decode("latin-1")
                break
        state = scope.setdefault("state", {})
        if auth and auth.lower().startswith("bearer "):
            # Lazy import: auth.py pulls in httpx and the JWKS cache, and
            # importing it at module scope would create a cycle.
            from .auth import verify_bearer

            try:
                state["principal"] = await verify_bearer(auth, scope["method"])
            except Exception:  # noqa: BLE001 — identity is best-effort here
                state["principal"] = None
        else:
            state["principal"] = None
        await self.app(scope, receive, send)
