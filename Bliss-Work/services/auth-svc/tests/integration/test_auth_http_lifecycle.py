"""The authentication lifecycle over HTTP against a REAL migrated Postgres with
RLS: sign-up -> /auth/me -> refresh -> rotation -> replay -> expiry -> revocation,
and — the point of docs/AUTH_REMEDIATION/REFRESH_TRANSACTION_SAFETY.md — what the
database looks like after each way a refresh can fail.

Real: router, exception handlers, origin guard, Argon2, the service layer, the JWT
signer AND the local-key verifier (so /auth/me needs no JWKS stub), Postgres + RLS.
Stubbed (as in test_create_org_http.py): org placement and the CAPTCHA store.
Not exercised: the authz-version guard (no AUTHZ_REDIS_URL => the dev "disabled"
guard).

Failures are injected at the exact seams the questions are about:
  * "before commit"  — the rotation runs in full inside the transaction, then the
                       connection fails; the transaction rolls back.
  * "during commit"  — COMMIT is sent and APPLIED by Postgres, then the client side
                       raises as if the connection died before the ack arrived.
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
from urllib.parse import urlsplit, urlunsplit

from sqlalchemy import event, text
from sqlalchemy.ext.asyncio import create_async_engine
from sqlalchemy.exc import InterfaceError, OperationalError
from sqlalchemy.engine.base import RootTransaction

from app import service
from app.config import settings
from app.errors import register_exception_handlers
from app.routes import auth as auth_routes
from app.routes import captcha_service as cs
from app.routes.cookies import REFRESH_COOKIE
from app.routing.placement import PlacementResult
from app.security import keys
from crypto import init_cryptor

pytestmark = pytest.mark.integration

PASSWORD = "Str0ng!Passw0rd#1"
BASE = "https://app.example.test"
ORIGIN = {"Origin": BASE}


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
    monkeypatch.setattr(auth_routes, "engine", sa_engine)
    monkeypatch.setattr(service, "engine", sa_engine)
    return sa_engine


def make_client() -> httpx.AsyncClient:
    app = FastAPI()
    register_exception_handlers(app)
    app.include_router(auth_routes.router)
    transport = httpx.ASGITransport(app=app, raise_app_exceptions=False)
    return httpx.AsyncClient(transport=transport, base_url=BASE)


@pytest.fixture
async def client(engine):
    async with make_client() as c:
        yield c


async def _signup(c: httpx.AsyncClient) -> dict:
    cid = service.new_uuid()
    await cs._store.put(cid, service.sha256_bytes("AbCdEf"), settings.captcha_ttl_seconds)
    body = {
        "orgName": "Acme " + uuid.uuid4().hex[:8],
        "email": f"founder-{uuid.uuid4().hex[:10]}@acme.io",
        "password": PASSWORD,
        "displayName": "Ada Lovelace",
        "captchaId": cid,
        "captchaValue": "AbCdEf",
    }
    r = await c.post("/auth/orgs", content=json.dumps(body), headers={**ORIGIN, "content-type": "application/json"})
    assert r.status_code == 201, r.text
    assert REFRESH_COOKIE in c.cookies  # the browser jar stored it (Secure + https + Path=/)
    return r.json()


def _refresh(c: httpx.AsyncClient, **kw):
    return c.post("/auth/refresh", headers=ORIGIN, **kw)


def _me(c: httpx.AsyncClient, token: str):
    return c.get("/auth/me", headers={"authorization": f"Bearer {token}"})


async def _rows(engine, family_ids=None, user_id=None) -> list:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        q = "SELECT id, family_id, revoked, rotated_to, expires_at FROM refresh_tokens "
        if user_id:
            res = await conn.execute(text(q + "WHERE user_id = :u ORDER BY issued_at, id"), {"u": user_id})
        else:
            res = await conn.execute(text(q + "WHERE family_id = :f ORDER BY issued_at, id"), {"f": family_ids})
        return list(res)


async def _family_of(engine, user_id: str) -> str:
    return str((await _rows(engine, user_id=user_id))[0].family_id)


async def _age_family(engine, family_id: str, seconds: int) -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(
            text("UPDATE refresh_tokens SET issued_at = issued_at - make_interval(secs => :s) WHERE family_id = :f"),
            {"s": seconds, "f": family_id},
        )


# ── happy path ───────────────────────────────────────────────────────────────
async def test_signup_me_refresh_me_with_org_context(client, engine):
    s = await _signup(client)
    me = await _me(client, s["accessToken"])
    assert me.status_code == 200
    assert me.json()["id"] == s["user"]["id"]
    assert me.json()["orgId"] == s["user"]["orgId"] and me.json()["orgName"]  # organisation context
    assert "org_admin" in me.json()["roles"]

    r = await _refresh(client)
    assert r.status_code == 200
    again = r.json()
    assert again["accessToken"] != s["accessToken"] and again["user"]["orgId"] == s["user"]["orgId"]
    assert (await _me(client, again["accessToken"])).json()["id"] == s["user"]["id"]
    fam = await _rows(engine, user_id=s["user"]["id"])
    assert [(x.revoked, x.rotated_to is not None) for x in fam] == [(True, True), (False, False)]  # one live token per family


async def test_no_cookie_is_401_missing_and_writes_nothing(engine):
    async with make_client() as anon:
        r = await _refresh(anon)
    assert r.status_code == 401 and r.json()["code"] == "missing"
    assert "set-cookie" not in r.headers


async def test_unauthenticated_me_is_401_not_503(client):
    assert (await client.get("/auth/me")).status_code == 401
    assert (await _me(client, "not-a-token")).status_code == 401


# ── expired / revoked / invalid ──────────────────────────────────────────────
async def test_expired_refresh_token_is_401_expired_and_clears_the_cookie(client, engine):
    s = await _signup(client)
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("UPDATE refresh_tokens SET expires_at = now() - interval '1 minute' WHERE user_id = :u"), {"u": s["user"]["id"]})
    r = await _refresh(client)
    assert r.status_code == 401 and r.json()["code"] == "expired"
    assert "max-age=0" in r.headers["set-cookie"].lower()


async def test_logout_revokes_the_session_so_its_cookie_is_dead(client, engine):
    s = await _signup(client)
    stale = client.cookies[REFRESH_COOKIE]
    out = await client.post("/auth/logout", headers=ORIGIN)
    assert out.status_code == 204
    assert all(x.revoked for x in await _rows(engine, user_id=s["user"]["id"]))
    async with make_client() as other:  # a holder of the pre-logout cookie value
        other.cookies.set(REFRESH_COOKIE, stale, domain="app.example.test", path="/")
        r = await _refresh(other)
    assert r.status_code == 401 and r.json()["code"] == "reused" and r.json()["reason"] == "revoked"


async def test_unknown_token_is_401_unknown(engine):
    async with make_client() as c:
        c.cookies.set(REFRESH_COOKIE, "x" * 43, domain="app.example.test", path="/")
        r = await _refresh(c)
    assert r.status_code == 401 and r.json()["code"] == "unknown"


# ── replay detection ─────────────────────────────────────────────────────────
async def test_replay_semantics_first_replay_forgiven_second_revokes_the_family(client, engine):
    s = await _signup(client)
    t0 = client.cookies[REFRESH_COOKIE]
    assert (await _refresh(client)).status_code == 200  # t0 -> t1 (cookie jar now holds t1)

    def holder():
        c = make_client()
        c.cookies.set(REFRESH_COOKIE, t0, domain="app.example.test", path="/")
        return c

    async with holder() as h1:
        first = await _refresh(h1)
    assert first.status_code == 200  # within 30 s, first replay, newest in family: forgiven (a sibling is minted)
    async with holder() as h2:
        second = await _refresh(h2)
    assert second.status_code == 401 and second.json()["code"] == "reused"
    fam = await _rows(engine, user_id=s["user"]["id"])
    assert all(x.revoked for x in fam)  # the WHOLE family is dead, every descendant included


async def test_replay_after_the_grace_window_revokes_immediately(client, engine):
    s = await _signup(client)
    t0 = client.cookies[REFRESH_COOKIE]
    assert (await _refresh(client)).status_code == 200
    await _age_family(engine, await _family_of(engine, s["user"]["id"]), 120)
    async with make_client() as h:
        h.cookies.set(REFRESH_COOKIE, t0, domain="app.example.test", path="/")
        r = await _refresh(h)
    assert r.status_code == 401 and r.json()["code"] == "reused"
    assert all(x.revoked for x in await _rows(engine, user_id=s["user"]["id"]))


# ── concurrency ──────────────────────────────────────────────────────────────
async def test_concurrent_refreshes_with_one_token_never_leave_two_independent_sessions(client, engine):
    s = await _signup(client)
    t0 = client.cookies[REFRESH_COOKIE]

    async def one():
        async with make_client() as c:
            c.cookies.set(REFRESH_COOKIE, t0, domain="app.example.test", path="/")
            return await _refresh(c)

    results = await asyncio.gather(*[one() for _ in range(4)])
    statuses = sorted(r.status_code for r in results)
    # FOR UPDATE serialises them: the first rotates; the second is the one forgiven replay;
    # everything after that is reuse. Never four live sessions.
    assert statuses.count(200) <= 2, statuses
    assert statuses.count(200) >= 1, statuses
    assert {r.json()["code"] for r in results if r.status_code == 401} <= {"reused"}
    fam = await _rows(engine, user_id=s["user"]["id"])
    live = [x for x in fam if not x.revoked]
    if statuses.count(401):
        assert live == []  # reuse was detected => the family is revoked as a whole
    else:
        assert len(live) <= 2


# ── failure injection: is a retry after a 503 safe? ──────────────────────────
async def test_db_failure_BEFORE_commit_is_a_503_that_changes_nothing_and_the_retry_succeeds(client, engine, monkeypatch):
    s = await _signup(client)
    t0 = client.cookies[REFRESH_COOKIE]
    before = await _rows(engine, user_id=s["user"]["id"])
    real = service.rotate_refresh_token
    armed = {"on": True}

    async def rotate_then_connection_dies(conn, raw):
        out = await real(conn, raw)  # the full rotation ran inside the transaction…
        if armed["on"]:
            raise OperationalError("COMMIT", {}, ConnectionResetError("connection reset by peer"))  # …then the link dropped
        return out

    monkeypatch.setattr(auth_routes.service, "rotate_refresh_token", rotate_then_connection_dies)
    r = await _refresh(client)
    assert r.status_code == 503 and r.headers["retry-after"] == "2"
    assert r.json()["error"]["code"] == "service_unavailable"
    assert "set-cookie" not in r.headers  # the old cookie stays in the browser
    assert [(x.id, x.revoked, x.rotated_to) for x in await _rows(engine, user_id=s["user"]["id"])] == [
        (x.id, x.revoked, x.rotated_to) for x in before
    ]  # rolled back: no new token, old one not rotated

    armed["on"] = False
    retry = await _refresh(client)  # SAME cookie value
    assert retry.status_code == 200
    assert t0 != client.cookies[REFRESH_COOKIE]  # a normal rotation, not a replay


async def test_commit_that_is_APPLIED_but_not_acknowledged_is_NOT_a_503_and_is_not_blindly_retryable(client, engine, monkeypatch):
    s = await _signup(client)
    t0 = client.cookies[REFRESH_COOKIE]
    # engine.begin() commits through the sync RootTransaction on exit: wrap THAT, so the
    # real COMMIT reaches Postgres and only the acknowledgement is lost.
    real_do_commit = RootTransaction._do_commit
    armed = {"on": True}

    def commit_applied_ack_lost(self):
        real_do_commit(self)  # Postgres has the rotation
        if armed["on"]:
            armed["on"] = False
            raise InterfaceError("COMMIT", {}, ConnectionResetError("connection lost before the commit ack"))

    monkeypatch.setattr(RootTransaction, "_do_commit", commit_applied_ack_lost)
    r = await _refresh(client)
    assert r.status_code == 500, r.text  # NOT 503: a 503 tells clients nothing happened
    assert r.json()["error"]["code"] == "refresh_outcome_unknown"
    assert "retry-after" not in r.headers and "set-cookie" not in r.headers
    # The proof of ambiguity: the rotation IS durable and the new token is lost with the response.
    rows = await _rows(engine, user_id=s["user"]["id"])
    assert [(x.revoked, x.rotated_to is not None) for x in rows] == [(True, True), (False, False)]
    assert client.cookies[REFRESH_COOKIE] == t0  # the browser still holds the OLD token

    # What replaying that old token does: forgiven ONCE (inside the grace window), then fatal.
    first_retry = await _refresh(client)
    assert first_retry.status_code == 200
    stale_again = make_client()
    stale_again.cookies.set(REFRESH_COOKIE, t0, domain="app.example.test", path="/")
    async with stale_again as c:
        second_retry = await _refresh(c)
    assert second_retry.status_code == 401 and second_retry.json()["code"] == "reused"
    assert all(x.revoked for x in await _rows(engine, user_id=s["user"]["id"]))


async def test_client_timeout_after_a_successful_rotation_then_late_retry_ends_the_session(client, engine):
    """The browser aborts at 30 s, the server had already committed. A retry that
    arrives after the grace window is theft-shaped: the family is revoked."""
    s = await _signup(client)
    t0 = client.cookies[REFRESH_COOKIE]
    assert (await _refresh(client)).status_code == 200  # server rotated; pretend the client never saw it
    await _age_family(engine, await _family_of(engine, s["user"]["id"]), 31)
    async with make_client() as late:
        late.cookies.set(REFRESH_COOKIE, t0, domain="app.example.test", path="/")
        r = await _refresh(late)
    assert r.status_code == 401 and r.json()["code"] == "reused"
    assert all(x.revoked for x in await _rows(engine, user_id=s["user"]["id"]))


async def test_a_rejection_that_revokes_is_still_committed_when_the_connection_is_healthy(client, engine):
    """Regression guard for the existing ordering: the rejection path must commit
    the revocation (see test_refresh_reuse.py) and still report 401, not 500."""
    s = await _signup(client)
    t0 = client.cookies[REFRESH_COOKIE]
    await _refresh(client)
    await _age_family(engine, await _family_of(engine, s["user"]["id"]), 120)
    async with make_client() as h:
        h.cookies.set(REFRESH_COOKIE, t0, domain="app.example.test", path="/")
        assert (await _refresh(h)).status_code == 401


# ── database outage / pool exhaustion / recovery (real Postgres behind a severable TCP forwarder) ──
# What is asserted is what a browser sees: status, Retry-After, whether a cookie was
# touched, and whether the database was left unchanged. See REFRESH_TRANSACTION_SAFETY.md.

class Forwarder:
    """asyncio TCP forwarder in front of Postgres that can be severed and reopened."""

    def __init__(self, host: str, port: int) -> None:
        self.target = (host, port)
        self.port = 0
        self._server: asyncio.AbstractServer | None = None
        self._pipes: set[asyncio.StreamWriter] = set()

    async def start(self) -> None:
        self._server = await asyncio.start_server(self._on_conn, "127.0.0.1", self.port)
        self.port = self._server.sockets[0].getsockname()[1]

    async def _on_conn(self, cr: asyncio.StreamReader, cw: asyncio.StreamWriter) -> None:
        try:
            ur, uw = await asyncio.open_connection(*self.target)
        except OSError:
            cw.close()
            return
        self._pipes.update((cw, uw))

        async def pump(r: asyncio.StreamReader, w: asyncio.StreamWriter) -> None:
            try:
                while data := await r.read(65536):
                    w.write(data)
                    await w.drain()
            except (ConnectionError, OSError):
                pass
            finally:
                w.close()

        await asyncio.gather(pump(cr, uw), pump(ur, cw))

    async def sever(self) -> None:
        """Outage: stop accepting and reset every established connection."""
        server, self._server = self._server, None
        if server:
            server.close()
        for w in list(self._pipes):
            w.transport.abort()
        self._pipes.clear()
        if server:  # py3.12+: wait_closed() waits for handlers, so only after the pipes are gone
            await asyncio.wait_for(server.wait_closed(), 5)

    async def restore(self) -> None:
        await self.start()


@pytest.fixture
async def outage(pg_dsn, monkeypatch):
    """auth-svc's engine, pointed at Postgres through the forwarder, with a SMALL pool."""
    parts = urlsplit(pg_dsn)
    fwd = Forwarder(parts.hostname, parts.port or 5432)
    await fwd.start()
    via = urlunsplit(parts._replace(netloc=f"{parts.netloc.rsplit('@', 1)[0]}@127.0.0.1:{fwd.port}"))
    eng = create_async_engine(
        via.replace("postgresql://", "postgresql+asyncpg://", 1),
        pool_size=1, max_overflow=0, pool_timeout=1, pool_pre_ping=True,
    )

    @event.listens_for(eng.sync_engine, "connect")
    def _role(dbapi_conn, _rec):
        cur = dbapi_conn.cursor()
        cur.execute("SET ROLE rls_test")
        cur.close()

    monkeypatch.setattr(auth_routes, "engine", eng)
    monkeypatch.setattr(service, "engine", eng)
    try:
        yield fwd, eng
    finally:
        await eng.dispose()
        await fwd.sever()


