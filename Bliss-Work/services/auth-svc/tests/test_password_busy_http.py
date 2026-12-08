"""A saturated password-hashing bulkhead is a retryable 503, never a credential failure.

Wired through the real exception handlers so the HTTP contract (status, code, Retry-After, request id,
no internals) is what clients actually see.
"""
from __future__ import annotations

import httpx
import pytest
from fastapi import FastAPI

pw = pytest.importorskip("app.security.passwords", reason="auth-svc deps not installed locally")
from app.errors import register_exception_handlers  # noqa: E402

pytestmark = pytest.mark.asyncio


def _client():
    app = FastAPI()
    register_exception_handlers(app)

    @app.get("/busy")
    async def busy():
        raise pw.PasswordHashingBusy("queue_full")

    @app.get("/timeout")
    async def timeout():
        raise pw.PasswordHashingBusy("wait_timeout")

    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app, raise_app_exceptions=False), base_url="http://t")


@pytest.mark.parametrize("path", ["/busy", "/timeout"])
async def test_busy_is_503_service_overloaded_with_retry_after(path):
    async with _client() as c:
        r = await c.get(path)
    assert r.status_code == 503
    body = r.json()["error"]
    assert body["code"] == "service_overloaded"
    assert r.headers["retry-after"] == "1"
    assert r.headers["x-request-id"] == body["requestId"]


async def test_busy_does_not_look_like_a_login_verdict_or_leak_internals():
    async with _client() as c:
        r = await c.get("/busy")
    assert r.status_code not in (401, 403, 429)
    for leak in ("argon2", "queue_full", "bulkhead", "thread", "semaphore"):
        assert leak not in r.text.lower()
