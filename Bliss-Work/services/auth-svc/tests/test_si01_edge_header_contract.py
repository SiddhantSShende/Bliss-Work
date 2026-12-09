"""SI-01 (2026-12-09 audit, round 3): the header contract between the edge and the per-IP limiters.

Drives the REAL SensitiveRateLimitMiddleware (the production /auth/login budget) with the X-Forwarded-For values the edge hands
to auth-svc under each Caddy configuration. The two header shapes below were captured from the production Caddy image in an
isolated Docker lab (docs/bug-audit-2026-12/proposals/SI-01_repro.sh):

  CURRENT   Caddy appends the trusted proxy:      "<client>, 192.168.30.2"   -> hops=1 reads the PROXY
  PROPOSED  header_up X-Forwarded-For {client_ip}: "<client>"                -> hops=1 reads the CLIENT

So with the current edge every anonymous caller shares ONE login bucket; with the proposed edge each caller has their own.
These tests pin what the SERVICE does with each shape. They do not test Caddy itself — that is the lab script's job — and
they pass today: the service is correct, the edge shape is what changes.
"""
from __future__ import annotations

import asyncio

import pytest
from starlette.requests import Request
from starlette.responses import Response

from app import rate_limit
from app.rate_limit import _SENSITIVE_LIMITS, SensitiveRateLimitMiddleware

PROXY = "192.168.30.2"
LIMIT, _WINDOW = _SENSITIVE_LIMITS[("POST", "/auth/login")]


def _req(xff: str | None) -> Request:
    headers = [(b"x-forwarded-for", xff.encode())] if xff is not None else []
    return Request({
        "type": "http", "method": "POST", "path": "/auth/login", "raw_path": b"/auth/login", "headers": headers,
        "query_string": b"", "client": ("172.20.0.9", 4242), "server": ("t", 80), "scheme": "http",
    })


def _login(mw: SensitiveRateLimitMiddleware, xff: str | None) -> int:
    async def ok(_r: Request) -> Response:
        return Response(status_code=200)

    return asyncio.run(mw.dispatch(_req(xff), ok)).status_code


@pytest.fixture
def mw(monkeypatch: pytest.MonkeyPatch) -> SensitiveRateLimitMiddleware:
    monkeypatch.setattr(rate_limit.settings, "trusted_proxy_hops", 1, raising=False)  # prod: TRUSTED_PROXY_HOPS=1
    monkeypatch.setattr(rate_limit.time, "monotonic", lambda: 1_000.0)               # freeze the window
    return SensitiveRateLimitMiddleware(app=None)


def test_proposed_edge_shape_gives_every_client_its_own_login_budget(mw: SensitiveRateLimitMiddleware) -> None:
    for _ in range(LIMIT):
        assert _login(mw, "198.51.100.10") == 200            # client A uses its whole budget
    assert _login(mw, "198.51.100.10") == 429                # ...and is limited
    assert _login(mw, "198.51.100.20") == 200                # client B is untouched
    assert _login(mw, "203.0.113.77") == 200                 # as is client C


def test_current_edge_shape_collapses_all_clients_into_the_proxy_bucket(mw: SensitiveRateLimitMiddleware) -> None:
    """The SI-01 failure, as a characterisation test: with "<client>, <proxy>" the key is the proxy for everyone."""
    for _ in range(LIMIT):
        assert _login(mw, f"198.51.100.10, {PROXY}") == 200  # one anonymous caller burns the budget...
    assert _login(mw, f"198.51.100.20, {PROXY}") == 429      # ...and a DIFFERENT, innocent client is locked out
    assert _login(mw, f"203.0.113.77, {PROXY}") == 429


def test_the_proposed_edge_does_not_let_a_client_rotate_a_spoofed_header_to_escape_its_budget(
    mw: SensitiveRateLimitMiddleware,
) -> None:
    """Caddy REPLACES the header (lab-verified for both nginx behaviours), so the service only ever sees the real address.
    If a spoofed prefix did reach the service, the LAST entry — the real one — is still what is keyed on."""
    for i in range(LIMIT):
        assert _login(mw, f"10.{i}.0.1, 198.51.100.10") == 200   # a different forged leading entry every time
    assert _login(mw, "10.99.0.1, 198.51.100.10") == 429


def test_a_missing_header_falls_back_to_the_peer_rather_than_failing_open(mw: SensitiveRateLimitMiddleware) -> None:
    for _ in range(LIMIT):
        assert _login(mw, None) == 200
    assert _login(mw, None) == 429
