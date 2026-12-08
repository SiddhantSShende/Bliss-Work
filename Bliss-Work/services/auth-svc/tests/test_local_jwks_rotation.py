"""Key rotation and old-token verification for the local (issuer-side) verifier
(docs/AUTH_REMEDIATION/API_503_ROOT_CAUSE_REPORT.md, "Key rotation").

Uses the REAL signer (`mint_access_token`) and the REAL verifier (`verify_bearer`);
only the JWKS HTTP fetch is replaced, so every assertion about "no network" and
"falls back" is observable. Key files are generated per test.
"""
from __future__ import annotations

import time

import httpx
import pytest

jwt = pytest.importorskip("jwt")
keys = pytest.importorskip("app.security.keys", reason="auth-svc deps not installed locally")
auth_dep = pytest.importorskip("app.security.auth_dep")
settings = pytest.importorskip("app.config").settings
HTTPException = pytest.importorskip("fastapi").HTTPException
from cryptography.hazmat.primitives import serialization  # noqa: E402
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: E402

KID_A, KID_B = "key-A", "key-B"


def _write_private(path, key):
    path.write_bytes(
        key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption())
    )


def _write_public(path, key):
    path.write_bytes(
        key.public_key().public_bytes(serialization.Encoding.PEM, serialization.PublicFormat.SubjectPublicKeyInfo)
    )


class Env:
    """Re-points the signer/verifier at a (current, previous) key configuration,
    the way a deploy with different env/files would."""

    def __init__(self, tmp_path, monkeypatch):
        self.tmp, self.mp = tmp_path, monkeypatch
        self.keys = {KID_A: Ed25519PrivateKey.generate(), KID_B: Ed25519PrivateKey.generate()}
        self.jwks_calls: list[str] = []
        self.jwks_mode = "down"  # "down" | "reachable-without-key"

        async def fake_get_key(kid):
            self.jwks_calls.append(kid)
            if self.jwks_mode == "down":
                raise httpx.ConnectError("jwks unreachable")
            return None  # the endpoint answered and does not publish this kid

        monkeypatch.setattr(auth_dep._jwks_cache, "get_key", fake_get_key)

    def configure(self, *, current: str, previous: str | None):
        _write_private(self.tmp / f"{current}.pem", self.keys[current])
        self.mp.setattr(settings, "jwt_private_key_path", str(self.tmp / f"{current}.pem"))
        self.mp.setattr(settings, "jwt_kid", current)
        if previous:
            _write_public(self.tmp / f"{previous}.pub", self.keys[previous])
            self.mp.setenv("JWT_PUBLIC_KEY_PATH_PREVIOUS", str(self.tmp / f"{previous}.pub"))
            self.mp.setenv("JWT_KID_PREVIOUS", previous)
        else:
            self.mp.delenv("JWT_PUBLIC_KEY_PATH_PREVIOUS", raising=False)
            self.mp.delenv("JWT_KID_PREVIOUS", raising=False)
        for fn in (keys._load_private_key, keys._private_pem, keys._previous_public_jwk, keys._previous_public_key):
            fn.cache_clear()

    def mint(self) -> str:
        token, _ttl = keys.mint_access_token(user_id="user-1", org_id="org-1", roles=["member"], username="alice")
        return token


@pytest.fixture
def env(tmp_path, monkeypatch):
    e = Env(tmp_path, monkeypatch)
    yield e
    for fn in (keys._load_private_key, keys._private_pem, keys._previous_public_jwk, keys._previous_public_key):
        fn.cache_clear()


async def _verify(token: str):
    return await auth_dep.verify_bearer(f"Bearer {token}")


def test_every_key_the_jwks_endpoint_publishes_is_resolved_locally_and_is_the_same_key(env):
    env.configure(current=KID_B, previous=KID_A)
    published = keys.jwks()["keys"]
    assert {k["kid"] for k in published} == {KID_A, KID_B}  # two ACTIVE verification keys, not one
    for jwk in published:
        local = keys.local_verification_key(jwk["kid"])
        assert local is not None
        assert keys._jwk_from_public(local, jwk["kid"]) == jwk  # byte-identical to what the endpoint serves


