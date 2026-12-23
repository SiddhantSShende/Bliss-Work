"""The invitation -> second factor -> organization switch journey, over HTTP, against a REAL migrated
Postgres with RLS. Regression tests for the incident where an invited person (an identity that already had
two-factor authentication enrolled in another organization) was shown "Invite expired" after accepting,
and then "incorrect code" for every code they entered while switching organizations.

What was wrong, and what these tests pin:

  * The invitation was NOT expired: it was accepted (the membership existed) but answered with an MFA
    challenge for the org that owns the enrolled factor. The page treated every "not valid" and every error
    as "expired", and a returning visit to the (now accepted) link said so. -> typed reasons on verify and on
    the 400, `joinedOrgId` on the challenge, a bounded idempotent replay of the acceptance.
  * `POST /auth/mfa/challenge/verify` answered 403 ORG_SUSPENDED because the Bearer sent with it belonged to
    the (suspended-by-trial-expiry) org being LEFT, and the suspended-org middleware allowlisted the switch but
    not the challenge that completes it. The page printed every failure as "incorrect code". -> allowlisted,
    and wrong codes / replayed codes / expired sessions now carry their own `code`.
  * An enrollment started with a pending token while a Bearer was also present enrolled the Bearer's user.

Real: routers, exception handlers, origin guard, Principal + SuspendedOrg middleware, Argon2, the service
layer, the JWT signer and local verifier, TOTP (pyotp), Postgres + RLS. Stubbed: org placement, the CAPTCHA
store, the Redis-backed "is this org suspended" lookup (a set the test controls), and the TOTP clock (one seam,
`mfa_service._now`, so steps can be crossed without sleeping).
"""
from __future__ import annotations

import json
import pathlib
import uuid
from datetime import datetime, timedelta, timezone
from urllib.parse import parse_qs, urlsplit

import asyncpg
import httpx
import pyotp
import pytest
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from fastapi import FastAPI
from sqlalchemy import text

from app import service
from app.billing.suspension import SuspendedOrgMiddleware
from app.config import settings
from app.errors import register_exception_handlers
from app.middleware import PrincipalMiddleware
from app.routes import auth as auth_routes
from app.routes import captcha_service as cs
from app.routes import invites as invites_routes
from app.routes import mfa_challenge as mfa_challenge_routes
from app.routes import mfa_service
from app.routes import mfa_totp as mfa_totp_routes
from app.routing.placement import PlacementResult
from app.security import keys
from crypto import init_cryptor

pytestmark = pytest.mark.integration

PASSWORD = "Str0ng!Passw0rd#1"
BASE = "https://app.example.test"
JSON_HDRS = {"Origin": BASE, "content-type": "application/json"}


class Clock:
    """The TOTP clock. Starts at real now; `advance(steps)` moves it whole 30 s steps forward."""

    def __init__(self) -> None:
        self.t = datetime.now(timezone.utc).timestamp()

    def advance(self, steps: int = 1) -> None:
        self.t += 30 * steps

    def __call__(self) -> float:
        return self.t


@pytest.fixture
def clock(monkeypatch: pytest.MonkeyPatch) -> Clock:
    c = Clock()
    monkeypatch.setattr(mfa_service, "_now", c)
    return c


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
    monkeypatch.setattr(settings, "web_origin", BASE)
    monkeypatch.setattr(settings, "cookie_secure", True)
    keys._load_private_key.cache_clear()
    keys._private_pem.cache_clear()
    keys._previous_public_key.cache_clear()


@pytest.fixture
async def engine(monkeypatch: pytest.MonkeyPatch, sa_engine):
    for mod in (auth_routes, service, invites_routes, mfa_challenge_routes, mfa_totp_routes):
        monkeypatch.setattr(mod, "engine", sa_engine)
    return sa_engine


@pytest.fixture
def suspended() -> set[str]:
    return set()


@pytest.fixture
async def client(engine, suspended):
    app = FastAPI()
    register_exception_handlers(app)
    for r in (auth_routes.router, invites_routes.router, mfa_challenge_routes.router, mfa_totp_routes.router):
        app.include_router(r)

    async def is_suspended(org_id: str) -> bool:
        return org_id in suspended

    # Same order main.py builds: the Principal is identified first, then the suspended-org gate reads it.
    app.add_middleware(SuspendedOrgMiddleware, is_suspended=is_suspended)
    app.add_middleware(PrincipalMiddleware)
    async with httpx.AsyncClient(
        transport=httpx.ASGITransport(app=app, raise_app_exceptions=False), base_url=BASE
    ) as c:
        yield c


