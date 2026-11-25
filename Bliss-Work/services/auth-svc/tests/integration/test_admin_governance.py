"""Admin and Owner have the same member-management authority.

Any live admin may promote a member, demote / suspend / reactivate / remove
another admin, and invite with any role — exactly as the Owner can. The one thing
that sets the Owner apart is as a TARGET: no admin can demote, suspend, remove or
otherwise change the Owner, and the Owner's own way out is an ownership transfer.
(This replaces the earlier F-11 rule that kept demote / reactivate / grant-admin
Owner-only.) Real app, real rows, no mocks.
"""
from __future__ import annotations

import pathlib

from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures)
from tests.integration.owner_world import _code, _role_path

pytestmark = pytest.mark.integration

def _status_path(w, who: str, action: str) -> tuple[str, str]:
    if action == "remove":
        return "DELETE", f"/auth/members/{w[who]}"
    return "POST", f"/auth/members/{w[who]}/{action}"


# ── Admin versus admin ───────────────────────────────────────────────────────
@pytest.mark.parametrize("actor,target", [("A", "B"), ("B", "A")])
async def test_an_admin_can_demote_another_admin(world, call, actor, target):
    r = await call(actor, "PATCH", _role_path(world, target), {"role": "member"})
    assert r.status_code == 200, r.text
    assert r.json()["roles"] == ["member"]
    assert await world.roles(target) == ["member"]
    assert await world.live_tokens(target) == 0  # claims changed: every session of the demoted admin is revoked
    assert await world.owner() == world["O"]  # the Owner is untouched
    (entry,) = await world.audit("member.role_changed")
    assert (entry["actor"], entry["target"]) == (world[actor], world[target])
    assert (entry["meta"]["from"], entry["meta"]["to"]) == (["org_admin"], "member")


