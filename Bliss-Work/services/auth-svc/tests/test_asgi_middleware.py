"""Pure-ASGI middleware conversion: same observable behaviour as the BaseHTTPMiddleware versions.

Covers the properties other code and clients depend on: every response (including errors and
short-circuits) carries X-Request-Id and the security headers, an inbound request id is honoured,
the id is visible to handlers through request.state, and PrincipalMiddleware never rejects (it only
identifies - rejection stays with the route dependencies).
"""
from __future__ import annotations

import httpx
import pytest
from fastapi import FastAPI, HTTPException, Request

from app.middleware import PrincipalMiddleware, RequestIDMiddleware, SecurityHeadersMiddleware

pytestmark = pytest.mark.asyncio


def _client():
    app = FastAPI()
    app.add_middleware(PrincipalMiddleware)
    app.add_middleware(RequestIDMiddleware)
    app.add_middleware(SecurityHeadersMiddleware)

    @app.get("/echo")
    async def echo(request: Request):
        return {"rid": request.state.request_id, "principal": request.state.principal is not None}

    @app.get("/teapot")
    async def teapot():
        raise HTTPException(418, "short and stout")

    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app, raise_app_exceptions=False), base_url="http://t")


async def test_request_id_is_generated_exposed_to_handlers_and_returned():
    async with _client() as c:
        r = await c.get("/echo")
    assert r.status_code == 200
    assert r.headers["x-request-id"] == r.json()["rid"] and len(r.json()["rid"]) >= 16


async def test_inbound_request_id_is_honoured():
    async with _client() as c:
        r = await c.get("/echo", headers={"X-Request-Id": "trace-me-123"})
    assert r.headers["x-request-id"] == "trace-me-123" == r.json()["rid"]


async def test_security_headers_are_present_on_success_and_on_error_responses():
    async with _client() as c:
        ok = await c.get("/echo")
        err = await c.get("/teapot")
        missing = await c.get("/nope")
    for r in (ok, err, missing):
        assert r.headers["x-content-type-options"] == "nosniff"
        assert "x-request-id" in r.headers


async def test_an_invalid_or_absent_token_is_not_rejected_by_the_identification_layer():
    async with _client() as c:
        none = await c.get("/echo")
        bad = await c.get("/echo", headers={"Authorization": "Bearer not-a-jwt"})
    assert none.status_code == bad.status_code == 200
    assert none.json()["principal"] is False and bad.json()["principal"] is False