@pytest.fixture
async def root_pg(pg_dsn: str):
    """Superuser connection (RLS off) for reading what the API deliberately never returns: the raw invite token
    (it only travels in the emailed link) and the post-state of rows."""
    conn = await asyncpg.connect(pg_dsn)
    try:
        yield conn
    finally:
        await conn.close()


# ── helpers ──────────────────────────────────────────────────────────────────


def bearer(token: str) -> dict[str, str]:
    return {**JSON_HDRS, "authorization": f"Bearer {token}"}


async def signup(c: httpx.AsyncClient, *, email: str, org: str) -> dict:
    cid = service.new_uuid()
    await cs._store.put(cid, service.sha256_bytes("AbCdEf"), settings.captcha_ttl_seconds)
    body = {
        "orgName": f"{org} {uuid.uuid4().hex[:6]}",
        "email": email,
        "password": PASSWORD,
        "displayName": "Test Person",
        "captchaId": cid,
        "captchaValue": "AbCdEf",
    }
    r = await c.post("/auth/orgs", content=json.dumps(body), headers=JSON_HDRS)
    assert r.status_code == 201, r.text
    c.cookies.clear()
    return r.json()


async def enroll_totp(c: httpx.AsyncClient, access_token: str) -> str:
    """Enrol an authenticator for the signed-in membership; returns the base32 secret."""
    r = await c.post("/auth/mfa/totp/enroll/start", content=json.dumps({}), headers=bearer(access_token))
    assert r.status_code == 200, r.text
    secret = r.json()["secret"]
    code = pyotp.TOTP(secret).at(mfa_service._now())
    r = await c.post(
        "/auth/mfa/totp/enroll/confirm",
        content=json.dumps({"secret": secret, "code": code}),
        headers=bearer(access_token),
    )
    assert r.status_code == 200, r.text
    return secret


def code_at(secret: str, clock: Clock) -> str:
    return pyotp.TOTP(secret).at(clock())


async def invite(c: httpx.AsyncClient, root_pg, admin_token: str, email: str, role: str = "member") -> str:
    """The admin invites `email`; returns the raw link token (read from the emailed link in the outbox)."""
    r = await c.post("/auth/invites", content=json.dumps({"email": email, "role": role}), headers=bearer(admin_token))
    assert r.status_code == 201, r.text
    rows = await root_pg.fetch("SELECT payload FROM outbox ORDER BY id DESC LIMIT 40")
    for row in rows:
        payload = json.loads(row["payload"]) if isinstance(row["payload"], str) else row["payload"]
        if payload.get("type") == "invite.created" and payload.get("email") == email:
            return parse_qs(urlsplit(payload["inviteUrl"]).query)["token"][0]
    raise AssertionError("invite.created not found in outbox")


def accept_body(token: str, *, password: str = PASSWORD, username: str | None = None) -> str:
    return json.dumps(
        {"token": token, "password": password, "displayName": "Luv K", "username": username or f"u{uuid.uuid4().hex[:8]}"}
    )


async def memberships(root_pg, email_bidx_hex: str | None = None, *, org_id: str | None = None, identity: str | None = None):
    if identity:
        return await root_pg.fetch("SELECT id, org_id, status, mfa_enrolled FROM users WHERE identity_id = $1", uuid.UUID(identity))
    return await root_pg.fetch("SELECT id, org_id, status FROM users WHERE org_id = $1", uuid.UUID(org_id))


async def identity_of(root_pg, user_id: str) -> str:
    return str(await root_pg.fetchval("SELECT identity_id FROM users WHERE id = $1", uuid.UUID(user_id)))


