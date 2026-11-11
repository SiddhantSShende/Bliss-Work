"""ADMIN-002 / ADMIN-003 regression: pure logic, no database.

ADMIN-002: analytics:view / billing:view / ip:view / audit:view were
declared in PERMISSIONS but never attached to a require_permission()
dependency anywhere in admin/routes.py, so a narrower admin role than
super_admin would have silently inherited access to them instead of being
refused. super_admin itself is unaffected either way (ROLE_PERMISSIONS
grants it every permission) — these tests pin the dependency's own
allow/deny logic directly, not an end-to-end request.

ADMIN-003: update_admin_settings's attribution_note accepted any
JSON-serializable value of any size. These tests call the handler directly;
the new validation raises before the function ever reaches `auth_db()`, so
no database is needed to exercise it.
"""
from __future__ import annotations

import pytest

pytest.importorskip("fastapi", reason="auth-svc deps not installed locally; CI installs requirements.txt.")

from fastapi import HTTPException  # noqa: E402

from app.admin.routes import PERMISSIONS, ROLE_PERMISSIONS, SettingsUpdate, require_permission, update_admin_settings  # noqa: E402
from app.security.auth_dep import Principal  # noqa: E402

pytestmark = pytest.mark.asyncio


def _principal(roles: list[str]) -> Principal:
    return Principal(user_id="u1", org_id="o1", roles=roles, username="tester")


async def test_super_admin_holds_every_declared_permission():
    assert ROLE_PERMISSIONS["super_admin"] == set(PERMISSIONS)


@pytest.mark.parametrize("permission", ["analytics:view", "billing:view", "ip:view", "audit:view"])
async def test_super_admin_passes_every_newly_wired_permission(permission):
    p = _principal(["super_admin"])
    assert await require_permission(permission)(principal=p) is p


@pytest.mark.parametrize("permission", ["analytics:view", "billing:view", "ip:view", "audit:view"])
async def test_a_role_without_the_permission_is_refused(permission):
    # Simulates the narrower-role scenario ADMIN-002 was about: a role that
    # exists in principal.roles but has no entry in ROLE_PERMISSIONS (or an
    # entry that doesn't include this permission) must be refused, not
    # silently admitted the way a plain AdminDep would have admitted it.
    p = _principal(["org_admin"])
    with pytest.raises(HTTPException) as exc:
        await require_permission(permission)(principal=p)
    assert exc.value.status_code == 403


async def test_attribution_note_must_be_a_string():
    body = SettingsUpdate(values={"attribution_note": 12345})
    with pytest.raises(HTTPException) as exc:
        await update_admin_settings(body=body, principal=_principal(["super_admin"]))
    assert exc.value.status_code == 400
    assert "string" in exc.value.detail


async def test_attribution_note_has_a_length_cap():
    body = SettingsUpdate(values={"attribution_note": "x" * 4001})
    with pytest.raises(HTTPException) as exc:
        await update_admin_settings(body=body, principal=_principal(["super_admin"]))
    assert exc.value.status_code == 400
    assert "4000" in exc.value.detail


async def test_unknown_setting_key_still_rejected_before_any_db_access():
    # Pre-existing behavior (not part of this fix) — pinned here so this
    # file's "no DB needed" claim has one more data point confirming the
    # handler validates before touching auth_db().
    body = SettingsUpdate(values={"not_a_real_setting": "x"})
    with pytest.raises(HTTPException) as exc:
        await update_admin_settings(body=body, principal=_principal(["super_admin"]))
    assert exc.value.status_code == 400