def test_nothing_the_endpoint_does_not_publish_is_resolved_locally(env):
    env.configure(current=KID_B, previous=None)
    assert {k["kid"] for k in keys.jwks()["keys"]} == {KID_B}
    assert keys.local_verification_key(KID_A) is None
    assert keys.local_verification_key("never-heard-of-it") is None
    assert keys.local_verification_key("") is None


async def test_rotation_timeline_old_tokens_keep_verifying_until_the_previous_key_is_retired(env):
    # 1. steady state: A signs.
    env.configure(current=KID_A, previous=None)
    old_token = env.mint()
    assert jwt.get_unverified_header(old_token)["kid"] == KID_A
    assert (await _verify(old_token)).user_id == "user-1"

    # 2. rollover deploy: B signs, A is published as the previous key.
    env.configure(current=KID_B, previous=KID_A)
    new_token = env.mint()
    assert jwt.get_unverified_header(new_token)["kid"] == KID_B
    assert (await _verify(old_token)).user_id == "user-1"  # issued before the rotation, still valid
    assert (await _verify(new_token)).user_id == "user-1"
    assert env.jwks_calls == []  # both, with the JWKS endpoint unreachable

    # 3. follow-up deploy retires A: its tokens stop verifying.
    env.configure(current=KID_B, previous=None)
    assert (await _verify(new_token)).user_id == "user-1"
    env.jwks_mode = "reachable-without-key"
    with pytest.raises(HTTPException) as gone:
        await _verify(old_token)
    assert gone.value.status_code == 401  # a retired key is a 401, never accepted
    env.jwks_mode = "down"
    with pytest.raises(HTTPException) as down:
        await _verify(old_token)
    assert down.value.status_code == 503  # unknown kid + keystore down: unchanged fail-fast


async def test_a_token_signed_by_the_wrong_key_under_a_published_kid_is_rejected(env):
    env.configure(current=KID_B, previous=KID_A)
    forged = jwt.encode(
        {"sub": "u", "org_id": "o", "iss": settings.jwt_issuer, "iat": int(time.time()), "exp": int(time.time()) + 60},
        env.keys[KID_A],  # A's key...
        algorithm="EdDSA",
        headers={"kid": KID_B},  # ...claiming B's kid
    )
    with pytest.raises(HTTPException) as e:
        await _verify(forged)
    assert e.value.status_code == 401


async def test_unreadable_previous_key_does_not_break_current_key_verification(env, tmp_path):
    env.configure(current=KID_B, previous=KID_A)
    (tmp_path / f"{KID_A}.pub").unlink()  # the previous key file vanished
    keys._previous_public_key.cache_clear()
    assert (await _verify(env.mint())).user_id == "user-1"  # current is unaffected
    assert keys.local_verification_key(KID_A) is None  # previous degrades to "unknown", not an exception


async def test_unreadable_current_key_falls_back_to_the_published_keys_instead_of_crashing(env, tmp_path):
    env.configure(current=KID_B, previous=None)
    token = env.mint()
    (tmp_path / f"{KID_B}.pem").unlink()
    keys._load_private_key.cache_clear()
    assert keys.local_verification_key(KID_B) is None
    env.jwks_mode = "down"
    with pytest.raises(HTTPException) as e:
        await _verify(token)
    assert e.value.status_code == 503  # falls back to the cache path exactly as before this change


def test_previous_kid_equal_to_current_publishes_and_resolves_one_key(env):
    env.configure(current=KID_B, previous=KID_B)
    assert [k["kid"] for k in keys.jwks()["keys"]] == [KID_B]
    assert keys.local_verification_key(KID_B) is not None


async def test_a_token_without_a_kid_is_rejected_not_matched_to_the_only_key(env):
    env.configure(current=KID_B, previous=None)
    token = jwt.encode(
        {"sub": "u", "org_id": "o", "iss": settings.jwt_issuer, "iat": int(time.time()), "exp": int(time.time()) + 60},
        env.keys[KID_B],
        algorithm="EdDSA",
    )
    with pytest.raises(HTTPException) as e:
        await _verify(token)
    assert e.value.status_code == 401
