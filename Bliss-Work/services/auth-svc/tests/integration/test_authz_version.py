"""F-06: stale authorization is rejected the moment a change is committed.

Real signed JWTs, the real ASGI app, the real database and a REAL Redis
(AUTHZ_TEST_REDIS_URL, default the scratch one) — nothing about the version
check is mocked. `owner_world.call` is not used here because it bypasses token
verification, which is exactly what is under test.
"""
from __future__ import annotations

import asyncio
import os

import httpx
import pytest
import pytest_asyncio
from redis import asyncio as aioredis

from authz_version import SENTINEL_KEY, AuthzGuard
from app import authz_publish
from app.security import auth_dep
from app.security.keys import mint_access_token
from tests.integration.conftest import _stub_admin_jwks_fetch
from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures)
from tests.integration.owner_world import _body, _role_path

pytestmark = pytest.mark.integration

URL = os.environ.get("AUTHZ_TEST_REDIS_URL", "redis://127.0.0.1:55445/0")


@pytest_asyncio.fixture
async def rds():
    c = aioredis.from_url(URL, decode_responses=True, socket_timeout=0.3, socket_connect_timeout=0.3)
    await c.flushdb()
    yield c
    await c.flushdb()
    await c.aclose()


@pytest_asyncio.fixture
async def env(world, rds, monkeypatch):
    """The real guard and publisher, pointed at real Redis, with real signature checks."""
    from app.routes import auth as auth_routes

    _stub_admin_jwks_fetch(monkeypatch)
    monkeypatch.setattr(auth_routes, "engine", world.engine)  # /auth/me and /auth/logout
    pub = authz_publish.AuthzPublisher(rds)
    monkeypatch.setattr(authz_publish, "publisher", pub)
    monkeypatch.setattr(authz_publish, "engine", world.engine)
    monkeypatch.setattr(auth_dep, "_authz_guard", AuthzGuard(rds, service="test"))
    await pub.reconcile()  # what the background loop does every ~20 s
    return {"world": world, "pub": pub, "redis": rds}


async def _av(world, name: str) -> int:
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return await service.authz_version_of(conn, world[name])


async def token(world, name: str, *, roles=None, av=None) -> str:
    role = roles or ["org_admin" if name in ("O", "A", "B") else "member"]
    t, _ = mint_access_token(
        user_id=world[name], org_id=world.org_id, roles=role, username=name,
        session_id=world.families[name], authz_version=av if av is not None else await _av(world, name),
    )
    return t


async def http(method: str, path: str, tok: str, json=None) -> httpx.Response:
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        return await c.request(method, path, json=json, headers={"authorization": f"Bearer {tok}", "origin": "http://localhost:5173"})


def _code(r: httpx.Response) -> str:
    return r.json()["error"]["code"]


def _msg(r: httpx.Response) -> str:
    return r.json()["error"]["message"]


async def _sql(world, stmt: str, **params):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        res = await conn.execute(text(stmt), params)
        return res.scalar() if res.returns_rows else None


# ── The database bumps the version for every change a token asserts ──────────
async def test_each_kind_of_change_bumps_the_version(world):
    v = await _av(world, "M")
    await _sql(world, "UPDATE user_roles SET role_id=(SELECT id FROM roles WHERE name='org_admin') WHERE user_id=:u", u=world["M"])
    assert await _av(world, "M") > v
    v = await _av(world, "M")
    await _sql(world, "UPDATE users SET status='suspended' WHERE id=:u", u=world["M"])
    assert await _av(world, "M") > v
    v = await _av(world, "N")
    await _sql(world, "DELETE FROM user_roles WHERE user_id=:u", u=world["N"])
    assert await _av(world, "N") > v


async def test_an_ownership_change_bumps_both_the_old_and_the_new_owner(world):
    vo, va, vb = await _av(world, "O"), await _av(world, "A"), await _av(world, "B")
    await _sql(world, "UPDATE orgs SET owner_user_id=:a WHERE id=:o", a=world["A"], o=world.org_id)
    assert await _av(world, "O") > vo and await _av(world, "A") > va
    assert await _av(world, "B") == vb  # a bystander is untouched


