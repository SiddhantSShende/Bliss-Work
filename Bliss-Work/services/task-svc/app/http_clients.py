"""Process-wide outbound HTTP client for task-svc's calls to messaging-svc.

Why this exists
---------------
Every call site used to open its own ``async with httpx.AsyncClient(...)``.
Constructing an ``httpx.AsyncClient`` builds a fresh SSL context and loads the
CA bundle — synchronous CPU work on the event loop even when the URL is plain
``http://`` (messaging-svc is called over the internal network). Measured on
httpx 0.28.1 / CPython 3.13: ~10.5 ms per client construct-and-close, against
~0.05 ms to build a request on an existing client. Task creation and project
linking make one to several such calls per request, so each paid ≥10 ms of
loop-blocking CPU and a brand-new TCP connection for a request that is
otherwise a few milliseconds.

A single shared client removes both: no per-call SSL setup, and keep-alive
connections are reused across requests.

What stays per call
-------------------
Timeouts. The four call sites use different budgets (5 s read for lookups,
10 s for writes, 2 s connect for all), so they are passed on each request —
``client.get(..., timeout=...)`` overrides the client default — and behave
exactly as before. Auth is also per call (``X-Internal-Token`` header). The
client carries NO base_url, headers or cookies, so one request can never
inherit another's state, and nothing here is tenant-scoped.

Lifecycle
---------
Created lazily on first use inside the running loop and closed from the app
lifespan (``aclose_clients``). A client belongs to the event loop that created
it; if a different loop asks (pytest gives every test its own), the old client
is abandoned and a new one built, rather than reusing sockets bound to a dead
loop.
"""

from __future__ import annotations

import asyncio

import httpx

# Applies only where a call site does not pass its own timeout.
_DEFAULT_TIMEOUT = httpx.Timeout(5.0, connect=2.0)

_client: httpx.AsyncClient | None = None
_client_loop: asyncio.AbstractEventLoop | None = None


def messaging_client() -> httpx.AsyncClient:
    """The shared client. Must be called from inside a running event loop."""
    global _client, _client_loop
    loop = asyncio.get_running_loop()
    if _client is None or _client.is_closed or _client_loop is not loop:
        _client = httpx.AsyncClient(timeout=_DEFAULT_TIMEOUT)
        _client_loop = loop
    return _client


async def aclose_clients() -> None:
    """Close the shared client (app shutdown). Safe to call when none exists."""
    global _client, _client_loop
    client, _client, _client_loop = _client, None, None
    if client is not None and not client.is_closed:
        await client.aclose()
