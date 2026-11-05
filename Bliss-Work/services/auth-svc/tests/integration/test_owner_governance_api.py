"""Owner governance through the real app and a real Postgres: organization
deletion, session protection, live authorization and the transfer's side
effects. Fixtures are in owner_world.py; every assertion reads the database.

    TEST_DATABASE_URL=postgresql://postgres:scratch@127.0.0.1:55444/postgres \\
        .venv/bin/python -m pytest tests/integration/test_owner_governance_api.py -q
"""
from __future__ import annotations

import asyncpg
import pytest
from sqlalchemy import text

from owner_world import *  # noqa: F401,F403 - fixtures + helpers
from owner_world import TRANSFER, Principal, _body, _code, _role_path, httpx, service, uuid

pytestmark = pytest.mark.integration

DELETE, CANCEL = "/auth/org/delete", "/auth/org/delete/cancel"


def _slug(w) -> str:
    return f"own-{w.org_id}"


async def _org(w) -> dict:
    async with w.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        r = (await conn.execute(text("SELECT delete_requested_at, purge_after, deleted_at FROM orgs WHERE id=:o"), {"o": w.org_id})).first()
    return {"requested": r.delete_requested_at, "purge_after": r.purge_after, "deleted": r.deleted_at}


async def _set(w, sql: str, **p):
    async with w.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text(sql), p)


# ── F-01: organization deletion is the Owner's alone ────────────────────────
async def test_owner_schedules_deletion_others_are_signed_out_owner_is_not(world, call):
    r = await call("O", "POST", DELETE, {"slug": _slug(world)})
    assert r.status_code == 200, r.text
    assert (await _org(world))["purge_after"] is not None
    assert await world.live_tokens("O") == 1  # can still cancel
    for other in ("A", "B", "M", "N"):
        assert await world.live_tokens(other) == 0
    assert len(await world.audit("org.delete_requested")) == 1


async def test_admin_cannot_schedule_deletion_and_the_attempt_is_audited(world, call):
    r = await call("A", "POST", DELETE, {"slug": _slug(world)})
    assert r.status_code == 403 and _code(r) == "OWNER_REQUIRED"
    assert (await _org(world))["purge_after"] is None
    assert await world.live_tokens("O") == 1 and await world.live_tokens("A") == 1  # nobody was signed out
    [denied] = await world.audit("org.delete_denied")
    assert denied["actor"] == world["A"] and denied["meta"]["code"] == "OWNER_REQUIRED"


async def test_member_and_forged_admin_claim_cannot_schedule_deletion(world, call):
    for who in ("M", world.principal("M", claim="org_admin")):
        r = await call(who, "POST", DELETE, {"slug": _slug(world)})
        assert r.status_code == 403 and _code(r) == "INSUFFICIENT_ROLE_PERMISSIONS"
    assert (await _org(world))["purge_after"] is None
    assert len(await world.audit("org.delete_denied")) == 2


async def test_a_former_owner_cannot_reuse_stale_authorization(world, call):
    assert (await call("O", "POST", TRANSFER, _body(world, "A", "org_admin"))).status_code == 200
    r = await call("O", "POST", DELETE, {"slug": _slug(world)})  # O still holds an org_admin token AND role
    assert r.status_code == 403 and _code(r) == "OWNER_REQUIRED"
    assert (await _org(world))["purge_after"] is None
    assert (await call("A", "POST", DELETE, {"slug": _slug(world)})).status_code == 200  # the new owner can


async def test_an_expired_or_revoked_owner_session_cannot_schedule_deletion(world, call):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("UPDATE refresh_tokens SET revoked=true WHERE user_id=:u"), {"u": world["O"]})
    r = await call("O", "POST", DELETE, {"slug": _slug(world)})
    assert r.status_code == 403 and "session" in r.json()["error"]["message"]
    assert (await _org(world))["purge_after"] is None


async def test_an_org_without_an_owner_cannot_be_deleted_in_product(world, call, pg_dsn):
    c = await asyncpg.connect(pg_dsn)
    try:  # the only way to get here is to bypass the guards (superuser replica role)
        await c.execute("SET session_replication_role = replica")
        await c.execute("UPDATE orgs SET owner_user_id=NULL WHERE id=$1", uuid.UUID(world.org_id))
    finally:
        await c.close()
    r = await call("A", "POST", DELETE, {"slug": _slug(world)})
    assert r.status_code == 403 and _code(r) == "OWNER_REQUIRED" and "no owner" in r.json()["error"]["message"]


