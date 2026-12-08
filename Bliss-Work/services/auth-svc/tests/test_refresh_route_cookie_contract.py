"""HTTP-level contract of the refresh cookie, through the REAL /auth/refresh and
/auth/logout handlers (docs/AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md).

What is faked: only the database layer (``engine.begin()``, ``set_bypass_rls``,
and ``rotate_refresh_token``, whose rotation/reuse rules are covered against a
real Postgres in tests/integration/test_refresh_reuse.py). Everything the BROWSER
sees is real: the route, its dependencies (origin guard), the Set-Cookie header
the framework emits, and a cookie-jar client (httpx) that applies Path / Secure /
Max-Age exactly as a browser would.

The public URL is ``/api/auth/auth/refresh``: Caddy's ``handle_path /api/auth/*``
strips ``/api/auth`` and does not touch Set-Cookie, which is mounted here the same
way. That is why the cookie's Path must be "/" — see routes/cookies.py.

No network, no database.
"""
from __future__ import annotations

import httpx
import pytest
from fastapi import FastAPI
from starlette.routing import Mount

from app.config import settings
from app.errors import register_exception_handlers
from app.routes import auth as auth_routes
from app.routes.cookies import REFRESH_COOKIE
from app.schemas import SessionDTO, UserDTO

BASE = "https://app.example.test"
REFRESH = "/api/auth/auth/refresh"
LOGOUT = "/api/auth/auth/logout"

USER = UserDTO(id="u1", orgId="o1", orgName="Acme", username="sam", displayName="Sam", email="s@e.test", roles=["member"])


def _session(n: int) -> SessionDTO:
    return SessionDTO(accessToken=f"access-{n}", user=USER, expiresIn=900)


class _Tx:
    async def __aenter__(self):
        return object()

    async def __aexit__(self, *exc):
        return False


class _Engine:
    def begin(self) -> _Tx:
        return _Tx()


class Server:
    """Stands in for rotate_refresh_token: knows which token is current."""

    def __init__(self) -> None:
        self.current = "T0"
        self.n = 0
        self.seen: list[str] = []
        self.fail: str | None = None  # a RefreshError code to raise
        self.revoked: list[str] = []

    async def rotate(self, conn, raw: str):
        self.seen.append(raw)
        if self.fail:
            raise auth_routes.service.RefreshError(self.fail, "rejected", user_id="u1", family_id="f1")
        if raw != self.current:
            raise auth_routes.service.RefreshError("reused", "refresh token reuse detected", user_id="u1", family_id="f1")
        self.n += 1
        self.current = f"T{self.n}"
        return _session(self.n), self.current

    async def revoke(self, conn, raw: str):
        self.revoked.append(raw)


@pytest.fixture
def server(monkeypatch) -> Server:
    s = Server()
    monkeypatch.setattr(auth_routes, "engine", _Engine())
    monkeypatch.setattr(auth_routes.service, "set_bypass_rls", _noop)
    monkeypatch.setattr(auth_routes.service, "rotate_refresh_token", s.rotate)
    monkeypatch.setattr(auth_routes.service, "revoke_family_by_token", s.revoke)
    monkeypatch.setattr(settings, "web_origin", BASE)
    monkeypatch.setattr(settings, "cookie_secure", True)
    monkeypatch.setattr(settings, "cookie_samesite", "lax")
    monkeypatch.setattr(settings, "jwt_refresh_ttl_seconds", 604800)
    return s


async def _noop(*_a, **_k):
    return None


def _app() -> FastAPI:
    inner = FastAPI()
    inner.include_router(auth_routes.router)
    register_exception_handlers(inner)
    outer = FastAPI(routes=[Mount("/api/auth", app=inner)])  # Caddy handle_path: strip the public prefix
    return outer


def _client(cookies: dict[str, str] | None = None) -> httpx.AsyncClient:
    """A browser stand-in: its jar is domain-scoped like a real one, so a Set-Cookie
    deletion only removes a cookie it actually matches (host, path)."""
    c = httpx.AsyncClient(transport=httpx.ASGITransport(app=_app(), raise_app_exceptions=False), base_url=BASE)
    for name, value in (cookies or {}).items():
        c.cookies.set(name, value, domain="app.example.test", path="/")
    return c


def _set_cookies(r: httpx.Response) -> list[str]:
    return r.headers.get_list("set-cookie")


def _attrs(header: str) -> dict[str, str | bool]:
    head, *rest = [p.strip() for p in header.split(";")]
    out: dict[str, str | bool] = {"_value": head.split("=", 1)[1], "_name": head.split("=", 1)[0]}
    for p in rest:
        k, _, v = p.partition("=")
        out[k.lower()] = v if v else True
    return out


# ── cookie attributes ────────────────────────────────────────────────────────
async def test_refresh_sets_a_rotated_cookie_with_every_protection(server):
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        r = await c.post(REFRESH, headers={"origin": BASE})
    assert r.status_code == 200 and r.json()["accessToken"] == "access-1"
    (header,) = _set_cookies(r)
    a = _attrs(header)
    assert a["_name"] == REFRESH_COOKIE and a["_value"] == "T1"  # the NEW token, not the one presented
    assert a["httponly"] is True
    assert a["secure"] is True
    assert str(a["samesite"]).lower() == "lax"
    assert a["path"] == "/"
    assert a["max-age"] == "604800"
    assert "domain" not in a  # host-only: never shared with a sibling subdomain
    assert "T0" not in r.text and "T1" not in r.text  # the token is never in the body


async def test_access_token_is_the_only_credential_in_the_body(server):
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        body = (await c.post(REFRESH, headers={"origin": BASE})).json()
    assert set(body) == {"accessToken", "user", "expiresIn"}


