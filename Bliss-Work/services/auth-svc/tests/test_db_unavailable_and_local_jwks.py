"""Two availability guarantees behind the /auth/me 503 investigation
(docs/AUTH_REMEDIATION/API_503_ROOT_CAUSE_REPORT.md):

1. A database that cannot take a request is reported as an honest 503 with
   Retry-After — not a 500, and never a 401 — while genuine request/code errors
   stay 500/400 exactly as before.
2. auth-svc verifies the access tokens it issued with the public key it holds,
   not through an HTTP fetch of its own JWKS endpoint. A failing self-call can no
   longer turn every authenticated route into a 503, and nothing about token
   validation is relaxed.

No database or network: handler dispatch by exception type, and key resolution.
"""
from __future__ import annotations

import time

import httpx
import pytest
from fastapi import FastAPI, HTTPException
from sqlalchemy.exc import DataError, DBAPIError, IntegrityError, OperationalError
from sqlalchemy.exc import TimeoutError as PoolTimeoutError

from app.errors import register_exception_handlers

jwt = pytest.importorskip("jwt")
from cryptography.hazmat.primitives import serialization  # noqa: E402
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: E402


# ── 1. database unavailable -> 503 ───────────────────────────────────────────
class _PgError(Exception):
    """Stands in for an asyncpg exception: carries a SQLSTATE."""

    def __init__(self, sqlstate: str):
        super().__init__(f"pg error {sqlstate}")
        self.sqlstate = sqlstate


def _app() -> FastAPI:
    app = FastAPI()
    register_exception_handlers(app)

    def boom(path: str, exc: BaseException) -> None:
        @app.get(path)
        async def _route():  # noqa: ANN202
            raise exc

    boom("/pool", PoolTimeoutError("QueuePool limit of size 5 overflow 5 reached"))
    boom("/operational", OperationalError("SELECT 1", {}, Exception("connection refused")))
    boom("/too-many", DBAPIError("SELECT 1", {}, _PgError("53300")))
    boom("/conn-class", DBAPIError("SELECT 1", {}, _PgError("08006")))
    boom("/starting-up", DBAPIError("SELECT 1", {}, _PgError("57P03")))
    boom("/refused", ConnectionRefusedError("[Errno 111] Connect call failed"))
    # Must NOT be reported as unavailable:
    boom("/undefined-table", DBAPIError("SELECT 1", {}, _PgError("42P01")))
    boom("/unique", IntegrityError("INSERT", {}, _PgError("23505")))
    boom("/bad-uuid", DataError("SELECT", {}, _PgError("22P02")))
    boom("/runtime", RuntimeError("bug"))

    @app.get("/explicit-503")
    async def _explicit():
        raise HTTPException(503, "auth keys unavailable")

    return app


@pytest.fixture
def client():
    transport = httpx.ASGITransport(app=_app(), raise_app_exceptions=False)
    return httpx.AsyncClient(transport=transport, base_url="http://test")


@pytest.mark.parametrize("path", ["/pool", "/operational", "/too-many", "/conn-class", "/starting-up", "/refused"])
async def test_database_unavailable_is_a_503_with_retry_after(client, path):
    async with client as c:
        r = await c.get(path)
    assert r.status_code == 503, r.text
    body = r.json()
    assert body["error"]["code"] == "service_unavailable"
    assert r.headers["retry-after"] == "2"
    assert r.headers["x-request-id"] == body["error"]["requestId"]
    # Nothing about the pool, the driver or the SQL reaches the caller.
    for leak in ("QueuePool", "SELECT", "refused", "53300", "08006"):
        assert leak not in r.text


@pytest.mark.parametrize(
    ("path", "status", "code"),
    [
        ("/undefined-table", 500, "internal_error"),  # a bug in OUR query, not an outage
        ("/unique", 500, "internal_error"),
        ("/bad-uuid", 400, "bad_request"),  # the pre-existing DataError mapping is untouched
        ("/runtime", 500, "internal_error"),
    ],
)
async def test_other_database_errors_keep_their_existing_status(client, path, status, code):
    async with client as c:
        r = await c.get(path)
    assert r.status_code == status
    assert r.json()["error"]["code"] == code
    assert "retry-after" not in r.headers


async def test_an_outage_is_never_reported_as_unauthorized(client):
    async with client as c:
        statuses = {(await c.get(p)).status_code for p in ("/pool", "/operational", "/refused", "/explicit-503")}
    assert statuses == {503}


