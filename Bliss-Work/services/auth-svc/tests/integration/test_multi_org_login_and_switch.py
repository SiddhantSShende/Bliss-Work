"""Two regressions found by the 2026-12-09 bug hunt, against a real Postgres.

AU-01  A multi-org identity whose last-used org cannot be entered (subscription
       suspended for a non-admin, deletion pending for a non-owner) was refused
       at login for EVERY org: `default_membership` picked the unusable org,
       `build_session` raised 403, and nothing ever moved `last_user_id`.
AU-02  `POST /auth/orgs/{id}/switch` minted a brand-new 30-day refresh session
       from nothing but a valid access token. Logout revokes the refresh family
       but does not bump authz_version, so a stolen/leaked access token survived
       sign-out for its TTL and could be exchanged for a durable session.
"""
from __future__ import annotations

import uuid

import pytest
from fastapi import HTTPException
from sqlalchemy import text
from starlette.responses import Response

from app import service
from app.routes import auth as auth_routes
from app.security.auth_dep import Principal
from tests.integration.test_aeiv_billing import env  # noqa: F401  (shared fixture: org/q helpers)
from tests.integration.test_billing_notices import add_user

pytestmark = pytest.mark.integration


async def _identity(env, memberships: list[str], *, last: str | None) -> object:
    """One identity owning the given memberships (users.id)."""
    iid = str(uuid.uuid4())
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(
            text("INSERT INTO identities (id, email_bidx, password_hash, last_user_id) VALUES (:i, :b, 'x', :l)"),
            {"i": iid, "b": uuid.uuid4().bytes, "l": last},
        )
        for n, uid in enumerate(memberships):
            await c.execute(
                text("UPDATE users SET identity_id = :i, created_at = now() + make_interval(secs => :n) WHERE id = :u"),
                {"i": iid, "u": uid, "n": n},
            )

    class Ident:
        id = iid
        last_user_id = last

    return Ident


async def _lapse_trial(env, org_id: str) -> None:
    # The state machine reads the stored FACTS and the live clock (see
    # test_org_suspension): an expired trial with no payment suspends plain members.
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(
            text("UPDATE organization_subscriptions SET trial_ends_at = now() - interval '10 days' WHERE org_id = :o"),
            {"o": org_id},
        )


async def _default(env, ident) -> str | None:
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        return await service.default_membership(c, ident)


async def test_login_skips_a_suspended_last_used_org_for_a_usable_one(env):
    suspended_org, healthy_org = await env.org(), await env.org()
    in_suspended = await add_user(env, suspended_org, "member")
    in_healthy = await add_user(env, healthy_org, "member")
    await _lapse_trial(env, suspended_org)
    ident = await _identity(env, [in_suspended, in_healthy], last=in_suspended)
    assert await _default(env, ident) == in_healthy


async def test_login_skips_an_org_pending_deletion_for_a_usable_one(env):
    doomed_org, healthy_org = await env.org(), await env.org()
    in_doomed = await add_user(env, doomed_org, "member")
    in_healthy = await add_user(env, healthy_org, "member")
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE orgs SET delete_requested_at = now() WHERE id = :o"), {"o": doomed_org})
    ident = await _identity(env, [in_doomed, in_healthy], last=in_doomed)
    assert await _default(env, ident) == in_healthy


async def test_login_keeps_the_last_used_org_when_it_is_usable(env):
    first_org, second_org = await env.org(), await env.org()
    first, second = await add_user(env, first_org, "member"), await add_user(env, second_org, "member")
    ident = await _identity(env, [first, second], last=second)
    assert await _default(env, ident) == second           # last-used wins over oldest


async def test_login_keeps_the_original_choice_when_nothing_is_usable(env):
    # Both orgs lapsed: the caller's specific 403 ("organization subscription is
    # suspended ...") must still be the answer, so the last-used one is returned.
    a, b = await env.org(), await env.org()
    ua, ub = await add_user(env, a, "member"), await add_user(env, b, "member")
    await _lapse_trial(env, a)
    await _lapse_trial(env, b)
    ident = await _identity(env, [ua, ub], last=ub)
    assert await _default(env, ident) == ub


async def test_an_admin_of_the_suspended_org_may_still_open_it(env):
    # Owners/admins sign in to a suspended org to renew it — it stays "usable".
    suspended_org, other_org = await env.org(), await env.org()
    admin = await add_user(env, suspended_org, "org_admin")
    other = await add_user(env, other_org, "member")
    await _lapse_trial(env, suspended_org)
    ident = await _identity(env, [admin, other], last=admin)
    assert await _default(env, ident) == admin


async def test_switch_refuses_a_token_whose_session_was_signed_out(env, monkeypatch):
    monkeypatch.setattr(auth_routes, "engine", env.engine)
    org_a, org_b = await env.org(), await env.org()
    ua, ub = await add_user(env, org_a, "member"), await add_user(env, org_b, "member")
    await _identity(env, [ua, ub], last=ua)

    family = str(uuid.uuid4())
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        raw, _ = await service.issue_refresh_token(c, user_id=ua, family_id=family)
    principal = Principal(user_id=ua, org_id=org_a, roles=["member"], username="u", sid=family)

    # While the session is alive the guard passes (the switch proceeds past it) ...
    from app.routes.members_service import require_live_member

    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await require_live_member(c, principal)

    # ... and after logout the same, still-unexpired access token is refused.
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await service.revoke_family_by_token(c, raw)
    request = _request()
    with pytest.raises(HTTPException) as refused:
        await auth_routes.switch_org(org_b, Response(), request, principal)
    assert refused.value.status_code == 403
    # Nothing was minted: no new refresh family exists for the target membership.
    rows = await env.q("SELECT count(*) AS n FROM refresh_tokens WHERE user_id = :u", u=ub)
    assert rows[0]["n"] == 0


def _request():
    from starlette.requests import Request

    return Request({"type": "http", "method": "POST", "path": "/", "headers": [], "client": ("203.0.113.9", 1)})
