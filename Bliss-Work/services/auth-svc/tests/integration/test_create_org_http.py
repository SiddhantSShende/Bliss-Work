"""POST /auth/orgs end to end over HTTP (real router + the service's error
handlers + real migrated Postgres with RLS).

What it pins: the response contract (201 session / error envelopes with the right
status and machine code), what a successful creation leaves behind (org, Owner,
org_admin membership, trial entitlement, outbox event, audit row), that a failure
at ANY step leaves nothing behind, that concurrent creations never produce a
half-built or duplicated organization, and that tenants stay isolated.

Org placement (routing mechanics) is stubbed and the JWT key is a throwaway,
exactly as in test_create_org_lockout.py; everything else is the real code.

    TEST_DATABASE_URL=postgresql://taskboard:...@host:5432/authdb_scratch \\
        python -m pytest tests/integration/test_create_org_http.py -q
"""
from __future__ import annotations

import asyncio
import json
import pathlib
import uuid

import httpx
import pytest
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from fastapi import FastAPI
from sqlalchemy import text

from app import service
from app.billing import entitlement
from app.config import settings
from app.errors import register_exception_handlers
from app.routes import auth as auth_routes
from app.routes import captcha_service as cs
from app.routing.placement import PlacementResult
from app.security import keys
from crypto import cryptor, init_cryptor

pytestmark = pytest.mark.integration

PASSWORD = "Str0ng!Passw0rd#1"
ORIGIN = {"Origin": settings.web_origin}


@pytest.fixture(autouse=True)
def _env(monkeypatch: pytest.MonkeyPatch, tmp_path: pathlib.Path):
    init_cryptor(settings)

    async def _place(conn, org_id, **_kw):
        return PlacementResult(site=settings.site_id, reason="only-candidate", alerts=())

    monkeypatch.setattr(auth_routes, "place_org", _place)
    key = tmp_path / "ed25519_private.pem"
    key.write_bytes(
        Ed25519PrivateKey.generate().private_bytes(
            encoding=serialization.Encoding.PEM,
            format=serialization.PrivateFormat.PKCS8,
            encryption_algorithm=serialization.NoEncryption(),
        )
    )
    monkeypatch.setattr(settings, "jwt_private_key_path", str(key))
    keys._load_private_key.cache_clear()
    keys._private_pem.cache_clear()


@pytest.fixture
async def engine(monkeypatch: pytest.MonkeyPatch, sa_engine):
    monkeypatch.setattr(auth_routes, "engine", sa_engine)
    monkeypatch.setattr(service, "engine", sa_engine)
    return sa_engine


@pytest.fixture
async def client(engine):
    app = FastAPI()
    register_exception_handlers(app)
    app.include_router(auth_routes.router)
    # raise_app_exceptions=False: an unhandled error must come back as the 500
    # response a client would get, not as an exception in the test.
    transport = httpx.ASGITransport(app=app, raise_app_exceptions=False)
    async with httpx.AsyncClient(transport=transport, base_url="http://auth.test") as c:
        yield c


async def _captcha() -> tuple[str, str]:
    cid = service.new_uuid()
    await cs._store.put(cid, service.sha256_bytes("AbCdEf"), settings.captcha_ttl_seconds)
    return cid, "AbCdEf"


async def _body(**over) -> dict:
    cid, val = await _captcha()
    base = {
        "orgName": "Acme " + uuid.uuid4().hex[:8],
        "email": f"founder-{uuid.uuid4().hex[:10]}@acme.io",
        "password": PASSWORD,
        "displayName": "Ada Lovelace",
        "captchaId": cid,
        "captchaValue": val,
    }
    base.update(over)
    return {k: v for k, v in base.items() if v is not ...}


async def _post(client: httpx.AsyncClient, body, **kw) -> httpx.Response:
    headers = {**ORIGIN, "content-type": "application/json", **kw.pop("headers", {})}
    content = body if isinstance(body, (bytes, str)) else json.dumps(body)
    return await client.post("/auth/orgs", content=content, headers=headers, **kw)


async def _q(engine, sql: str, **params):
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return (await conn.execute(text(sql), params)).mappings().all()


async def _footprint(engine, org_id: str) -> dict:
    """Everything creation is supposed to leave for one org."""
    one = lambda sql: _q(engine, sql, o=org_id)  # noqa: E731
    org = (await one("SELECT id, name, slug, owner_user_id, created_by FROM orgs WHERE id = :o"))
    users = await one("SELECT id, identity_id FROM users WHERE org_id = :o")
    roles = await one("SELECT ro.name FROM user_roles ur JOIN roles ro ON ro.id = ur.role_id WHERE ur.org_id = :o")
    subs = await one("SELECT plan_type, subscription_status FROM organization_subscriptions WHERE org_id = :o")
    keys_ = await one("SELECT 1 FROM org_keys WHERE org_id = :o")
    outbox = await one("SELECT payload FROM outbox WHERE payload::text LIKE '%' || :o || '%'")
    audit = await one("SELECT action FROM audit_log WHERE org_id = :o")
    return {"org": org, "users": users, "roles": [r["name"] for r in roles], "subs": subs, "keys": keys_, "outbox": outbox, "audit": [a["action"] for a in audit]}


