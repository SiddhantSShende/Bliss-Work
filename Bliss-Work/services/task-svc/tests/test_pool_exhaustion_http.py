"""DB pool exhaustion is a fast, retryable 503 (not a 500, not a hang), with nothing internal leaked."""
from __future__ import annotations

import httpx
import pytest
from fastapi import FastAPI
from sqlalchemy.exc import TimeoutError as PoolTimeoutError

from app.errors import register_exception_handlers

pytestmark = pytest.mark.asyncio


def _client():
    app = FastAPI()
    register_exception_handlers(app)

    @app.get("/pool")
    async def pool():
        raise PoolTimeoutError("QueuePool limit of size 5 overflow 5 reached, connection timed out, timeout 5.00")

    @app.get("/bug")
    async def bug():
        raise RuntimeError("bug")

    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app, raise_app_exceptions=False), base_url="http://t")


async def test_pool_timeout_is_503_service_overloaded_with_retry_after():
    async with _client() as c:
        r = await c.get("/pool")
    assert r.status_code == 503
    body = r.json()["error"]
    assert body["code"] == "service_overloaded"
    assert r.headers["retry-after"] == "1"
    assert r.headers["x-request-id"] == body["requestId"]
    for leak in ("QueuePool", "overflow", "5.00"):
        assert leak not in r.text


async def test_unrelated_exceptions_are_still_500():
    async with _client() as c:
        r = await c.get("/bug")
    assert r.status_code == 500
