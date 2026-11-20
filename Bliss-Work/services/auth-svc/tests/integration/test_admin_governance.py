"""F-11 (amended): which admin actions stay with the Owner.

Any live admin may SUSPEND or REMOVE another admin. A non-Owner admin may still
not demote or reactivate an admin, nor grant `org_admin` (role change or
invite); the Owner may do all of it. Ordinary members stay within every admin's
authority, and the Owner's own protection (Phase 3) wins over everything: no
admin can suspend, remove or demote the Owner. Real app, real rows, no mocks.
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


async def test_an_admin_can_suspend_another_admin(world, call):
    method, path = _status_path(world, "B", "deactivate")
    r = await call("A", method, path)
    assert r.status_code == 200, r.text
    assert r.json()["status"] == "suspended"
    assert await world.live_tokens("B") == 0  # every session of the suspended admin is revoked


async def test_an_admin_can_remove_another_admin(world, call):
    method, path = _status_path(world, "B", "remove")
    r = await call("A", method, path)
    assert r.status_code == 200, r.text
    assert r.json()["status"] == "removed"
    assert await world.roles("B") == []  # the admin grant is dropped with the membership
    assert await world.live_tokens("B") == 0


@pytest.mark.parametrize(
    "actor,target,action,status",
    [("A", "B", "deactivate", "suspended"), ("B", "A", "deactivate", "suspended"),
     ("A", "B", "remove", "removed"), ("B", "A", "remove", "removed")],
)
async def test_admins_can_suspend_and_remove_each_other_in_both_directions(world, call, actor, target, action, status):
    method, path = _status_path(world, target, action)
    r = await call(actor, method, path)
    assert r.status_code == 200, r.text
    assert r.json()["status"] == status
    assert await world.owner() == world["O"]  # the Owner is untouched throughout


async def test_admin_to_admin_suspend_and_remove_are_audited(world, call):
    for action, audit_action in (("deactivate", "member.deactivated"), ("remove", "member.removed")):
        target = "B" if action == "deactivate" else "A"
        method, path = _status_path(world, target, action)
        assert (await call("O" if target == "A" else "A", method, path)).status_code == 200
        (entry,) = await world.audit(audit_action)
        assert entry["target"] == world[target]
        assert entry["actor"] == world["O" if target == "A" else "A"]
        assert entry["meta"]["targetRole"] == "org_admin"
        assert entry["meta"]["to"] == ("suspended" if action == "deactivate" else "removed")


async def test_removing_an_ordinary_member_is_not_tagged_as_admin_to_admin(world, call):
    assert (await call("A", "DELETE", f"/auth/members/{world['M']}")).status_code == 200
    (entry,) = await world.audit("member.removed")
    assert "targetRole" not in entry["meta"]


async def test_two_admins_acting_on_each_other_concurrently_leave_exactly_one_standing(world):
    """Real concurrent transactions on two connections (the `call` helper swaps a
    process-global dependency override, so it cannot run two principals at once)."""
    import asyncio

    from fastapi import HTTPException

    from app.routes.members_service import set_status_tx

    async def act(actor: str, target: str):
        async with world.engine.begin() as conn:
            await service.set_org_guc(conn, world.org_id)
            return await set_status_tx(conn, world.principal(actor), world[target], "suspended")

    results = await asyncio.gather(act("A", "B"), act("B", "A"), return_exceptions=True)
    # The org-admins lock serializes them: whoever commits first wins, and the
    # loser is no longer an active admin when its turn comes.
    failures = [r for r in results if isinstance(r, HTTPException)]
    assert len(failures) == 1 and failures[0].status_code == 403, results
    assert sum(1 for r in results if not isinstance(r, BaseException)) == 1, results
    survivors = [n for n in ("A", "B") if await world.live_tokens(n) == 1]
    assert len(survivors) == 1
    assert await world.owner() == world["O"]


async def test_the_audit_api_shows_actor_target_action_timestamp_and_target_role(world, call):
    method, path = _status_path(world, "B", "remove")
    assert (await call("A", method, path)).status_code == 200
    page = (await call("O", "GET", f"/auth/audit?targetId={world['B']}&action=member.removed")).json()
    (entry,) = page["entries"]
    assert (entry["actorId"], entry["target"], entry["action"]) == (world["A"], world["B"], "member.removed")
    assert entry["at"].endswith("Z") and entry["meta"]["targetRole"] == "org_admin"
    assert (entry["meta"]["from"], entry["meta"]["to"]) == ("active", "removed")


async def test_a_non_owner_admin_can_remove_a_suspended_admin_and_nothing_regains_admin(world, call):
    assert (await call("A", *_status_path(world, "B", "deactivate"))).status_code == 200
    assert (await call("A", *_status_path(world, "B", "remove"))).status_code == 200
    assert await world.roles("B") == []
    # Reactivating the removed row is an ordinary-member reactivation: it can only
    # ever restore `member`, so remove-then-reactivate is not a route to admin.
    assert (await call("A", *_status_path(world, "B", "reactivate"))).status_code == 200
    assert await world.roles("B") == ["member"]


async def test_a_peer_suspend_racing_an_ownership_transfer_never_leaves_an_inactive_owner(world):
    """A suspends B while the Owner transfers ownership to B, on two real
    connections. Whichever order the org lock picks, B is never both owner and
    suspended (the DB trigger would refuse it, and the app refuses first)."""
    import asyncio

    from fastapi import HTTPException

    from app.routes.ownership_service import transfer_ownership_tx
    from app.routes.members_service import set_status_tx
    from app.schemas_admin import TransferOwnershipRequest

    body = TransferOwnershipRequest(
        successorUserId=world["B"], formerOwnerRole="org_admin", confirm=True, operationId=uuid.uuid4(),
        stepUp=world.step_up("O"),
    )

    async def transfer():
        async with world.engine.begin() as conn:
            await service.set_org_guc(conn, world.org_id)
            return await transfer_ownership_tx(conn, world.principal("O"), body)

    async def suspend():
        async with world.engine.begin() as conn:
            await service.set_org_guc(conn, world.org_id)
            return await set_status_tx(conn, world.principal("A"), world["B"], "suspended")

    results = await asyncio.gather(transfer(), suspend(), return_exceptions=True)
    assert not any(isinstance(r, BaseException) and not isinstance(r, HTTPException) for r in results), results
    async with world.engine.connect() as conn:
        await service.set_org_guc(conn, world.org_id)
        row = (await conn.execute(
            text("SELECT u.status FROM orgs o JOIN users u ON u.id = o.owner_user_id WHERE o.id = :o"),
            {"o": world.org_id},
        )).first()
    assert row is not None and row.status == "active", results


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


async def test_an_org_without_an_owner_still_freezes_demotion_and_admin_grants(world, call, pg_dsn):
    import asyncpg

    su = await asyncpg.connect(pg_dsn)  # superuser: how an ownerless org can exist at all
    try:
        await su.execute("SET session_replication_role = replica")
        await su.execute("UPDATE orgs SET owner_user_id = NULL WHERE id = $1", uuid.UUID(world.org_id))
    finally:
        await su.close()
    r = await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})
    assert (r.status_code, _code(r)) == (403, GOV)
    r = await call("A", "PATCH", _role_path(world, "M"), {"role": "org_admin"})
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
