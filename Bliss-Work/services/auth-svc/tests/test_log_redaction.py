"""Single-use secrets in a GET query string must not reach the access log (see app/log_redaction.py)."""
from __future__ import annotations

import io
import logging
import threading
import time
import urllib.request

import pytest

from app import log_redaction
from app.log_redaction import REDACTED, RedactSensitiveQuery, redact_target

SECRET = "s3cr3t-Tok_EN-0123456789abcdef"


@pytest.mark.parametrize(
    "target, expected",
    [
        (f"/auth/password/reset/verify?token={SECRET}", f"/auth/password/reset/verify?token={REDACTED}"),
        (f"/auth/invites/verify?token={SECRET}&lang=en", f"/auth/invites/verify?token={REDACTED}&lang=en"),
        (f"/x?lang=en&token={SECRET}", f"/x?lang=en&token={REDACTED}"),
        (f"/x?TOKEN={SECRET}", f"/x?TOKEN={REDACTED}"),  # name match is case-insensitive
        (f"/x?%74oken={SECRET}", f"/x?%74oken={REDACTED}"),  # an encoded NAME is decoded before matching
        (f"/x?token={SECRET}&token={SECRET}", f"/x?token={REDACTED}&token={REDACTED}"),  # repeated
        (f"/x?access_token={SECRET}&code={SECRET}", f"/x?access_token={REDACTED}&code={REDACTED}"),
        (f"/x?token={SECRET}#frag", f"/x?token={REDACTED}#frag"),
        ("/x?token=", f"/x?token={REDACTED}"),  # empty value still normalised
        ("/health", "/health"),  # no query: unchanged
        ("/x?page=2&sort=name", "/x?page=2&sort=name"),  # nothing sensitive: unchanged
        ("/x?tokenizer=abc", "/x?tokenizer=abc"),  # only exact names, not prefixes
        ("/x?token", "/x?token"),  # a bare name has no value to leak
    ],
)
def test_redact_target(target: str, expected: str):
    out = redact_target(target)
    assert out == expected
    assert SECRET not in out


def _record(*args) -> logging.LogRecord:
    return logging.LogRecord("uvicorn.access", logging.INFO, __file__, 1, '%s - "%s %s HTTP/%s" %d', args, None)


def test_filter_rewrites_only_string_args_and_never_drops_the_record():
    flt = RedactSensitiveQuery()
    rec = _record("127.0.0.1:5000", "GET", f"/auth/email/verify/peek?token={SECRET}&a=1", "1.1", 200)
    assert flt.filter(rec) is True
    assert rec.args == ("127.0.0.1:5000", "GET", f"/auth/email/verify/peek?token={REDACTED}&a=1", "1.1", 200)
    assert SECRET not in rec.getMessage()
    assert "/auth/email/verify/peek" in rec.getMessage() and "200" in rec.getMessage()  # still diagnosable


def test_filter_tolerates_records_without_args():
    rec = logging.LogRecord("uvicorn.access", logging.INFO, __file__, 1, "plain message", None, None)
    assert RedactSensitiveQuery().filter(rec) is True
    assert rec.getMessage() == "plain message"


@pytest.fixture
def clean_access_logger():
    logger = logging.getLogger(log_redaction.ACCESS_LOGGER)
    saved = list(logger.filters)
    for f in saved:
        if isinstance(f, RedactSensitiveQuery):
            logger.removeFilter(f)
    yield logger
    for f in list(logger.filters):
        if isinstance(f, RedactSensitiveQuery):
            logger.removeFilter(f)
    for f in saved:
        logger.addFilter(f)


def test_install_is_idempotent_and_configure_logging_installs_it(clean_access_logger, monkeypatch):
    from app import logging_config

    monkeypatch.setattr(logging_config, "_configure_shared_logging", lambda level: None)
    logging_config.configure_logging("info")
    logging_config.configure_logging("info")
    assert sum(isinstance(f, RedactSensitiveQuery) for f in clean_access_logger.filters) == 1


async def _hello_app(scope, receive, send):
    if scope["type"] == "http":
        await send({"type": "http.response.start", "status": 200, "headers": [(b"content-type", b"text/plain")]})
        await send({"type": "http.response.body", "body": b"ok"})


def _wait_for(buf: io.StringIO, needle: str, seconds: float = 3.0) -> str:
    end = time.time() + seconds
    while time.time() < end:
        if needle in buf.getvalue():
            break
        time.sleep(0.05)
    return buf.getvalue()


def test_a_real_uvicorn_access_log_never_contains_the_token(clean_access_logger):
    """End to end against the REAL uvicorn access logger: request 1 is made BEFORE the filter is installed
    (negative control: the harness must see the secret there), request 2 AFTER (it must not)."""
    import uvicorn

    # Same order as production: uvicorn configures its logging first, the app configures ours afterwards.
    config = uvicorn.Config(_hello_app, host="127.0.0.1", port=0, log_level="info", lifespan="off")
    buf = io.StringIO()
    handler = logging.StreamHandler(buf)
    handler.setFormatter(logging.Formatter("%(message)s"))
    clean_access_logger.addHandler(handler)
    server = uvicorn.Server(config)
    thread = threading.Thread(target=server.run, daemon=True)
    thread.start()
    try:
        deadline = time.time() + 10
        while not server.started and time.time() < deadline:
            time.sleep(0.05)
        assert server.started, "uvicorn did not start"
        port = server.servers[0].sockets[0].getsockname()[1]

        before = "BEFORE-" + SECRET
        urllib.request.urlopen(f"http://127.0.0.1:{port}/auth/password/reset/verify?token={before}&x=1").read()
        assert before in _wait_for(buf, "/auth/password/reset/verify"), "negative control: the unfiltered log should show it"

        log_redaction.install_access_log_redaction()
        for path in ("/auth/password/reset/verify", "/auth/invites/verify", "/auth/email/verify/peek"):
            tok = f"AFTER-{path.split('/')[-1]}-{SECRET}"
            urllib.request.urlopen(f"http://127.0.0.1:{port}{path}?token={tok}&x=1").read()
            out = _wait_for(buf, f"{path}?token={REDACTED}")
            assert tok not in out, f"token for {path} reached the access log"
            assert f"{path}?token={REDACTED}&x=1" in out  # path and other params are preserved
        assert not any(SECRET in line for line in buf.getvalue().splitlines() if "AFTER-" in line)
    finally:
        server.should_exit = True
        thread.join(timeout=10)
        clean_access_logger.removeHandler(handler)