async def test_a_demoted_admin_loses_admin_authority_immediately(world, call):
    assert (await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200
    # B's old token still says org_admin; the live check reads the database.
    stale_b = world.principal("B", claim="org_admin")
    r = await call(stale_b, "PATCH", _role_path(world, "M"), {"role": "org_admin"})
    assert (r.status_code, _code(r)) == (403, "INSUFFICIENT_ROLE_PERMISSIONS")
    assert await world.roles("M") == ["member"]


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


async def test_an_admin_can_reactivate_a_suspended_admin(world, call):
    method, path = _status_path(world, "B", "deactivate")
    assert (await call("O", method, path)).status_code == 200  # the Owner suspends B
    method, path = _status_path(world, "B", "reactivate")
    r = await call("A", method, path)  # a non-Owner admin undoes it
    assert r.status_code == 200, r.text
    assert r.json()["status"] == "active"
    assert await world.roles("B") == ["org_admin"]  # suspension kept the grant; reactivation does not alter it


async def test_an_admin_can_reactivate_an_admin_they_suspended_themselves(world, call):
    assert (await call("A", *_status_path(world, "B", "deactivate"))).status_code == 200
    assert (await call("A", *_status_path(world, "B", "reactivate"))).status_code == 200
    (entry,) = await world.audit("member.reactivated")
    assert (entry["actor"], entry["target"], entry["meta"]["targetRole"]) == (world["A"], world["B"], "org_admin")


async def test_an_admin_can_promote_a_member_to_admin(world, call):
    r = await call("A", "PATCH", _role_path(world, "M"), {"role": "org_admin"})
    assert r.status_code == 200, r.text
    assert r.json()["roles"] == ["org_admin"]
    assert await world.roles("M") == ["org_admin"]
    assert await world.live_tokens("M") == 0  # must sign in again to receive the new claims
    (entry,) = await world.audit("member.role_changed")
    assert (entry["actor"], entry["target"], entry["meta"]["to"]) == (world["A"], world["M"], "org_admin")


async def test_a_promoted_member_can_then_administer_others(world, call):
    assert (await call("A", "PATCH", _role_path(world, "M"), {"role": "org_admin"})).status_code == 200
    # The promotion revoked M's old sessions; M signs in again and gets admin claims.
    stale = world.principal("M", claim="org_admin")
    assert (await call(stale, "PATCH", _role_path(world, "N"), {"role": "org_admin"})).status_code == 403
    promoted = await world.new_session("M", "org_admin")
    assert (await call(promoted, "PATCH", _role_path(world, "N"), {"role": "org_admin"})).status_code == 200


async def test_an_admin_can_invite_an_admin_and_a_member(world, call):
    for email, role in (("new-admin@example.com", "org_admin"), ("new-member@example.com", "member")):
        r = await call("A", "POST", "/auth/invites", {"email": email, "role": role})
        assert r.status_code == 201, (role, r.text)


async def test_an_admin_can_remove_an_admin_after_demoting_them(world, call):
    assert (await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200
    assert (await call("A", *_status_path(world, "B", "remove"))).status_code == 200
    assert await world.roles("B") == []


async def test_authority_comes_from_the_database_not_the_token(world, call):
    # A's token claims member (stale after a demotion would look the same): the
    # live-admin check refuses first. A's token claims admin while A is a member
    # in the database: also refused, not treated as an admin.
    method, path = _status_path(world, "B", "deactivate")
    forged = world.principal("M", claim="org_admin")
    r = await call(forged, method, path)
    assert r.status_code == 403 and _code(r) == "INSUFFICIENT_ROLE_PERMISSIONS"


# ── The Owner, ordinary members and non-admins ───────────────────────────────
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


@pytest.mark.parametrize("who", ["M", "N"])
@pytest.mark.parametrize(
    "method,suffix,body",
    [("PATCH", "/role", {"role": "org_admin"}), ("POST", "/deactivate", None), ("POST", "/reactivate", None), ("DELETE", "", None)],
)
async def test_a_plain_member_cannot_do_any_admin_operation(world, call, who, method, suffix, body):
    r = await call(who, method, f"/auth/members/{world['B']}{suffix}", body)
    assert r.status_code == 403  # stopped at the route's role gate, before any policy code runs
    r = await call(who, "POST", "/auth/invites", {"email": "x@example.com", "role": "org_admin"})
    assert r.status_code == 403
    assert await world.roles("B") == ["org_admin"] and await world.roles(who) == ["member"]


async def test_a_member_cannot_promote_themself(world, call):
    r = await call("M", "PATCH", _role_path(world, "M"), {"role": "org_admin"})
    assert r.status_code == 403
    assert await world.roles("M") == ["member"]


async def test_owner_protection_takes_precedence(world, call):
    # The Owner is untouchable (INSUFFICIENT_ROLE_PERMISSIONS); for the Owner acting
    # on themself it is the transfer-required conflict.
    r = await call("A", "PATCH", _role_path(world, "O"), {"role": "member"})
    assert (r.status_code, _code(r)) == (403, "INSUFFICIENT_ROLE_PERMISSIONS")
    r = await call("O", "PATCH", _role_path(world, "O"), {"role": "member"})
    assert (r.status_code, _code(r)) == (409, "OWNER_TRANSFER_REQUIRED")


async def test_a_former_owner_who_stays_admin_is_an_ordinary_admin_and_no_longer_protected(world, call):
    from tests.integration.owner_world import _body

    ok = await call("O", "POST", TRANSFER, _body(world, "A", "org_admin"))  # O steps aside but stays admin
    assert ok.status_code == 200, ok.text
    # O keeps admin authority over B (as any admin has)...
    assert (await call("O", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200
    # ...but the Owner's protection moved to A: O can no longer touch them, and others can now touch O.
    r = await call("O", "PATCH", _role_path(world, "A"), {"role": "member"})
    assert (r.status_code, _code(r)) == (403, "INSUFFICIENT_ROLE_PERMISSIONS")
    assert (await call("A", "PATCH", _role_path(world, "O"), {"role": "member"})).status_code == 200


async def test_an_ownerless_org_does_not_freeze_admin_management(world, call, pg_dsn):
    import asyncpg

    su = await asyncpg.connect(pg_dsn)  # superuser: how an ownerless org can exist at all
    try:
        await su.execute("SET session_replication_role = replica")
        await su.execute("UPDATE orgs SET owner_user_id = NULL WHERE id = $1", uuid.UUID(world.org_id))
    finally:
        await su.close()
    assert (await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200
    assert (await call("A", "PATCH", _role_path(world, "M"), {"role": "org_admin"})).status_code == 200
    assert (await call("A", "POST", f"/auth/members/{world['N']}/deactivate")).status_code == 200
    # The self rule still holds with nobody named Owner.
    r = await call("A", "PATCH", _role_path(world, "A"), {"role": "member"})
    assert (r.status_code, _code(r)) == (409, "SELF_ROLE_MODIFICATION_NOT_ALLOWED")


# ── Concurrency: the org lock keeps authorization consistent ─────────────────
async def _change_role(world, actor: str, target: str, role: str):
    """One real transaction on its own connection (the `call` helper swaps a
    process-global dependency override, so it cannot run two principals at once)."""
    from app.routes.members_service import change_role_tx

    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        return await change_role_tx(conn, world.principal(actor), world[target], role)


async def test_two_admins_demoting_each_other_concurrently_leave_exactly_one_standing(world):
    import asyncio

    from fastapi import HTTPException

    results = await asyncio.gather(
        _change_role(world, "A", "B", "member"), _change_role(world, "B", "A", "member"), return_exceptions=True
    )
    failures = [r for r in results if isinstance(r, HTTPException)]
    # Whoever commits first wins; the loser is no longer an admin when its turn comes.
    assert len(failures) == 1 and failures[0].status_code == 403, results
    assert sum(1 for r in results if not isinstance(r, BaseException)) == 1, results
    survivors = [n for n in ("A", "B") if await world.roles(n) == ["org_admin"]]
    assert len(survivors) == 1
    assert await world.owner() == world["O"] and await world.roles("O") == ["org_admin"]


async def test_a_demotion_racing_the_demoted_admins_own_promotion_is_never_applied_afterwards(world):
    import asyncio

    from fastapi import HTTPException

    # A demotes B at the same moment B promotes M. Either order is acceptable, but
    # a promotion by B must never take effect AFTER B was demoted.
    demote, promote = await asyncio.gather(
        _change_role(world, "A", "B", "member"), _change_role(world, "B", "M", "org_admin"), return_exceptions=True
    )
    assert not isinstance(demote, BaseException), demote
    assert await world.roles("B") == ["member"]
    promoted = not isinstance(promote, BaseException)
    if not promoted:
        assert isinstance(promote, HTTPException) and promote.status_code == 403, promote
    assert (await world.roles("M") == ["org_admin"]) == promoted
    assert await world.live_tokens("B") == 0


async def test_a_demotion_racing_a_reactivation_of_the_same_admin_ends_in_one_of_two_valid_states(world):
    import asyncio

    from fastapi import HTTPException

    from app.routes.members_service import set_status_tx

    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        await set_status_tx(conn, world.principal("O"), world["B"], "suspended")

    async def reactivate():
        async with world.engine.begin() as conn:
            await service.set_org_guc(conn, world.org_id)
            return await set_status_tx(conn, world.principal("A"), world["B"], "active")

    demote, react = await asyncio.gather(_change_role(world, "O", "B", "member"), reactivate(), return_exceptions=True)
    assert not isinstance(react, BaseException), react  # reactivating always succeeds, in either order
    async with world.engine.connect() as conn:
        await service.set_org_guc(conn, world.org_id)
        status_ = (await conn.execute(text("SELECT status FROM users WHERE id = :u"), {"u": world["B"]})).scalar()
    assert status_ == "active"
    if isinstance(demote, BaseException):
        # The demotion ran while B was still suspended: refused cleanly, B keeps admin.
        assert isinstance(demote, HTTPException) and demote.status_code == 409, demote
        assert await world.roles("B") == ["org_admin"]
    else:
        assert await world.roles("B") == ["member"]


# ── Tenant isolation ─────────────────────────────────────────────────────────
async def _org_of(world, name: str) -> str:
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return str((await conn.execute(text("SELECT org_id FROM users WHERE id = :u"), {"u": world[name]})).scalar())


@pytest.mark.parametrize("target", ["O", "A", "B", "M"])
async def test_an_admin_of_another_org_cannot_change_anyone_here(world, call, target):
    foreign = Principal(user_id=world["X"], org_id=await _org_of(world, "X"), roles=["org_admin"], username="X", sid=world.families["X"])
    before = {n: await world.roles(n) for n in ("O", "A", "B", "M")}
    for method, suffix, body in (
        ("PATCH", "/role", {"role": "member" if target in ("A", "B") else "org_admin"}),
        ("POST", "/deactivate", None),
        ("POST", "/reactivate", None),
        ("DELETE", "", None),
    ):
        r = await call(foreign, method, f"/auth/members/{world[target]}{suffix}", body)
        assert r.status_code == 404, (method, suffix, r.status_code, r.text)  # not found, never "forbidden": no oracle for foreign ids
    assert {n: await world.roles(n) for n in before} == before
    assert await world.owner() == world["O"]


# ── The Owner's way out is a transfer, after which the former Owner is ordinary ──
async def test_the_owner_is_removable_only_after_a_valid_transfer(world, call):
    from tests.integration.owner_world import _body

    assert (await call("O", *_status_path(world, "O", "remove"))).status_code == 409  # OWNER_TRANSFER_REQUIRED
    assert (await call("A", *_status_path(world, "O", "remove"))).status_code == 403  # an admin cannot do it for them
    ok = await call("O", "POST", TRANSFER, _body(world, "A", "member"))
    assert ok.status_code == 200, ok.text
    assert await world.owner() == world["A"]
    removed = await call("A", *_status_path(world, "O", "remove"))
    assert removed.status_code == 200, removed.text
    assert removed.json()["status"] == "removed"
    assert await world.owner() == world["A"]  # ownership never left a valid, active admin


# ── No other path may change an administrator ────────────────────────────────
def test_only_the_reviewed_code_paths_write_roles_or_status():
    """Every statement that writes `user_roles` or `users.status` is on an
    allow-list. A new writer (route, job, internal endpoint) must be reviewed
    against the member-management policy (rbac_policy) and added here on purpose."""
    root = pathlib.Path(__file__).resolve().parents[2] / "app"
    needles = ("INSERT INTO user_roles", "DELETE FROM user_roles", "UPDATE user_roles", "UPDATE users SET status")
    found = {}
    for f in root.rglob("*.py"):
        src = f.read_text()
        hits = sorted({n for n in needles if n in src})
        if hits:
            found[str(f.relative_to(root))] = hits
    allowed = {
        "routes/members_service.py",   # role change / status: governed by rbac_policy (Owner as target)
        "routes/ownership_service.py", # Owner-only transfer
        "routes/invites_service.py",   # grant at invite acceptance; admin invites need a still-active admin issuer
        "routes/auth.py",              # first user of a brand-new org
        "jobs/purge_orgs.py",          # purge after the grace period
    }
    assert set(found) == allowed, f"unreviewed role/status writers: {set(found) ^ allowed}"