# ── Positive ─────────────────────────────────────────────────────────────────
async def test_minimum_payload_creates_a_complete_workspace(client, engine):
    r = await _post(client, await _body(orgName="Acme Inc."))
    assert r.status_code == 201, r.text
    s = r.json()
    assert set(s) >= {"accessToken", "user", "expiresIn"} and s["user"]["orgName"] == "Acme Inc."
    assert "org_admin" in s["user"]["roles"] and s["user"]["emailVerified"] is False  # brand-new identity
    assert "refresh" in r.headers.get("set-cookie", "").lower()

    fp = await _footprint(engine, s["user"]["orgId"])
    (org,) = fp["org"]
    assert str(org["owner_user_id"]) == s["user"]["id"] == str(org["created_by"])  # creator is the Owner
    assert [str(u["id"]) for u in fp["users"]] == [s["user"]["id"]]  # exactly one membership
    assert fp["roles"] == ["org_admin"]
    assert [(x["plan_type"], x["subscription_status"]) for x in fp["subs"]] == [("trial", "TRIAL_ACTIVE")]
    assert len(fp["keys"]) == 1  # per-org data key (email/name encryption)
    assert fp["audit"] == ["org.created"]
    assert len(fp["outbox"]) >= 1  # user.created queued in the SAME transaction


async def test_all_optional_fields_and_unicode(client, engine):
    r = await _post(client, await _body(orgName="Ünïcode 日本語 Org 🚀", displayName="Zoë 山田"))
    assert r.status_code == 201, r.text
    assert r.json()["user"]["orgName"] == "Ünïcode 日本語 Org 🚀"
    assert r.json()["user"]["displayName"] == "Zoë 山田"
    (org,) = (await _footprint(engine, r.json()["user"]["orgId"]))["org"]
    assert org["slug"]  # never empty even if the name has no ASCII


async def test_surrounding_whitespace_is_trimmed_and_stored_trimmed(client, engine):
    r = await _post(client, await _body(orgName="   Padded Org   ", displayName="\tAda  "))
    assert r.status_code == 201, r.text
    assert (r.json()["user"]["orgName"], r.json()["user"]["displayName"]) == ("Padded Org", "Ada")
    (org,) = (await _footprint(engine, r.json()["user"]["orgId"]))["org"]
    assert org["name"] == "Padded Org"


async def test_sequential_duplicate_names_get_distinct_slugs(client, engine):
    name = "Dup Name " + uuid.uuid4().hex[:6]
    a = await _post(client, await _body(orgName=name))
    b = await _post(client, await _body(orgName=name))
    assert (a.status_code, b.status_code) == (201, 201)
    slugs = {r["slug"] for oid in (a.json()["user"]["orgId"], b.json()["user"]["orgId"]) for r in (await _footprint(engine, oid))["org"]}
    assert len(slugs) == 2


async def test_existing_identity_gets_a_second_workspace_with_its_own_membership(client, engine):
    email = f"multi-{uuid.uuid4().hex[:8]}@acme.io"
    first = await _post(client, await _body(email=email))
    second = await _post(client, await _body(email=email))
    assert (first.status_code, second.status_code) == (201, 201), second.text
    assert first.json()["user"]["orgId"] != second.json()["user"]["orgId"]
    ids = [(await _footprint(engine, r.json()["user"]["orgId"]))["users"][0]["identity_id"] for r in (first, second)]
    assert ids[0] == ids[1]  # one shared credential, two memberships
    assert second.json()["user"]["emailVerified"] is False or isinstance(second.json()["user"]["emailVerified"], bool)


async def test_existing_identity_with_the_wrong_password_is_401_and_creates_nothing(client, engine):
    email = f"known-{uuid.uuid4().hex[:8]}@acme.io"
    assert (await _post(client, await _body(email=email))).status_code == 201
    name = "ShouldNotExist " + uuid.uuid4().hex[:6]
    r = await _post(client, await _body(email=email, orgName=name, password="Wr0ng!Passw0rd#9"))
    assert r.status_code == 401 and r.json()["error"]["code"] == "unauthorized"
    assert await _q(engine, "SELECT 1 FROM orgs WHERE name = :n", n=name) == []