# ── 2. the issuer verifies with its own key ──────────────────────────────────
auth_dep = pytest.importorskip("app.security.auth_dep", reason="auth-svc deps not installed locally")
keys = pytest.importorskip("app.security.keys")
settings = pytest.importorskip("app.config").settings

LOCAL_KID = "local-kid-1"
PREV_KID = "local-kid-0"


def _pem_private(key: Ed25519PrivateKey) -> bytes:
    return key.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()
    )


def _pem_public(key: Ed25519PrivateKey) -> bytes:
    return key.public_key().public_bytes(
        serialization.Encoding.PEM, serialization.PublicFormat.SubjectPublicKeyInfo
    )


@pytest.fixture
def issuer(tmp_path, monkeypatch):
    """auth-svc configured with its own key, and a JWKS endpoint that is DOWN."""
    current = Ed25519PrivateKey.generate()
    previous = Ed25519PrivateKey.generate()
    (tmp_path / "private.pem").write_bytes(_pem_private(current))
    (tmp_path / "previous_public.pem").write_bytes(_pem_public(previous))
    monkeypatch.setattr(settings, "jwt_private_key_path", str(tmp_path / "private.pem"))
    monkeypatch.setattr(settings, "jwt_kid", LOCAL_KID)
    monkeypatch.setenv("JWT_PUBLIC_KEY_PATH_PREVIOUS", str(tmp_path / "previous_public.pem"))
    monkeypatch.setenv("JWT_KID_PREVIOUS", PREV_KID)
    keys._load_private_key.cache_clear()
    keys._previous_public_key.cache_clear()

    calls = {"jwks": 0}

    async def jwks_down(kid):
        calls["jwks"] += 1
        raise httpx.ConnectError("jwks unreachable")

    monkeypatch.setattr(auth_dep._jwks_cache, "get_key", jwks_down)
    yield current, previous, calls
    keys._load_private_key.cache_clear()
    keys._previous_public_key.cache_clear()


def _token(key, kid, **claims):
    now = int(time.time())
    payload = {
        "sub": "user-1",
        "org_id": "org-1",
        "iss": settings.jwt_issuer,
        "iat": now,
        "exp": now + 300,
        "roles": ["member"],
        "username": "alice",
        **claims,
    }
    return jwt.encode(payload, key, algorithm="EdDSA", headers={"kid": kid})


async def test_own_token_verifies_with_the_jwks_endpoint_down(issuer):
    current, _, calls = issuer
    principal = await auth_dep.verify_bearer(f"Bearer {_token(current, LOCAL_KID)}")
    assert principal.user_id == "user-1"
    assert calls["jwks"] == 0  # no network at all


async def test_previous_key_during_rotation_also_verifies_locally(issuer):
    _, previous, calls = issuer
    principal = await auth_dep.verify_bearer(f"Bearer {_token(previous, PREV_KID)}")
    assert principal.org_id == "org-1"
    assert calls["jwks"] == 0


async def test_local_key_does_not_skip_signature_issuer_or_expiry_checks(issuer):
    current, previous, _ = issuer
    forged = _token(previous, LOCAL_KID)  # right kid, signed by a different key
    for bad in (
        forged,
        _token(current, LOCAL_KID, iss="someone-else"),
        _token(current, LOCAL_KID, exp=int(time.time()) - 10),
    ):
        with pytest.raises(HTTPException) as e:
            await auth_dep.verify_bearer(f"Bearer {bad}")
        assert e.value.status_code == 401


async def test_unknown_kid_still_depends_on_jwks_and_is_still_a_503_when_it_is_down(issuer):
    """Tokens from some OTHER issuer's key must not become verifiable, and the
    fail-fast 503 for a genuinely unavailable keystore is unchanged."""
    current, _, calls = issuer
    with pytest.raises(HTTPException) as e:
        await auth_dep.verify_bearer(f"Bearer {_token(current, 'not-ours')}")
    assert e.value.status_code == 503
    assert calls["jwks"] == 1


def test_unreadable_key_files_fall_back_to_the_cache_instead_of_raising(tmp_path, monkeypatch):
    monkeypatch.setattr(settings, "jwt_private_key_path", str(tmp_path / "missing.pem"))
    monkeypatch.setattr(settings, "jwt_kid", LOCAL_KID)
    keys._load_private_key.cache_clear()
    assert keys.local_verification_key(LOCAL_KID) is None
    assert keys.local_verification_key(None) is None
    keys._load_private_key.cache_clear()