async def test_ordinary_logout_does_not_bump_but_security_revocations_do(world):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        v = await service.authz_version_of(conn, world["M"])
        # a plain logout revokes the family by token; it is not a security event
        await conn.execute(text("UPDATE refresh_tokens SET revoked=true WHERE user_id=:u"), {"u": world["M"]})
        assert await service.authz_version_of(conn, world["M"]) == v
        await service.revoke_family_by_id(conn, world["M"], world.families["M"])
        assert await service.authz_version_of(conn, world["M"]) > v


# ── Minting uses the current state ───────────────────────────────────────────
async def test_a_new_session_and_a_refresh_carry_the_current_version_and_roles(world, monkeypatch):
    import jwt as pyjwt

    _stub_admin_jwks_fetch(monkeypatch)  # installs the throwaway signing key

    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        before = pyjwt.decode((await service.build_session(conn, world["A"]))[0].accessToken, options={"verify_signature": False})
    await _sql(world, "UPDATE user_roles SET role_id=(SELECT id FROM roles WHERE name='member') WHERE user_id=:u", u=world["A"])
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        raw, _ = await service.issue_refresh_token(conn, user_id=world["A"], family_id=world.families["A"])
        refreshed, _ = await service.rotate_refresh_token(conn, raw)
        after = pyjwt.decode(refreshed.accessToken, options={"verify_signature": False})
    assert after["av"] > before["av"] and after["roles"] == ["member"]  # refresh reads CURRENT state


# ── Immediate rejection, end to end ──────────────────────────────────────────
async def test_a_current_token_works(env):
    w = env["world"]
    assert (await http("GET", "/auth/members", await token(w, "A"))).status_code == 200


async def test_stale_after_role_demotion(env):
    w = env["world"]
    old_a = await token(w, "A")
    r = await http("PATCH", _role_path(w, "A"), await token(w, "O"), {"role": "member"})
    assert r.status_code == 200, r.text
    stale = await http("GET", "/auth/members", old_a)  # immediately: no sleep, no reconcile
    assert (stale.status_code, _msg(stale)) == (401, "stale_authorization")


async def test_stale_after_suspension(env):
    w = env["world"]
    old_m = await token(w, "M")
    assert (await http("GET", "/auth/me", old_m)).status_code == 200
    assert (await http("POST", f"/auth/members/{w['M']}/deactivate", await token(w, "O"))).status_code == 200
    assert (await http("GET", "/auth/me", old_m)).status_code == 401


async def test_stale_after_ownership_transfer_for_both_parties(env):
    w = env["world"]
    old_o, old_a = await token(w, "O"), await token(w, "A")
    body = {**_body(w, "A", "org_admin"), "stepUp": w.step_up("O")}
    r = await http("POST", TRANSFER, old_o, body)
    assert r.status_code == 200, r.text
    assert (await http("GET", "/auth/members", old_o)).status_code == 401
    assert (await http("GET", "/auth/members", old_a)).status_code == 401
    assert (await http("GET", "/auth/members", await token(w, "A"))).status_code == 200  # a fresh token works


async def test_stale_after_an_admin_ends_a_session(env):
    w = env["world"]
    old_n = await token(w, "N")
    r = await http("DELETE", f"/auth/members/{w['N']}/sessions/{w.families['N']}", await token(w, "A"))
    assert r.status_code == 204, r.text
    assert (await http("GET", "/auth/me", old_n)).status_code == 401


# The actor is a NON-Owner admin (A): the version bump is made by database
# triggers, so it must not matter who asked for the change.
async def test_stale_after_a_non_owner_admin_demotes_an_admin(env):
    w = env["world"]
    old_b = await token(w, "B")
    assert (await http("GET", "/auth/members", old_b)).status_code == 200
    r = await http("PATCH", _role_path(w, "B"), await token(w, "A"), {"role": "member"})
    assert r.status_code == 200, r.text
    stale = await http("GET", "/auth/members", old_b)  # immediately: no sleep, no reconcile
    assert (stale.status_code, _msg(stale)) == (401, "stale_authorization")
    # A fresh token carries the new role and no longer opens admin routes...
    assert (await http("GET", "/auth/members", await token(w, "B", roles=["member"]))).status_code == 403
    # ...and a claim that still says admin cannot mutate: the database decides.
    claims_admin = await token(w, "B", roles=["org_admin"])
    assert (await http("PATCH", _role_path(w, "M"), claims_admin, {"role": "org_admin"})).status_code == 403
    assert await w.roles("M") == ["member"]