async def world(c, root_pg, clock):
    """An admin's org X, and Luv: an identity that founded org A and enrolled an authenticator there."""
    admin = await signup(c, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    luv_email = f"luv-{uuid.uuid4().hex[:8]}@a.example.com"
    luv_a = await signup(c, email=luv_email, org="Org A")
    secret = await enroll_totp(c, luv_a["accessToken"])
    return admin, luv_email, luv_a, secret


# ── the journey ──────────────────────────────────────────────────────────────


async def test_luv_journey_invite_challenge_switch_and_back_through_a_suspended_org(client, root_pg, clock, suspended):
    admin, luv_email, luv_a, secret = await world(client, root_pg, clock)
    org_x = admin["user"]["orgId"]
    org_a = luv_a["user"]["orgId"]

    # 1-2. The administrator invites Luv; the link verifies.
    token = await invite(client, root_pg, admin["accessToken"], luv_email, role="org_admin")
    v = (await client.get("/auth/invites/verify", params={"token": token})).json()
    assert v["valid"] is True and v["email"] == luv_email and v.get("reason") is None

    # 3-5. Luv submits the form. The membership is created and the invite consumed — but a second factor is
    # owed (the identity has one enrolled in org A), so there is NO session, only a challenge that names the
    # org that was joined.
    r = await client.post("/auth/invites/accept", content=accept_body(token), headers=JSON_HDRS)
    assert r.status_code == 200, r.text
    pending = r.json()
    assert pending["mfaRequired"] is True and pending["methods"] == ["totp"]
    assert pending["joinedOrgId"] == org_x
    assert "accessToken" not in pending

    # 6. The link is now an ACCEPTED link: not "expired", and it says so.
    v = (await client.get("/auth/invites/verify", params={"token": token})).json()
    assert v == {"email": None, "orgName": None, "valid": False, "reason": "accepted"}

    # Membership + role exist exactly once for this identity.
    identity = await identity_of(root_pg, luv_a["user"]["id"])
    ms = await memberships(root_pg, identity=identity)
    assert {str(m["org_id"]) for m in ms} == {org_a, org_x} and len(ms) == 2
    roles = await root_pg.fetch(
        "SELECT r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id JOIN users u ON u.id = ur.user_id WHERE u.org_id = $1 AND u.identity_id = $2",
        uuid.UUID(org_x), uuid.UUID(identity),
    )
    assert [x["name"] for x in roles] == ["org_admin"]

    # 7. Luv's authenticator (the one enrolled in org A) completes the challenge; that signs into org A.
    clock.advance(2)
    r = await client.post(
        "/auth/mfa/challenge/verify",
        content=json.dumps({"pendingToken": pending["pendingToken"], "totpCode": code_at(secret, clock)}),
        headers=JSON_HDRS,
    )
    assert r.status_code == 200, r.text
    in_a = r.json()
    assert in_a["user"]["orgId"] == org_a

    # 8. ...and from there the invited org is one ordinary switch away: its membership has no factor of its
    # own and org X does not mandate one, so no further challenge.
    r = await client.post(f"/auth/orgs/{org_x}/switch", headers=bearer(in_a["accessToken"]))
    assert r.status_code == 200, r.text
    in_x = r.json()
    assert in_x["user"]["orgId"] == org_x and "org_admin" in in_x["user"]["roles"]

    # 9. THE INCIDENT: org X's trial has expired (it is flagged suspended). Switching back to org A needs the
    # second factor; the challenge call carries org X's Bearer. It must still be answered by the challenge —
    # not 403 ORG_SUSPENDED, which the page showed as "incorrect code".
    suspended.add(org_x)
    r = await client.post(f"/auth/orgs/{org_a}/switch", headers=bearer(in_x["accessToken"]))
    assert r.status_code == 200, r.text
    pending_a = r.json()
    assert pending_a["mfaRequired"] is True and "joinedOrgId" not in {k for k, v in pending_a.items() if v is not None}

    clock.advance(2)
    r = await client.post(
        "/auth/mfa/challenge/verify",
        content=json.dumps({"pendingToken": pending_a["pendingToken"], "totpCode": code_at(secret, clock)}),
        headers=bearer(in_x["accessToken"]),
    )
    assert r.status_code == 200, r.text
    assert r.json()["user"]["orgId"] == org_a

    # And the suspended org still gets nothing else from that Bearer.
    r = await client.get("/auth/members", headers=bearer(in_x["accessToken"]))
    assert r.status_code == 403 and r.json()["error"]["code"] == "ORG_SUSPENDED"


async def test_the_challenge_for_a_suspended_source_org_is_not_blocked_but_other_paths_still_are(client, root_pg, clock, suspended):
    """Pins the allowlist change at the HTTP layer: the one new path, and only it."""
    admin, luv_email, luv_a, secret = await world(client, root_pg, clock)
    suspended.add(admin["user"]["orgId"])
    h = bearer(admin["accessToken"])
    r = await client.post("/auth/mfa/challenge/verify", content=json.dumps({"pendingToken": "nope", "totpCode": "123456"}), headers=h)
    assert r.status_code == 401 and r.json()["error"]["code"] == mfa_service.MFA_SESSION_EXPIRED
    for path in ("/auth/mfa/disable", "/auth/invites", "/auth/mfa/totp/backup-codes/regenerate"):
        assert (await client.post(path, content="{}", headers=h)).status_code == 403


# ── invitation lifecycle ─────────────────────────────────────────────────────


async def test_a_brand_new_person_accepts_and_lands_in_the_invited_org_with_the_invited_role(client, root_pg, clock):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    email = f"new-{uuid.uuid4().hex[:8]}@n.example.com"
    token = await invite(client, root_pg, admin["accessToken"], email, role="member")
    r = await client.post("/auth/invites/accept", content=accept_body(token), headers=JSON_HDRS)
    assert r.status_code == 200, r.text
    s = r.json()
    assert s["user"]["orgId"] == admin["user"]["orgId"] and s["user"]["roles"] == ["member"] and s["accessToken"]
    assert (await client.get("/auth/me", headers=bearer(s["accessToken"]))).status_code == 200
    # The invite is consumed exactly once and points at the user it created.
    row = await root_pg.fetchrow("SELECT status, accepted_user_id FROM invites WHERE token_hash = $1", service.sha256_bytes(token))
    assert row["status"] == "accepted" and str(row["accepted_user_id"]) == s["user"]["id"]


async def test_a_lost_acceptance_response_can_be_retried_without_duplicating_anything(client, root_pg, clock):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    email = f"retry-{uuid.uuid4().hex[:8]}@n.example.com"
    token = await invite(client, root_pg, admin["accessToken"], email)
    body = accept_body(token, username="retry-user")
    first = await client.post("/auth/invites/accept", content=body, headers=JSON_HDRS)
    second = await client.post("/auth/invites/accept", content=body, headers=JSON_HDRS)  # the browser never saw the first
    assert first.status_code == 200 and second.status_code == 200, second.text
    assert second.json()["user"]["id"] == first.json()["user"]["id"]
    org = admin["user"]["orgId"]
    assert await root_pg.fetchval("SELECT count(*) FROM users WHERE org_id = $1 AND username = 'retry-user'", uuid.UUID(org)) == 1
    uid = uuid.UUID(first.json()["user"]["id"])
    assert await root_pg.fetchval("SELECT count(*) FROM user_roles WHERE user_id = $1", uid) == 1
    assert await root_pg.fetchval("SELECT count(*) FROM identities i JOIN users u ON u.identity_id = i.id WHERE u.id = $1", uid) == 1


async def test_a_replayed_acceptance_needs_the_password_and_expires(client, root_pg, clock):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    token = await invite(client, root_pg, admin["accessToken"], f"pw-{uuid.uuid4().hex[:8]}@n.example.com")
    assert (await client.post("/auth/invites/accept", content=accept_body(token), headers=JSON_HDRS)).status_code == 200

    # Someone holding only the link cannot get a session out of it.
    r = await client.post("/auth/invites/accept", content=accept_body(token, password="Wr0ng!Passw0rd#9"), headers=JSON_HDRS)
    assert r.status_code == 401

    # After the replay window the accepted link is just an accepted link.
    await root_pg.execute(
        "UPDATE invites SET accepted_at = now() - interval '2 hours' WHERE token_hash = $1", service.sha256_bytes(token)
    )
    r = await client.post("/auth/invites/accept", content=accept_body(token), headers=JSON_HDRS)
    assert r.status_code == 400 and r.json()["error"]["code"] == "invite_accepted"


@pytest.mark.parametrize(
    "mutation,reason",
    [
        ("UPDATE invites SET expires_at = now() - interval '1 minute'", "expired"),
        ("UPDATE invites SET status = 'revoked'", "revoked"),
        ("UPDATE invites SET status = 'superseded'", "superseded"),
    ],
)
async def test_unusable_invites_say_why_on_verify_and_on_accept(client, root_pg, clock, mutation, reason):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    token = await invite(client, root_pg, admin["accessToken"], f"r-{uuid.uuid4().hex[:8]}@n.example.com")
    await root_pg.execute(mutation + " WHERE token_hash = $1", service.sha256_bytes(token))
    v = (await client.get("/auth/invites/verify", params={"token": token})).json()
    assert v["valid"] is False and v["reason"] == reason
    r = await client.post("/auth/invites/accept", content=accept_body(token), headers=JSON_HDRS)
    assert r.status_code == 400 and r.json()["error"]["code"] == f"invite_{reason}"


async def test_an_unknown_link_is_invalid_not_expired(client):
    v = (await client.get("/auth/invites/verify", params={"token": "x" * 40})).json()
    assert v["valid"] is False and v["reason"] == "invalid"


async def test_a_failure_during_acceptance_rolls_everything_back_and_the_link_stays_usable(client, root_pg, clock, monkeypatch):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    email = f"fail-{uuid.uuid4().hex[:8]}@n.example.com"
    token = await invite(client, root_pg, admin["accessToken"], email)
    real = service.build_session

    async def boom(conn, user_id):
        raise RuntimeError("database went away mid-acceptance")

    monkeypatch.setattr(service, "build_session", boom)
    r = await client.post("/auth/invites/accept", content=accept_body(token, username="rolled-back"), headers=JSON_HDRS)
    assert r.status_code == 500
    h = service.sha256_bytes(token)
    row = await root_pg.fetchrow("SELECT status, accepted_user_id, accepted_at FROM invites WHERE token_hash = $1", h)
    assert row["status"] == "pending" and row["accepted_user_id"] is None and row["accepted_at"] is None
    org = uuid.UUID(admin["user"]["orgId"])
    assert await root_pg.fetchval("SELECT count(*) FROM users WHERE org_id = $1 AND username = 'rolled-back'", org) == 0
    assert await root_pg.fetchval("SELECT count(*) FROM identities WHERE email_bidx = $1", __import__("crypto").cryptor().blind_index(email)) == 0

    monkeypatch.setattr(service, "build_session", real)
    r = await client.post("/auth/invites/accept", content=accept_body(token, username="rolled-back"), headers=JSON_HDRS)
    assert r.status_code == 200, r.text


async def test_an_existing_person_without_mfa_joins_a_second_org_with_the_same_identity(client, root_pg, clock):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    email = f"two-{uuid.uuid4().hex[:8]}@n.example.com"
    first = await signup(client, email=email, org="Org P")
    token = await invite(client, root_pg, admin["accessToken"], email)
    r = await client.post("/auth/invites/accept", content=accept_body(token), headers=JSON_HDRS)
    assert r.status_code == 200, r.text
    assert r.json()["user"]["orgId"] == admin["user"]["orgId"]  # no factor owed anywhere: straight into the invited org
    identity = await identity_of(root_pg, first["user"]["id"])
    assert len(await memberships(root_pg, identity=identity)) == 2
    assert await root_pg.fetchval("SELECT count(*) FROM identities WHERE id = $1", uuid.UUID(identity)) == 1


async def test_inviting_an_existing_active_member_is_a_clear_conflict_and_creates_nothing(client, root_pg, clock):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    email = f"dup-{uuid.uuid4().hex[:8]}@n.example.com"
    token = await invite(client, root_pg, admin["accessToken"], email)
    assert (await client.post("/auth/invites/accept", content=accept_body(token, username="dup-1"), headers=JSON_HDRS)).status_code == 200
    token2 = await invite(client, root_pg, admin["accessToken"], email)
    r = await client.post("/auth/invites/accept", content=accept_body(token2, username="dup-2"), headers=JSON_HDRS)
    assert r.status_code == 409
    assert await root_pg.fetchval("SELECT count(*) FROM users WHERE org_id = $1 AND username IN ('dup-1','dup-2')", uuid.UUID(admin["user"]["orgId"])) == 1
    assert await root_pg.fetchval("SELECT status FROM invites WHERE token_hash = $1", service.sha256_bytes(token2)) == "pending"


# ── second factor ────────────────────────────────────────────────────────────


async def _challenge_for(engine, who: dict) -> str:
    """A fresh pending token for `who`'s membership, minted the way a login / org switch mints it (login itself
    sits behind a CAPTCHA this test is not about)."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return await mfa_service.mint_mfa_pending(conn, who["user"]["orgId"], who["user"]["id"])


async def test_wrong_replayed_expired_and_unenrolled_codes_each_say_what_they_are(client, root_pg, clock, engine):
    admin, luv_email, luv_a, secret = await world(client, root_pg, clock)

    async def challenge(body: dict, h=JSON_HDRS):
        return await client.post("/auth/mfa/challenge/verify", content=json.dumps(body), headers=h)

    clock.advance(2)
    p = await _challenge_for(engine, luv_a)

    # Incorrect: a code from a different secret (the wrong authenticator entry).
    r = await challenge({"pendingToken": p, "totpCode": pyotp.TOTP(pyotp.random_base32()).at(clock())})
    assert r.status_code == 401 and r.json()["error"]["code"] == mfa_service.MFA_INCORRECT_CODE

    # A code outside the +/- 1 step window (clock far off / stale code) is incorrect too.
    r = await challenge({"pendingToken": p, "totpCode": pyotp.TOTP(secret).at(clock() - 30 * 5)})
    assert r.status_code == 401 and r.json()["error"]["code"] == mfa_service.MFA_INCORRECT_CODE

    # One step of skew either side is accepted (and a wrong attempt did not burn the pending token).
    r = await challenge({"pendingToken": p, "totpCode": pyotp.TOTP(secret).at(clock() + 30)})
    assert r.status_code == 200, r.text

    # The same code again, on a fresh challenge, is a replay: valid digits, spent step.
    p2 = await _challenge_for(engine, luv_a)
    r = await challenge({"pendingToken": p2, "totpCode": pyotp.TOTP(secret).at(clock() + 30)})
    assert r.status_code == 401 and r.json()["error"]["code"] == mfa_service.MFA_CODE_ALREADY_USED
    # ...and the next step is fine.
    clock.advance(2)
    assert (await challenge({"pendingToken": p2, "totpCode": code_at(secret, clock)})).status_code == 200

    # A consumed / unknown pending token is a session problem, not a code problem.
    r = await challenge({"pendingToken": p2, "totpCode": code_at(secret, clock)})
    assert r.status_code == 401 and r.json()["error"]["code"] == mfa_service.MFA_SESSION_EXPIRED

    # A membership with no factor enrolled cannot be satisfied by anyone's code.
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        uid = admin["user"]["id"]
        raw = await mfa_service.mint_mfa_pending(conn, admin["user"]["orgId"], uid)
    r = await challenge({"pendingToken": raw, "totpCode": pyotp.TOTP(secret).at(clock())})
    assert r.status_code == 401 and r.json()["error"]["code"] == mfa_service.MFA_NOT_ENROLLED


async def test_the_wrong_users_secret_cannot_authenticate(client, root_pg, clock, engine):
    """Two identities, each with their own authenticator: one's code never passes the other's challenge."""
    _, email_a, a, secret_a = await world(client, root_pg, clock)
    _, email_b, b, secret_b = await world(client, root_pg, clock)
    clock.advance(2)
    pend_b = await _challenge_for(engine, b)
    r = await client.post(
        "/auth/mfa/challenge/verify",
        content=json.dumps({"pendingToken": pend_b, "totpCode": code_at(secret_a, clock)}),
        headers=JSON_HDRS,
    )
    assert r.status_code == 401 and r.json()["error"]["code"] == mfa_service.MFA_INCORRECT_CODE
    r = await client.post(
        "/auth/mfa/challenge/verify",
        content=json.dumps({"pendingToken": pend_b, "totpCode": code_at(secret_b, clock)}),
        headers=JSON_HDRS,
    )
    assert r.status_code == 200


async def test_enrollment_is_not_complete_until_a_code_verifies(client, root_pg, clock):
    admin = await signup(client, email=f"e-{uuid.uuid4().hex[:8]}@x.example.com", org="Org E")
    uid = uuid.UUID(admin["user"]["id"])
    h = bearer(admin["accessToken"])
    r = await client.post("/auth/mfa/totp/enroll/start", content="{}", headers=h)
    secret = r.json()["secret"]
    # Started, not confirmed: nothing is stored.
    row = await root_pg.fetchrow("SELECT mfa_enrolled, mfa_totp_secret_enc FROM users WHERE id = $1", uid)
    assert row["mfa_enrolled"] is False and row["mfa_totp_secret_enc"] is None
    # A wrong code does not complete it.
    r = await client.post("/auth/mfa/totp/enroll/confirm", content=json.dumps({"secret": secret, "code": "000000"}), headers=h)
    assert r.status_code == 400 and r.json()["error"]["code"] == mfa_service.MFA_INCORRECT_CODE
    assert await root_pg.fetchval("SELECT mfa_enrolled FROM users WHERE id = $1", uid) is False
    # The right one does.
    r = await client.post(
        "/auth/mfa/totp/enroll/confirm", content=json.dumps({"secret": secret, "code": code_at(secret, clock)}), headers=h
    )
    assert r.status_code == 200
    assert await root_pg.fetchval("SELECT mfa_enrolled FROM users WHERE id = $1", uid) is True


async def test_an_explicit_pending_token_beats_an_ambient_bearer_when_enrolling(client, root_pg, clock, engine):
    """The web client sends its current access token with everything. An org switch into a membership that must
    enrol arrives with that Bearer AND the target's pending token: the target is who gets enrolled."""
    source = await signup(client, email=f"src-{uuid.uuid4().hex[:8]}@x.example.com", org="Org S")
    target = await signup(client, email=f"tgt-{uuid.uuid4().hex[:8]}@x.example.com", org="Org T")
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        raw = await mfa_service.mint_mfa_pending(conn, target["user"]["orgId"], target["user"]["id"])
    r = await client.post(
        "/auth/mfa/totp/enroll/start", content=json.dumps({"pendingToken": raw}), headers=bearer(source["accessToken"])
    )
    assert r.status_code == 200, r.text
    label = r.json()["otpauthUrl"]
    assert target["user"]["email"].replace("@", "%40") in label and source["user"]["email"].replace("@", "%40") not in label

    # And without a pending token the Bearer is still the actor (the ordinary Settings path).
    r = await client.post("/auth/mfa/totp/enroll/start", content="{}", headers=bearer(source["accessToken"]))
    assert source["user"]["email"].replace("@", "%40") in r.json()["otpauthUrl"]


# ── organization switching ───────────────────────────────────────────────────


async def test_switching_only_reaches_orgs_the_identity_belongs_to_and_keeps_roles_separate(client, root_pg, clock):
    admin = await signup(client, email=f"admin-{uuid.uuid4().hex[:8]}@x.example.com", org="Org X")
    email = f"sw-{uuid.uuid4().hex[:8]}@n.example.com"
    mine = await signup(client, email=email, org="Org M")  # owner/admin of M
    token = await invite(client, root_pg, admin["accessToken"], email, role="member")  # plain member of X
    r = await client.post("/auth/invites/accept", content=accept_body(token), headers=JSON_HDRS)
    assert r.status_code == 200, r.text
    org_m, org_x = mine["user"]["orgId"], admin["user"]["orgId"]

    r = await client.post(f"/auth/orgs/{org_x}/switch", headers=bearer(mine["accessToken"]))
    in_x = r.json()
    assert in_x["user"]["orgId"] == org_x and in_x["user"]["roles"] == ["member"]  # M's admin role did not travel

    r = await client.post(f"/auth/orgs/{org_m}/switch", headers=bearer(in_x["accessToken"]))
    back = r.json()
    assert back["user"]["orgId"] == org_m and "org_admin" in back["user"]["roles"]
    assert back["user"]["id"] == mine["user"]["id"]  # same membership, not a new account

    stranger = await signup(client, email=f"s-{uuid.uuid4().hex[:8]}@z.example.com", org="Org Z")
    before = await root_pg.fetchval("SELECT count(*) FROM users")
    r = await client.post(f"/auth/orgs/{stranger['user']['orgId']}/switch", headers=bearer(back["accessToken"]))
    assert r.status_code == 403
    assert await root_pg.fetchval("SELECT count(*) FROM users") == before
    # The caller's session is untouched by the refused switch.
    assert (await client.get("/auth/me", headers=bearer(back["accessToken"]))).json()["orgId"] == org_m
