"""Authentication/authorization for every admin route module.

`require_super_admin` (app/security/auth_dep.py) gates every route in
app/admin/{routes,billing,telemetry,exemptions,audit,alerts}.py — all of them
are mounted through the single `router` in routes.py, so this file exercises
one representative GET per module rather than every endpoint.

None of these need a database: a missing/invalid/wrong-role token is
rejected by the dependency chain before any handler body runs, and a 405 is
decided by Starlette's routing before dependencies even evaluate.
"""
from __future__ import annotations

import pytest

from conftest import admin_auth_header, admin_client

pytestmark = pytest.mark.asyncio

# One representative GET per admin module.
ROUTE_PER_MODULE = {
    "routes": "/admin/v1/overview",
    "billing": "/admin/v1/credits",
    "telemetry": "/admin/v1/platforms",
    "exemptions": "/admin/v1/exemptions",
    "audit": "/admin/v1/audit",
    "alerts": "/admin/v1/alerts",
}


@pytest.mark.parametrize("path", ROUTE_PER_MODULE.values(), ids=ROUTE_PER_MODULE.keys())
async def test_missing_token_rejected(path):
    async with admin_client() as c:
        r = await c.get(path)
    assert r.status_code == 401
    assert r.json()["error"]["code"] == "unauthorized"


@pytest.mark.parametrize("path", ROUTE_PER_MODULE.values(), ids=ROUTE_PER_MODULE.keys())
async def test_invalid_token_rejected(path):
    async with admin_client() as c:
        r = await c.get(path, headers={"Authorization": "Bearer not-a-real-token"})
    assert r.status_code == 401


@pytest.mark.parametrize("path", ROUTE_PER_MODULE.values(), ids=ROUTE_PER_MODULE.keys())
async def test_non_super_admin_role_rejected(path, org_admin_token):
    """A validly-signed org_admin token must never reach an admin handler —
    super_admin is a distinct role claim only the super-admin login mints."""
    async with admin_client() as c:
        r = await c.get(path, headers=admin_auth_header(org_admin_token))
    assert r.status_code == 403
    assert r.json()["error"]["code"] == "forbidden"


async def test_wrong_http_method_rejected(super_admin_token):
    """/admin/v1/overview is GET-only; routing rejects other methods before
    any dependency (including auth) is even evaluated."""
    async with admin_client() as c:
        r = await c.delete("/admin/v1/overview", headers=admin_auth_header(super_admin_token))
    assert r.status_code == 405


async def test_wrong_http_method_rejected_for_exemptions_detail(super_admin_token):
    """/admin/v1/exemptions/{id}/audit is GET-only."""
    async with admin_client() as c:
        r = await c.post(
            "/admin/v1/exemptions/not-a-real-id/audit", headers=admin_auth_header(super_admin_token)
        )
    assert r.status_code == 405


async def test_exemption_create_requires_auth_before_validating_body():
    """A malformed body AND a missing token both fail — but auth must win:
    the endpoint must not leak a validation error to an unauthenticated
    caller (which would confirm the route's existence/shape for free)."""
    async with admin_client() as c:
        r = await c.post("/admin/v1/exemptions", json={"not": "a valid exemption"})
    assert r.status_code == 401