async def test_stale_after_a_non_owner_admin_promotes_a_member(env):
    w = env["world"]
    old_m = await token(w, "M")
    assert (await http("GET", "/auth/me", old_m)).status_code == 200
    r = await http("PATCH", _role_path(w, "M"), await token(w, "A"), {"role": "org_admin"})
    assert r.status_code == 200, r.text
    assert (await http("GET", "/auth/me", old_m)).status_code == 401  # the old member-claim token is dead


async def test_stale_after_a_non_owner_admin_suspends_and_reactivates_an_admin(env):
    w = env["world"]
    old_b = await token(w, "B")
    assert (await http("POST", f"/auth/members/{w['B']}/deactivate", await token(w, "A"))).status_code == 200
    assert (await http("GET", "/auth/me", old_b)).status_code == 401
    assert (await http("POST", f"/auth/members/{w['B']}/reactivate", await token(w, "A"))).status_code == 200
    # Reactivation restores the ability to sign in, never the old token.
    assert (await http("GET", "/auth/me", old_b)).status_code == 401
    assert (await http("GET", "/auth/me", await token(w, "B"))).status_code == 200


async def test_stale_after_a_non_owner_admin_removes_an_admin(env):
    w = env["world"]
    old_b = await token(w, "B")
    assert (await http("DELETE", f"/auth/members/{w['B']}", await token(w, "A"))).status_code == 200
    assert (await http("GET", "/auth/members", old_b)).status_code == 401
    assert await w.live_tokens("B") == 0


async def test_a_non_owner_admin_cannot_change_the_owner_and_the_owners_token_stays_valid(env):
    w = env["world"]
    old_o = await token(w, "O")
    for method, path, body in (
        ("PATCH", _role_path(w, "O"), {"role": "member"}),
        ("POST", f"/auth/members/{w['O']}/deactivate", None),
        ("DELETE", f"/auth/members/{w['O']}", None),
        ("DELETE", f"/auth/members/{w['O']}/sessions/{w.families['O']}", None),
    ):
        r = await http(method, path, await token(w, "A"), body)
        assert r.status_code == 403, (method, path, r.text)
    assert (await http("GET", "/auth/members", old_o)).status_code == 200  # nothing was bumped or revoked
    assert await w.owner() == w["O"]


async def test_a_token_without_the_version_claim_is_refused(env):
    w = env["world"]
    t, _ = mint_access_token(user_id=w["A"], org_id=w.org_id, roles=["org_admin"], username="A", session_id=w.families["A"])
    assert (await http("GET", "/auth/members", t)).status_code == 401


# ── Redis problems cannot preserve stale administrative power ────────────────
async def test_redis_outage_fails_closed_for_admins_and_writes_with_one_read_fallback(env, monkeypatch):
    w = env["world"]
    dead = aioredis.from_url("redis://127.0.0.1:1/0", decode_responses=True, socket_timeout=0.2, socket_connect_timeout=0.2)
    monkeypatch.setattr(auth_dep, "_authz_guard", AuthzGuard(dead, service="test"))
    admin, member = await token(w, "A"), await token(w, "M")
    r = await http("GET", "/auth/members", admin)
    assert (r.status_code, _msg(r)) == (503, "authorization_unavailable")
    assert (await http("POST", f"/auth/members/{w['N']}/deactivate", admin)).status_code == 503
    assert (await http("GET", "/auth/me", member)).status_code == 200  # the one documented fallback
    assert (await http("POST", "/auth/logout", member)).status_code != 200  # a write is not covered by it


async def test_a_mutation_whose_versions_cannot_be_published_is_not_reported_as_done(env, monkeypatch):
    w = env["world"]
    dead = aioredis.from_url("redis://127.0.0.1:1/0", decode_responses=True, socket_timeout=0.2, socket_connect_timeout=0.2)
    owner = await token(w, "O")
    monkeypatch.setattr(auth_dep, "_authz_guard", AuthzGuard(env["redis"], service="test"))  # let the request in
    monkeypatch.setattr(authz_publish, "publisher", authz_publish.AuthzPublisher(dead))  # but Redis dies before publish
    r = await http("PATCH", _role_path(w, "A"), owner, {"role": "member"})
    assert (r.status_code, _code(r)) == (503, "AUTHZ_PROPAGATION_PENDING")
    assert await w.roles("A") == ["member"]  # committed...
    monkeypatch.setattr(authz_publish, "publisher", env["pub"])  # ...and the reconciler repairs Redis
    await env["pub"].reconcile()
    assert (await http("GET", "/auth/members", await token(w, "A", roles=["org_admin"], av=1))).status_code == 401