# ── Negative: every rejection has the right status AND a machine-readable code ─
@pytest.mark.parametrize("captcha", [{"captchaId": ..., "captchaValue": ...}, {"captchaValue": "WRONG1"}, {"captchaId": "no-such-id"}])
async def test_captcha_rejection_is_400_with_its_own_code(client, engine, captcha):
    name = "NoCaptcha " + uuid.uuid4().hex[:6]
    r = await _post(client, await _body(orgName=name, **captcha))
    assert r.status_code == 400
    err = r.json()["error"]
    assert (err["code"], err["message"]) == ("CAPTCHA_INVALID", "invalid or expired captcha")
    assert await _q(engine, "SELECT 1 FROM orgs WHERE name = :n", n=name) == []


async def test_unrelated_400s_do_not_claim_to_be_captcha(client):
    """A malformed value reaching Postgres is a generic 400 (`bad_request`); only
    the CAPTCHA gate may use CAPTCHA_INVALID."""
    from sqlalchemy.exc import DataError

    err = DataError("stmt", {}, Exception("22P02"))
    from app.errors import _data_error_handler

    class _R:
        state = type("S", (), {"request_id": "r"})()
        headers: dict = {}
        url = type("U", (), {"path": "/auth/orgs"})()

    resp = await _data_error_handler(_R(), err)  # type: ignore[arg-type]
    assert resp.status_code == 400 and json.loads(resp.body)["error"]["code"] == "bad_request"


async def test_unsupported_content_type_is_415(client):
    for ct in ("text/plain", "application/x-www-form-urlencoded", "multipart/form-data; boundary=x"):
        r = await client.post("/auth/orgs", content="orgName=x", headers={**ORIGIN, "content-type": ct})
        assert r.status_code == 415, ct
        assert r.json()["error"]["code"] == "UNSUPPORTED_MEDIA_TYPE"


async def test_invalid_json_is_422_json_invalid(client):
    r = await _post(client, "{bad json")
    assert r.status_code == 422
    assert r.json()["error"]["details"]["fields"][0]["type"] == "json_invalid"


async def test_cross_origin_post_is_403(client):
    r = await _post(client, await _body(), headers={"Origin": "https://evil.example"})
    assert r.status_code == 403


@pytest.mark.parametrize(
    "over, field, kind",
    [
        ({"orgName": ...}, "orgName", "missing"),
        ({"orgName": ""}, "orgName", "string_too_short"),
        ({"orgName": "    "}, "orgName", "string_too_short"),
        ({"orgName": 42}, "orgName", "string_type"),
        ({"orgName": "a" * 101}, "orgName", "string_too_long"),
        ({"orgName": "bad\u0000name"}, "orgName", "value_error"),
        ({"displayName": "line\nbreak"}, "displayName", "value_error"),
        ({"email": "ada@acme.invalid"}, "email", "value_error"),
        ({"email": "nope"}, "email", "value_error"),
        ({"password": "short"}, "password", "string_too_short"),
    ],
)
async def test_validation_failures_are_422_and_name_the_field(client, engine, over, field, kind):
    r = await _post(client, await _body(**over))
    assert r.status_code == 422, r.text
    fields = r.json()["error"]["details"]["fields"]
    assert [(f["loc"][-1], f["type"]) for f in fields] == [(field, kind)]
    assert "input" not in fields[0]  # the submitted value is never echoed back


async def test_a_weak_password_is_422_with_the_policy_message(client):
    r = await _post(client, await _body(password="alllowercase1"))
    assert r.status_code == 422 and "password" in r.json()["error"]["message"].lower()


# ── Atomicity: a failure at any step leaves NOTHING behind ───────────────────
@pytest.mark.parametrize("target", ["entitlement.create_trial", "service.build_session", "service.write_audit"])
async def test_failure_after_the_inserts_rolls_the_whole_workspace_back(client, engine, monkeypatch, target):
    mod, fn = target.split(".")
    host = {"entitlement": entitlement, "service": service}[mod]

    async def boom(*a, **k):
        raise RuntimeError("simulated failure")

    monkeypatch.setattr(host, fn, boom)
    name = "Atomic " + uuid.uuid4().hex[:8]
    email = f"atomic-{uuid.uuid4().hex[:8]}@acme.io"
    r = await _post(client, await _body(orgName=name, email=email))
    assert r.status_code == 500
    assert r.json()["error"]["code"] == "internal_error" and "simulated" not in r.text  # no leak of internals
    assert await _q(engine, "SELECT 1 FROM orgs WHERE name = :n", n=name) == []
    assert await _q(engine, "SELECT 1 FROM users WHERE email_bidx = :b", b=cryptor().blind_index(email)) == []
    assert await _q(engine, "SELECT 1 FROM identities WHERE email_bidx = :b", b=cryptor().blind_index(email)) == []
    assert await _q(engine, "SELECT 1 FROM outbox WHERE payload::text LIKE '%' || :n || '%'", n=name) == []