def _assert_503(r):
    assert r.status_code == 503, (r.status_code, r.text)
    assert r.headers["retry-after"] == "2"
    assert r.json()["error"]["code"] == "service_unavailable"
    assert "set-cookie" not in r.headers  # an outage must never clear or replace the session cookie


async def test_database_down_is_503_with_retry_after_cookie_untouched_and_recovers(outage, sa_engine):
    fwd, _ = outage
    async with make_client() as c:
        s = await _signup(c)
        cookie_before = c.cookies[REFRESH_COOKIE]
        before = [(r.id, r.revoked) for r in await _rows(sa_engine, user_id=s["user"]["id"])]

        await fwd.sever()
        _assert_503(await _refresh(c))                       # refresh while DB is down
        _assert_503(await _me(c, s["accessToken"]))          # profile while DB is down (token still verifies, no 401)
        assert c.cookies[REFRESH_COOKIE] == cookie_before    # client still holds its session

        await fwd.restore()
        # The pool may hold a connection the outage killed; recovery must not need a restart.
        ok = None
        for _ in range(4):
            ok = await _refresh(c)
            if ok.status_code == 200:
                break
            await asyncio.sleep(0.5)
        assert ok.status_code == 200, ok.text   # SAME cookie, retried after the 503s -> rotated normally
        assert c.cookies[REFRESH_COOKIE] != cookie_before
        me = await _me(c, ok.json()["accessToken"])
        assert me.status_code == 200 and me.json()["orgId"] == s["user"]["orgId"]

    rows = await _rows(sa_engine, user_id=s["user"]["id"])
    assert [r.revoked for r in rows] == [True, False]       # exactly one rotation happened, none during the outage
    assert before[0][0] == rows[0].id and before[0][1] is False


async def test_pool_exhaustion_is_503_for_the_waiting_request_and_recovers_when_a_connection_frees(outage, sa_engine):
    _, eng = outage
    async with make_client() as c:
        s = await _signup(c)
        held = await eng.connect()          # the pool's ONLY connection
        try:
            r_me = await _me(c, s["accessToken"])
            r_rf = await _refresh(c)
        finally:
            await held.close()
        _assert_503(r_me)
        _assert_503(r_rf)
        assert (await _me(c, s["accessToken"])).status_code == 200      # freed -> serves again
        assert (await _refresh(c)).status_code == 200                   # and the same cookie still rotates


async def test_503_is_not_a_401_for_a_bad_credential_during_normal_operation(outage):
    """Control: with the database healthy a bad token is still 401, never 503."""
    async with make_client() as c:
        assert (await _me(c, "garbage")).status_code == 401
        async with make_client() as anon:
            r = await _refresh(anon)
        assert r.status_code == 401 and r.json()["code"] == "missing"