async def test_typed_slug_confirmation_is_still_required(world, call):
    r = await call("O", "POST", DELETE, {"slug": "not-the-slug"})
    assert r.status_code == 400 and (await _org(world))["purge_after"] is None


async def test_owner_can_cancel_after_everyone_else_was_signed_out(world, call):
    assert (await call("O", "POST", DELETE, {"slug": _slug(world)})).status_code == 200
    denied = await call("A", "POST", CANCEL)  # A's sessions were revoked too, and A is not the owner
    assert denied.status_code == 403
    r = await call("O", "POST", CANCEL)
    assert r.status_code == 200 and (await _org(world))["purge_after"] is None
    assert len(await world.audit("org.delete_cancelled")) == 1


async def test_admin_cancel_attempt_is_refused_and_audited(world, call):
    # Deletion pending, but B's session is still live (set directly, not via the
    # API, which would have signed B out): the refusal is about ownership.
    await _set(world, "UPDATE orgs SET delete_requested_at=now(), purge_after=now()+interval '7 days' WHERE id=:o", o=world.org_id)
    r = await call("B", "POST", CANCEL)
    assert r.status_code == 403 and _code(r) == "OWNER_REQUIRED"
    assert (await _org(world))["purge_after"] is not None
    assert [e["actor"] for e in await world.audit("org.delete_cancel_denied")] == [world["B"]]


async def test_only_the_owner_may_sign_in_while_deletion_is_pending(world, sa_engine):
    async def pending(who: str) -> bool:
        async with sa_engine.begin() as conn:
            await service.set_bypass_rls(conn)
            return await service.org_pending_deletion(conn, world[who])

    assert [await pending(w) for w in "OAM"] == [False, False, False]
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("UPDATE orgs SET delete_requested_at=now(), purge_after=now()+interval '7 days' WHERE id=:o"), {"o": world.org_id})
    assert [await pending(w) for w in "OAM"] == [False, True, True]
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("UPDATE orgs SET delete_requested_at=now()-interval '8 days', purge_after=now()-interval '1 day' WHERE id=:o"), {"o": world.org_id})
        await conn.execute(text("UPDATE orgs SET deleted_at=now() WHERE id=:o"), {"o": world.org_id})
    assert [await pending(w) for w in "OAM"] == [True, True, True]  # purged: closed to everyone


async def test_ownership_cannot_be_transferred_while_deletion_is_pending(world, call):
    assert (await call("O", "POST", DELETE, {"slug": _slug(world)})).status_code == 200
    r = await call("O", "POST", TRANSFER, _body(world, "A"))
    assert r.status_code == 409 and _code(r) == "ORG_DELETION_PENDING"
    assert await world.owner() == world["O"]


# ── F-04: the Owner's sessions ──────────────────────────────────────────────
def _session(w, who: str) -> str:
    return f"/auth/members/{w[who]}/sessions/{w.families[who]}"


async def test_admins_cannot_end_the_owners_sessions(world, call):
    r = await call("A", "DELETE", _session(world, "O"))
    assert r.status_code == 403 and _code(r) == "INSUFFICIENT_ROLE_PERMISSIONS"
    assert await world.live_tokens("O") == 1


async def test_members_cannot_end_anyones_sessions(world, call):
    for target in ("O", "A", "N"):
        assert (await call("M", "DELETE", _session(world, target))).status_code == 403
    assert all([await world.live_tokens(w) for w in "OANM"])


async def test_the_owner_ends_others_sessions_and_admins_end_each_others_and_members(world, call):
    assert (await call("O", "DELETE", _session(world, "A"))).status_code == 204
    assert (await call("B", "DELETE", _session(world, "N"))).status_code == 204
    assert (await call("B", "DELETE", _session(world, "A"))).status_code == 204  # idempotent
    assert await world.live_tokens("A") == 0 and await world.live_tokens("N") == 0


async def test_the_owner_uses_the_self_service_route_not_the_admin_one_for_themselves(world, call):
    assert (await call("O", "DELETE", _session(world, "O"))).status_code == 409


