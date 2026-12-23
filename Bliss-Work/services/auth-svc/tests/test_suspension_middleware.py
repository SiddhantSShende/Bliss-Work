"""SuspendedOrgMiddleware: owners/admins of a suspended org reach billing and
sign-out, nothing else. Pure ASGI test — no database, no Redis."""
from __future__ import annotations

from types import SimpleNamespace

import httpx
import pytest
from starlette.applications import Starlette
from starlette.middleware.base import BaseHTTPMiddleware
from starlette.responses import JSONResponse
from starlette.routing import Route

from app.billing.suspension import SuspendedOrgMiddleware, admin_path_allowed

pytestmark = pytest.mark.asyncio


def make_app(principal, suspended_orgs=("o1",)):
    async def ok(request):
        return JSONResponse({"ok": True})

    paths = ["/auth/billing/status", "/auth/billing/handover", "/auth/me", "/auth/orgs", "/auth/orgs/mine", "/auth/logout", "/auth/refresh",
             "/auth/orgs/o1/switch", "/auth/mfa/challenge/verify", "/config/client", "/auth/mfa/disable", "/auth/members", "/auth/invites", "/auth/org/delete", "/auth/invites/batch",
             "/auth/members/u1/role", "/auth/members/extra", "/auth/sessions", "/healthz"]
    routes = [Route(p, ok, methods=["GET", "POST", "PATCH", "DELETE"]) for p in paths]
    app = Starlette(routes=routes)

    async def is_suspended(org_id):
        return org_id in suspended_orgs

    app.add_middleware(SuspendedOrgMiddleware, is_suspended=is_suspended)

    class SetPrincipal(BaseHTTPMiddleware):
        async def dispatch(self, request, call_next):
            request.state.principal = principal
            return await call_next(request)

    app.add_middleware(SetPrincipal)  # outermost: identifies the caller first, like PrincipalMiddleware
    return app


def P(roles=("org_admin",), org="o1"):
    return SimpleNamespace(roles=list(roles), org_id=org, user_id="u1")


async def call(app, method, path):
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
        return await c.request(method, path)


@pytest.mark.parametrize("method,path", [
    ("GET", "/auth/billing/status"), ("POST", "/auth/billing/handover"), ("GET", "/auth/me"), ("GET", "/auth/orgs"), ("GET", "/auth/orgs/mine"),
    ("POST", "/auth/logout"), ("POST", "/auth/refresh"), ("POST", "/auth/orgs/o1/switch"), ("GET", "/healthz"),
    # Completing the org switch the line above starts, and the client's own config document.
    ("POST", "/auth/mfa/challenge/verify"), ("GET", "/config/client"),
])
async def test_admins_of_a_suspended_org_keep_billing_identity_and_signout(method, path):
    assert (await call(make_app(P()), method, path)).status_code == 200


@pytest.mark.parametrize("method,path", [
    ("GET", "/auth/members"), ("POST", "/auth/invites"), ("POST", "/auth/org/delete"), ("POST", "/auth/invites/batch"),
    ("PATCH", "/auth/members/u1/role"), ("DELETE", "/auth/members"),
    ("POST", "/auth/mfa/disable"),          # next door to the challenge, and still not for a suspended org
    ("POST", "/config/client"),             # only the GET document is allowlisted
    ("GET", "/auth/mfa/challenge/verify"),  # only the POST that completes a switch
])
async def test_everything_else_is_blocked_for_them_with_a_clear_code(method, path):
    r = await call(make_app(P()), method, path)
    assert r.status_code == 403 and r.json()["error"]["code"] == "ORG_SUSPENDED"


async def test_a_healthy_org_other_orgs_and_super_admins_are_untouched():
    assert (await call(make_app(P(org="o2")), "GET", "/auth/members")).status_code == 200
    assert (await call(make_app(P(roles=("super_admin",))), "GET", "/auth/members")).status_code == 200
    assert (await call(make_app(None), "GET", "/auth/members")).status_code == 200   # unauthenticated: not this middleware's job


async def test_restoring_the_org_removes_the_block():
    assert (await call(make_app(P(), suspended_orgs=()), "GET", "/auth/members")).status_code == 200


def test_allowlist_is_method_aware():
    assert admin_path_allowed("GET", "/auth/billing/status")
    assert not admin_path_allowed("DELETE", "/auth/billing/status")
    assert not admin_path_allowed("GET", "/auth/org/delete")
    assert not admin_path_allowed("POST", "/auth/members")
    assert not admin_path_allowed("GET", "/auth/members")          # "/auth/me" must not be a prefix of it
    assert not admin_path_allowed("GET", "/auth/billing/status/x")
    assert not admin_path_allowed("POST", "/auth/orgs/o1/switch/extra")
