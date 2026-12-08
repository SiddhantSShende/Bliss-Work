"""APPLICATION logs (structlog + stdlib, at DEBUG) must never contain the single-use token a GET route receives.

Complements tests/test_log_redaction.py, which covers uvicorn's access log: here the real app is driven
in-process, so only what the application itself logs is captured. The tokens are well-formed but unknown,
which exercises the "invalid link" path that is easiest to get wrong (logging the offending value).
"""
from __future__ import annotations

import logging
import uuid

import pytest

pytestmark = pytest.mark.integration

ROUTES = [
    "/auth/password/reset/verify",
    "/auth/invites/verify",
    "/auth/email/verify/peek",
]


@pytest.mark.parametrize("path", ROUTES)
async def test_application_logs_never_contain_the_token(path, monkeypatch, sa_engine, caplog, capfd):
    import httpx

    from app.main import app
    from app.routes import email_verify, invites, password_reset

    for mod in (email_verify, invites, password_reset):
        monkeypatch.setattr(mod, "engine", sa_engine)

    token = "tok-" + uuid.uuid4().hex + "-" + uuid.uuid4().hex
    caplog.set_level(logging.DEBUG)
    capfd.readouterr()  # drop anything printed while importing the app
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
        resp = await client.get(path, params={"token": token})
    assert resp.status_code < 500, resp.text

    out, err = capfd.readouterr()
    # The test's own HTTP client logs the URL it requested ("HTTP Request: GET ...?token=..."). That is the
    # caller's log, not the server's, so it is excluded; everything the application emitted is kept.
    server_records = [r.getMessage() for r in caplog.records if not r.name.startswith(("httpx", "httpcore"))]
    everything = "\n".join([*server_records, out, err])
    assert not any(r.name.startswith("uvicorn.access") for r in caplog.records)  # in-process: no server access log
    assert token not in everything
    assert token[:12] not in everything  # a truncated prefix would still be a leak
