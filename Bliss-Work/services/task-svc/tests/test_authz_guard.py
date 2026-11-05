"""verify_bearer rejects a token older than the holder's last authorization
change, using a REAL Redis (AUTHZ_TEST_REDIS_URL; default the scratch one) and a
really signed JWT. Same file in every service that verifies auth-svc tokens."""
import os
import time

import jwt
import pytest
import pytest_asyncio
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from fastapi import HTTPException
from redis import asyncio as aioredis

from app import auth
from app.config import settings
from authz_version import SENTINEL_KEY, AuthzGuard

URL = os.environ.get("AUTHZ_TEST_REDIS_URL", "redis://127.0.0.1:55445/0")
pytestmark = pytest.mark.asyncio


@pytest_asyncio.fixture
async def env(monkeypatch):
    r = aioredis.from_url(URL, decode_responses=True, socket_timeout=0.3, socket_connect_timeout=0.3)
    await r.flushdb()
    await r.set(SENTINEL_KEY, "1", ex=90)
    priv = Ed25519PrivateKey.generate()

    async def fake_key(_kid):
        return priv.public_key()

    monkeypatch.setattr(auth, "get_key", fake_key)
    monkeypatch.setattr(auth, "_authz_guard", AuthzGuard(r, service="test"))
    yield r, priv
    await r.flushdb()
    await r.aclose()


def mint(priv, *, roles=("member",), av=1, sub="user-1"):
    now = int(time.time())
    claims = {"sub": sub, "org_id": "org-1", "roles": list(roles), "username": "u", "iss": settings.jwt_issuer, "iat": now, "exp": now + 300}
    if av is not None:
        claims["av"] = av
    return "Bearer " + jwt.encode(claims, priv, algorithm="EdDSA", headers={"kid": "k"})


async def test_current_token_is_accepted(env):
    _, priv = env
    p = await auth.verify_bearer(mint(priv), "GET")
    assert p.user_id == "user-1"


async def test_stale_token_is_rejected_with_401_for_every_method(env):
    r, priv = env
    await r.set("authz:v:user-1", 5)
    for m in ("GET", "POST"):
        with pytest.raises(HTTPException) as e:
            await auth.verify_bearer(mint(priv, av=4, roles=("org_admin",)), m)
        assert (e.value.status_code, e.value.detail) == (401, "stale_authorization")
    await auth.verify_bearer(mint(priv, av=5), "GET")


async def test_missing_version_claim_is_rejected(env):
    _, priv = env
    with pytest.raises(HTTPException) as e:
        await auth.verify_bearer(mint(priv, av=None), "GET")
    assert e.value.status_code == 401


async def test_flushed_redis_fails_closed_for_admin_and_writes_only(env):
    r, priv = env
    await r.flushdb()
    with pytest.raises(HTTPException) as e:
        await auth.verify_bearer(mint(priv, roles=("org_admin",)), "GET")
    assert (e.value.status_code, e.value.detail) == (503, "authorization_unavailable")
    with pytest.raises(HTTPException):
        await auth.verify_bearer(mint(priv), "POST")
    await auth.verify_bearer(mint(priv), "GET")  # the one documented fallback


async def test_unreachable_redis_fails_closed_for_admin(env, monkeypatch):
    _, priv = env
    dead = aioredis.from_url("redis://127.0.0.1:1/0", decode_responses=True, socket_timeout=0.2, socket_connect_timeout=0.2)
    monkeypatch.setattr(auth, "_authz_guard", AuthzGuard(dead, service="test"))
    with pytest.raises(HTTPException) as e:
        await auth.verify_bearer(mint(priv, roles=("org_admin",)), "GET")
    assert e.value.status_code == 503
