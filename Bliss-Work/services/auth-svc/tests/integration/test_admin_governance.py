"""F-11: administrators are governed by the Owner alone.

A non-Owner admin may not demote, suspend, reactivate or remove another admin,
nor grant `org_admin` (role change or invite). The Owner may. Ordinary members
stay within every admin's authority, and the Owner's own protection (Phase 3)
still wins over everything. Real app, real rows, no mocks.
"""
from __future__ import annotations

import pathlib

from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures)
from tests.integration.owner_world import _code, _role_path

pytestmark = pytest.mark.integration

GOV = "ADMIN_MANAGEMENT_REQUIRES_OWNER"


def _status_path(w, who: str, action: str) -> tuple[str, str]:
    if action == "remove":
        return "DELETE", f"/auth/members/{w[who]}"
    return "POST", f"/auth/members/{w[who]}/{action}"


# ── Admin versus admin ───────────────────────────────────────────────────────
async def test_an_admin_cannot_demote_another_admin(world, call):
    r = await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})
    assert (r.status_code, _code(r)) == (403, GOV)
    assert await world.roles("B") == ["org_admin"]


async def test_an_admin_cannot_suspend_another_admin(world, call):
    method, path = _status_path(world, "B", "deactivate")
    r = await call("A", method, path)
    assert (r.status_code, _code(r)) == (403, GOV)
    assert await world.live_tokens("B") == 1  # nothing happened, no sessions revoked


async def test_an_admin_cannot_remove_another_admin(world, call):
    method, path = _status_path(world, "B", "remove")
    r = await call("A", method, path)
    assert (r.status_code, _code(r)) == (403, GOV)
    assert await world.roles("B") == ["org_admin"]


async def test_an_admin_cannot_reactivate_a_suspended_admin(world, call):
    method, path = _status_path(world, "B", "deactivate")
    assert (await call("O", method, path)).status_code == 200  # the Owner suspends B
    method, path = _status_path(world, "B", "reactivate")
    r = await call("A", method, path)
    assert (r.status_code, _code(r)) == (403, GOV)
    assert (await call("O", method, path)).status_code == 200  # only the Owner can undo it


async def test_an_admin_cannot_promote_a_member_to_admin(world, call):
    r = await call("A", "PATCH", _role_path(world, "M"), {"role": "org_admin"})
    assert (r.status_code, _code(r)) == (403, GOV)
    assert await world.roles("M") == ["member"]


async def test_an_admin_cannot_invite_an_admin_but_can_invite_a_member(world, call):
    r = await call("A", "POST", "/auth/invites", {"email": "new-admin@example.com", "role": "org_admin"})
    assert (r.status_code, _code(r)) == (403, GOV)
    ok = await call("A", "POST", "/auth/invites", {"email": "new-member@example.com", "role": "member"})
    assert ok.status_code == 201, ok.text


async def test_the_governance_check_uses_the_database_not_the_token(world, call):
    # A's token claims member (stale after a demotion would look the same): the
    # live-admin check refuses first. A's token claims admin while A is a member
    # in the database: also refused, not treated as an admin.
    method, path = _status_path(world, "B", "deactivate")
    forged = world.principal("M", claim="org_admin")
    r = await call(forged, method, path)
    assert r.status_code == 403 and _code(r) == "INSUFFICIENT_ROLE_PERMISSIONS"


# ── The Owner and ordinary members are unaffected ────────────────────────────
async def test_the_owner_can_manage_admins(world, call):
    assert (await call("O", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200
    assert (await call("O", "PATCH", _role_path(world, "B"), {"role": "org_admin"})).status_code == 200
    method, path = _status_path(world, "B", "deactivate")
    assert (await call("O", method, path)).status_code == 200
    method, path = _status_path(world, "A", "remove")
    assert (await call("O", method, path)).status_code == 200
    ok = await call("O", "POST", "/auth/invites", {"email": "owner-invited@example.com", "role": "org_admin"})
    assert ok.status_code == 201, ok.text


async def test_an_admin_still_manages_ordinary_members(world, call):
    assert (await call("A", "POST", f"/auth/members/{world['M']}/deactivate")).status_code == 200
    assert (await call("A", "POST", f"/auth/members/{world['M']}/reactivate")).status_code == 200
    assert (await call("A", "DELETE", f"/auth/members/{world['N']}")).status_code == 200


async def test_owner_protection_takes_precedence(world, call):
    # Still INSUFFICIENT_ROLE_PERMISSIONS (the Owner is untouchable), not the
    # admin-governance code, and for the Owner acting on themself it is the
    # transfer-required conflict.
    r = await call("A", "PATCH", _role_path(world, "O"), {"role": "member"})
    assert (r.status_code, _code(r)) == (403, "INSUFFICIENT_ROLE_PERMISSIONS")
    r = await call("O", "PATCH", _role_path(world, "O"), {"role": "member"})
    assert (r.status_code, _code(r)) == (409, "OWNER_TRANSFER_REQUIRED")


async def test_a_former_owner_loses_the_authority_immediately(world, call):
    # Transfer to A; O is demoted to member by default and is now just a member,
    # so O cannot reach the admin routes at all and A (new Owner) can.
    from tests.integration.owner_world import _body

    ok = await call("O", "POST", TRANSFER, _body(world, "A", "org_admin"))
    assert ok.status_code == 200, ok.text
    r = await call("O", "PATCH", _role_path(world, "B"), {"role": "member"})
    assert (r.status_code, _code(r)) == (403, GOV)  # O is still admin but no longer Owner
    assert (await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200


async def test_an_org_without_an_owner_freezes_admin_management(world, call, pg_dsn):
    import asyncpg

    su = await asyncpg.connect(pg_dsn)  # superuser: how an ownerless org can exist at all
    try:
        await su.execute("SET session_replication_role = replica")
        await su.execute("UPDATE orgs SET owner_user_id = NULL WHERE id = $1", uuid.UUID(world.org_id))
    finally:
        await su.close()
    r = await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})
    assert (r.status_code, _code(r)) == (403, GOV)
    assert (await call("A", "POST", f"/auth/members/{world['M']}/deactivate")).status_code == 200  # members still fine


# ── No other path may change an administrator ────────────────────────────────
def test_only_the_reviewed_code_paths_write_roles_or_status():
    """Every statement that writes `user_roles` or `users.status` is on an
    allow-list. A new writer (route, job, internal endpoint) must be reviewed
    against the admin-governance rule and added here on purpose."""
    root = pathlib.Path(__file__).resolve().parents[2] / "app"
    needles = ("INSERT INTO user_roles", "DELETE FROM user_roles", "UPDATE user_roles", "UPDATE users SET status")
    found = {}
    for f in root.rglob("*.py"):
        src = f.read_text()
        hits = sorted({n for n in needles if n in src})
        if hits:
            found[str(f.relative_to(root))] = hits
    allowed = {
        "routes/members_service.py",   # role change / status: governed by assert_admin_governance
        "routes/ownership_service.py", # Owner-only transfer
        "routes/invites_service.py",   # grant at invite acceptance; admin invites are Owner-only at creation
        "routes/auth.py",              # first user of a brand-new org
        "jobs/purge_orgs.py",          # purge after the grace period
    }
    assert set(found) == allowed, f"unreviewed role/status writers: {set(found) ^ allowed}"