# ── missing / invalid / expired / revoked ────────────────────────────────────
async def test_no_cookie_is_401_missing_and_touches_nothing(server):
    async with _client() as c:
        r = await c.post(REFRESH, headers={"origin": BASE})
    assert r.status_code == 401
    assert r.json()["code"] == "missing"
    assert _set_cookies(r) == []  # nothing to clear: it must not log anyone out
    assert server.seen == []  # the database was never consulted


@pytest.mark.parametrize("code", ["unknown", "reused", "expired", "deactivated"])
async def test_terminal_rejections_are_401_and_clear_the_cookie(server, code):
    server.fail = code
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        r = await c.post(REFRESH, headers={"origin": BASE})
    assert r.status_code == 401 and r.json()["code"] == code
    (header,) = _set_cookies(r)
    a = _attrs(header)
    assert a["_name"] == REFRESH_COOKIE and a["_value"] in ("", '""')
    assert a["max-age"] == "0" and a["path"] == "/"


async def test_after_a_terminal_rejection_the_browser_jar_no_longer_holds_the_cookie(server):
    server.fail = "expired"
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        await c.post(REFRESH, headers={"origin": BASE})
        assert REFRESH_COOKIE not in c.cookies
        server.fail = None
        r = await c.post(REFRESH, headers={"origin": BASE})  # the dead cookie is not replayed
    assert r.json()["code"] == "missing"
    assert server.seen == ["T0"]


async def test_a_replayed_old_token_is_rejected_as_reused(server):
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        assert (await c.post(REFRESH, headers={"origin": BASE})).status_code == 200  # T0 -> T1
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as stale:  # another holder of the old value
        r = await stale.post(REFRESH, headers={"origin": BASE})
    assert r.status_code == 401 and r.json()["code"] == "reused"


# ── the browser's cookie jar: rotation and path ──────────────────────────────
async def test_the_browser_sends_the_rotated_cookie_on_the_next_refresh(server):
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        for _ in range(3):
            assert (await c.post(REFRESH, headers={"origin": BASE})).status_code == 200
    assert server.seen == ["T0", "T1", "T2"]  # each request carried the cookie the previous one set


async def test_cookie_path_slash_is_what_makes_it_travel_on_the_public_url():
    """Pins WHY Path must be "/": the public URL is /api/auth/auth/refresh, so a
    cookie scoped to the upstream path (/auth) is never sent back by a browser."""
    jar = httpx.Cookies()
    jar.set(REFRESH_COOKIE, "x", domain="app.example.test", path="/")
    assert httpx.Request("POST", BASE + REFRESH, cookies=jar).headers.get("cookie") == f"{REFRESH_COOKIE}=x"
    narrow = httpx.Cookies()
    narrow.set(REFRESH_COOKIE, "x", domain="app.example.test", path="/auth")
    assert "cookie" not in httpx.Request("POST", BASE + REFRESH, cookies=narrow).headers


async def test_two_tabs_presenting_the_same_cookie_at_once_cannot_both_win(server):
    """The browser-side serialization (Web Locks) is what prevents this in practice;
    this proves the SERVER's answer if it ever happens: one rotation wins, the other
    is 'reused' — never two live descendants."""
    import asyncio

    async with _client(cookies={REFRESH_COOKIE: "T0"}) as a, _client(cookies={REFRESH_COOKIE: "T0"}) as b:
        ra, rb = await asyncio.gather(
            a.post(REFRESH, headers={"origin": BASE}), b.post(REFRESH, headers={"origin": BASE})
        )
    assert sorted([ra.status_code, rb.status_code]) == [200, 401]


# ── body token (desktop/mobile) ──────────────────────────────────────────────
async def test_body_token_takes_precedence_and_is_rotated_too(server):
    async with _client(cookies={REFRESH_COOKIE: "ignored"}) as c:
        r = await c.post(REFRESH, headers={"origin": BASE}, json={"token": "T0"})
    assert r.status_code == 200
    assert server.seen == ["T0"]


# ── CSRF ─────────────────────────────────────────────────────────────────────
async def test_cross_site_origin_is_refused_before_any_rotation(server):
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        r = await c.post(REFRESH, headers={"origin": "https://evil.example"})
    assert r.status_code == 403
    assert server.seen == []  # a forged cross-site call cannot rotate a victim's token
    assert _set_cookies(r) == []


# ── logout ───────────────────────────────────────────────────────────────────
async def test_logout_revokes_and_clears_the_cookie_with_the_same_path(server, monkeypatch):
    async def row(*_a, **_k):
        return None

    class _Result:
        def first(self):
            return None

    class _Conn:
        async def execute(self, *_a, **_k):
            return _Result()

    class _Tx2:
        async def __aenter__(self):
            return _Conn()

        async def __aexit__(self, *exc):
            return False

    class _E:
        def begin(self):
            return _Tx2()

    monkeypatch.setattr(auth_routes, "engine", _E())
    async with _client(cookies={REFRESH_COOKIE: "T0"}) as c:
        r = await c.post(LOGOUT, headers={"origin": BASE})
        assert REFRESH_COOKIE not in c.cookies  # the jar dropped it
    assert r.status_code == 204
    assert server.revoked == ["T0"]
    a = _attrs(_set_cookies(r)[0])
    assert a["max-age"] == "0" and a["path"] == "/"


async def test_logout_without_a_session_still_clears_and_succeeds(server):
    async with _client() as c:
        r = await c.post(LOGOUT, headers={"origin": BASE})
    assert r.status_code == 204
    assert server.revoked == []
    assert _attrs(_set_cookies(r)[0])["max-age"] == "0"