async def test_retry_after_a_rolled_back_attempt_succeeds_cleanly(client, engine, monkeypatch):
    name = "Retry " + uuid.uuid4().hex[:8]
    email = f"retry-{uuid.uuid4().hex[:8]}@acme.io"
    real = entitlement.create_trial

    async def boom(*a, **k):
        raise RuntimeError("transient")

    monkeypatch.setattr(entitlement, "create_trial", boom)
    assert (await _post(client, await _body(orgName=name, email=email))).status_code == 500
    monkeypatch.setattr(entitlement, "create_trial", real)
    r = await _post(client, await _body(orgName=name, email=email))
    assert r.status_code == 201, r.text
    assert len(await _q(engine, "SELECT 1 FROM orgs WHERE name = :n", n=name)) == 1


# ── Concurrency: no duplicates, no orphans ───────────────────────────────────
async def test_concurrent_creations_with_one_name_never_leave_a_partial_workspace(client, engine):
    name = "Race " + uuid.uuid4().hex[:6]
    bodies = [await _body(orgName=name) for _ in range(6)]
    results = await asyncio.gather(*[_post(client, b) for b in bodies])
    codes = sorted(r.status_code for r in results)
    assert set(codes) <= {201, 409}, codes  # a lost slug race is a clean 409, never a 500
    created = [r for r in results if r.status_code == 201]
    assert created, "at least one creation must win"
    rows = await _q(engine, "SELECT id, slug FROM orgs WHERE name = :n", n=name)
    assert len(rows) == len(created) and len({r["slug"] for r in rows}) == len(rows)
    for r in created:  # every winner is COMPLETE
        fp = await _footprint(engine, r.json()["user"]["orgId"])
        assert len(fp["users"]) == 1 and fp["roles"] == ["org_admin"] and len(fp["subs"]) == 1 and fp["org"][0]["owner_user_id"] is not None
    # and nothing was left for the losers
    orphans = await _q(engine, "SELECT o.id FROM orgs o WHERE o.name = :n AND o.owner_user_id IS NULL", n=name)
    assert orphans == []


async def test_concurrent_creations_with_different_names_all_succeed(client, engine):
    results = await asyncio.gather(*[_post(client, await _body()) for _ in range(8)])
    assert [r.status_code for r in results] == [201] * 8
    assert len({r.json()["user"]["orgId"] for r in results}) == 8


async def test_a_burst_beyond_the_signup_bound_is_refused_cleanly_and_retries_succeed(client, engine):
    """The sign-up admission class admits about 25 simultaneous creations per process (1 running + 24 queued). A bigger
    burst must degrade to the documented overload response - 503 service_overloaded + Retry-After, nothing else - and
    must leave no partial workspace; the refused callers' retry then succeeds."""
    bodies = [await _body() for _ in range(60)]
    results = await asyncio.gather(*[_post(client, b) for b in bodies])
    codes = [r.status_code for r in results]
    assert set(codes) <= {201, 503}, codes
    refused = [r for r in results if r.status_code == 503]
    assert refused, "a 60-wide burst was expected to exceed the bound (if this fails the bound was raised: update the docs)"
    for r in refused:
        assert r.json()["error"]["code"] == "service_overloaded" and r.headers["retry-after"] == "1"
    # A refusal still consumed that attempt's single-use CAPTCHA (it is checked first), so the retry carries a fresh one.
    retried = [await _post(client, await _body(orgName=b["orgName"], email=b["email"]))
               for b, r in zip(bodies, results) if r.status_code == 503]
    assert [r.status_code for r in retried] == [201] * len(retried)
    created = [r for r in results if r.status_code == 201] + retried
    assert len({r.json()["user"]["orgId"] for r in created}) == 60  # every account exactly once, no duplicates
    assert await _q(engine, "SELECT o.id FROM orgs o WHERE o.owner_user_id IS NULL") == []


# ── Tenant isolation ─────────────────────────────────────────────────────────
async def test_a_workspace_cannot_see_another_workspaces_members(client, engine):
    a = (await _post(client, await _body())).json()["user"]
    b = (await _post(client, await _body())).json()["user"]
    async with engine.begin() as conn:
        await service.set_org_guc(conn, a["orgId"])
        seen_users = {str(r.id) for r in (await conn.execute(text("SELECT id FROM users"))).all()}
        seen_orgs = {str(r.id) for r in (await conn.execute(text("SELECT id FROM orgs"))).all()}
    assert seen_users == {a["id"]} and seen_orgs == {a["orgId"]}
    assert b["id"] not in seen_users and b["orgId"] not in seen_orgs