async def test_a_revoked_admin_session_cannot_end_sessions(world, call):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("UPDATE refresh_tokens SET revoked=true WHERE user_id=:u"), {"u": world["B"]})
    assert (await call("B", "DELETE", _session(world, "N"))).status_code == 403
    assert await world.live_tokens("N") == 1


# ── F-05: one definition of "live admin" ────────────────────────────────────
async def test_live_admin_matrix(world, call):
    path, body = _role_path(world, "M"), {"role": "org_admin"}
    # an active admin passes the live check (granting admin is the Owner's alone, F-11)
    assert (await call("O", "PATCH", path, body)).status_code == 200
    await call("O", "PATCH", path, {"role": "member"})
    # suspended: user_roles rows survive suspension, so the role alone proves nothing
    await _set(world, "UPDATE users SET status='suspended' WHERE id=:u", u=world["A"])
    r = await call("A", "PATCH", path, body)
    assert r.status_code == 403 and _code(r) == "INSUFFICIENT_ROLE_PERMISSIONS"
    # removed / deleted-role admin
    await _set(world, "DELETE FROM user_roles WHERE user_id=:u", u=world["B"])
    assert (await call("B", "PATCH", path, body)).status_code == 403
    assert await world.roles("M") == ["member"]


async def test_cross_org_stale_claim_and_revoked_session_fail_live_authorization(world, call):
    path, body = _role_path(world, "M"), {"role": "org_admin"}
    foreign = Principal(user_id=world["X"], org_id=world.org_id, roles=["org_admin"], username="X", sid=world.families["X"])
    assert (await call(foreign, "PATCH", path, body)).status_code == 403  # an admin of ANOTHER org
    await _set(world, "DELETE FROM user_roles WHERE user_id=:u", u=world["N"])
    assert (await call(world.principal("N", claim="org_admin"), "PATCH", path, body)).status_code == 403  # stale/forged claim
    await _set(world, "UPDATE refresh_tokens SET revoked=true WHERE user_id=:u", u=world["B"])
    assert (await call("B", "PATCH", path, body)).status_code == 403  # revoked session
    assert await world.roles("M") == ["member"]


# ── transfer: eligibility, billing order, failure audit, limits ─────────────
async def test_a_successor_with_an_unverified_email_is_rejected(world, call):
    await _set(world, "UPDATE users SET email_verified=false WHERE id=:u", u=world["A"])
    r = await call("O", "POST", TRANSFER, _body(world, "A"))
    assert r.status_code == 422 and _code(r) == "INVALID_OWNERSHIP_SUCCESSOR" and await world.owner() == world["O"]


async def test_billing_is_never_called_for_a_caller_who_is_not_authorized(world, call, monkeypatch):
    from app import billing_client

    calls: list[tuple] = []

    async def spy(org_id, user_id, role):
        calls.append((user_id, role))

    monkeypatch.setattr(billing_client, "check_and_reserve_membership", spy)
    r = await call("A", "POST", TRANSFER, _body(world, "M", "member"))  # admin, not owner
    assert r.status_code == 403 and calls == []
    r = await call("O", "POST", TRANSFER, _body(world, "M", "member"))  # owner: M promoted, O demoted
    assert r.status_code == 200 and sorted(calls) == sorted([(world["M"], "org_admin"), (world["O"], "member")])


async def test_a_server_error_during_transfer_is_still_audited(world, call, monkeypatch):
    from app.routes import ownership as ownership_routes

    async def boom(*a, **k):
        raise RuntimeError("database exploded")

    monkeypatch.setattr(ownership_routes, "transfer_ownership_tx", boom)
    with pytest.raises(RuntimeError):
        await call("O", "POST", TRANSFER, _body(world, "A"))
    [failed] = await world.audit("org.ownership_transfer_failed")
    assert failed["actor"] == world["O"] and failed["meta"]["code"] == "UNEXPECTED_ERROR"
    assert await world.owner() == world["O"]


def test_governance_routes_have_their_own_rate_limits():
    from app import rate_limit

    for path in ("/auth/org/ownership/transfer", "/auth/org/delete", "/auth/org/delete/cancel"):
        limit, window = rate_limit._SENSITIVE_LIMITS[("POST", path)]
        assert limit <= 10 and window == 60


async def test_the_transfer_route_is_actually_throttled_end_to_end():
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        codes = [(await c.post(TRANSFER, json={})).status_code for _ in range(7)]
    assert codes[:5] != [429] * 5 and codes[-1] == 429, codes