async def test_a_flushed_redis_fails_closed_until_the_publisher_restores_it(env):
    w = env["world"]
    old_a = await token(w, "A")
    assert (await http("PATCH", _role_path(w, "A"), await token(w, "O"), {"role": "member"})).status_code == 200
    await env["redis"].flushdb()  # Redis restarted empty: every key and the sentinel are gone
    fresh_admin = await token(w, "B")
    assert (await http("GET", "/auth/members", fresh_admin)).status_code == 503
    await env["pub"].reconcile()  # the next pass republishes the recent window, then the sentinel
    assert (await http("GET", "/auth/members", fresh_admin)).status_code == 200
    assert (await http("GET", "/auth/members", old_a)).status_code == 401  # the revocation survived the flush


async def test_a_change_made_outside_any_request_is_enforced_by_the_next_reconcile(env):
    w = env["world"]
    old_a = await token(w, "A")
    await _sql(w, "UPDATE users SET status='suspended' WHERE id=:u", u=w["A"])  # direct SQL: no middleware ran
    assert (await http("GET", "/auth/members", old_a)).status_code == 200  # the documented window (<= one reconcile interval)
    await env["pub"].reconcile()
    assert (await http("GET", "/auth/members", old_a)).status_code == 401


async def test_the_sentinel_is_only_set_after_a_successful_pass(env, monkeypatch):
    await env["redis"].delete(SENTINEL_KEY)

    async def boom(*a, **k):
        raise ConnectionError("redis went away mid-pass")

    monkeypatch.setattr(env["pub"], "publish", boom)
    with pytest.raises(ConnectionError):
        await env["pub"].reconcile()
    assert await env["redis"].get(SENTINEL_KEY) is None  # an incomplete Redis is never declared ready


async def test_a_lower_version_never_overwrites_a_higher_one(env):
    r = env["redis"]
    await env["pub"].publish({"u-x": 7})
    await env["pub"].publish({"u-x": 3})  # a late, out-of-order publish
    assert await r.get("authz:v:u-x") == "7"


# ── Concurrency ──────────────────────────────────────────────────────────────
async def test_concurrent_changes_leave_redis_equal_to_the_database(env):
    w = env["world"]
    old_a = await token(w, "A")
    owner = await token(w, "O")
    rs = await asyncio.gather(
        http("PATCH", _role_path(w, "A"), owner, {"role": "member"}),
        http("PATCH", _role_path(w, "A"), owner, {"role": "org_admin"}),
        http("POST", f"/auth/members/{w['M']}/deactivate", owner),
        http("POST", f"/auth/members/{w['N']}/deactivate", owner),
    )
    assert all(r.status_code in (200, 409) for r in rs), [r.text for r in rs]
    await env["pub"].flush_pending()
    for name in ("A", "M", "N"):
        assert int(await env["redis"].get(f"authz:v:{w[name]}")) == await _av(w, name)
    assert (await http("GET", "/auth/members", old_a)).status_code == 401


# ── `super_admin` is a platform role, never something the database can grant ────
def test_super_admin_can_only_be_minted_by_the_super_admin_login():
    with pytest.raises(ValueError):
        mint_access_token(user_id="u", org_id="o", roles=["super_admin"], username="x")
    token, _ = mint_access_token(user_id="u", org_id="o", roles=["super_admin"], username="x", allow_super_admin=True)
    assert token


async def test_a_super_admin_row_in_the_roles_table_never_reaches_a_token(world):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("INSERT INTO roles (name) VALUES ('super_admin') ON CONFLICT DO NOTHING"))
        await conn.execute(
            text("INSERT INTO user_roles (user_id, role_id, org_id) SELECT :u, id, :o FROM roles WHERE name='super_admin'"),
            {"u": world["M"], "o": world.org_id},
        )
        assert "super_admin" not in await service.roles_for_user(conn, world["M"])
        await conn.execute(text("DELETE FROM user_roles WHERE user_id=:u AND role_id=(SELECT id FROM roles WHERE name='super_admin')"), {"u": world["M"]})
        await conn.execute(text("DELETE FROM roles WHERE name='super_admin'"))
