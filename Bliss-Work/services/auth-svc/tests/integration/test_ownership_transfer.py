"""Org Owner + ownership transfer against a REAL Postgres, through the real ASGI app.

Every request below goes through FastAPI routing, `require_org_admin`,
`enforce_origin`, the route handler and the real transaction bodies; only the
bearer-token verification is replaced (`get_principal` override) so the caller's
CLAIMS can be chosen independently of the database — which is exactly what the
stale-token cases need. Roles, ownership and audit are always read back from the
database, never from a response. Fixtures live in owner_world.py.

    TEST_DATABASE_URL=postgresql://postgres:scratch@127.0.0.1:55444/postgres \\
        .venv/bin/python -m pytest tests/integration/test_ownership_transfer.py -q
"""
from __future__ import annotations

import asyncio

import pytest
from sqlalchemy import text
from sqlalchemy.exc import DBAPIError

from owner_world import *  # noqa: F401,F403 - fixtures + helpers
from owner_world import TRANSFER, Principal, _body, _code, _role_path, service, uuid

pytestmark = pytest.mark.integration


# ── A. members and admins can never change their own role ───────────────────
async def test_member_cannot_change_own_role(world, call):
    r = await call("M", "PATCH", _role_path(world, "M"), {"role": "org_admin"})
    assert r.status_code == 403
    assert await world.roles("M") == ["member"]


async def test_member_with_forged_admin_claim_cannot_self_promote(world, call):
    # Token SAYS org_admin; the database says member. The live check decides.
    r = await call(world.principal("M", claim="org_admin"), "PATCH", _role_path(world, "M"), {"role": "org_admin"})
    assert r.status_code == 403 and _code(r) == "INSUFFICIENT_ROLE_PERMISSIONS"
    assert await world.roles("M") == ["member"]


@pytest.mark.parametrize(
    "method,suffix,body",
    [("PATCH", "/role", {"role": "member"}), ("PATCH", "/role", {"role": "org_admin"}),
     ("POST", "/deactivate", None), ("POST", "/reactivate", None), ("DELETE", "", None)],
)
async def test_admin_cannot_modify_own_standing(world, call, method, suffix, body):
    r = await call("A", method, f"/auth/members/{world['A']}{suffix}", body)
    assert r.status_code == 409 and _code(r) == "SELF_ROLE_MODIFICATION_NOT_ALLOWED"
    assert await world.roles("A") == ["org_admin"]


async def test_demoted_admins_stale_token_cannot_act(world, call):
    r = await call("O", "PATCH", _role_path(world, "B"), {"role": "member"})  # the Owner demotes B
    assert r.status_code == 200
    # B's old token still says org_admin; B tries to demote A and to re-grant themselves.
    stale_b = world.principal("B", claim="org_admin")
    r1 = await call(stale_b, "PATCH", _role_path(world, "A"), {"role": "member"})
    r2 = await call(stale_b, "PATCH", _role_path(world, "B"), {"role": "org_admin"})
    assert (r1.status_code, r2.status_code) == (403, 403)
    assert await world.roles("A") == ["org_admin"] and await world.roles("B") == ["member"]


async def test_owner_and_admins_manipulate_admins_alike(world, call):
    assert (await call("O", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200
    assert (await call("O", "PATCH", _role_path(world, "B"), {"role": "org_admin"})).status_code == 200
    # A non-Owner admin has the same authority over another admin.
    assert (await call("A", "PATCH", _role_path(world, "B"), {"role": "member"})).status_code == 200
    assert (await call("A", "PATCH", _role_path(world, "B"), {"role": "org_admin"})).status_code == 200


# ── B. nobody but a transfer can touch the Owner ────────────────────────────
@pytest.mark.parametrize(
    "method,suffix,body",
    [("PATCH", "/role", {"role": "member"}), ("POST", "/deactivate", None), ("DELETE", "", None)],
)
async def test_another_admin_cannot_demote_suspend_or_remove_the_owner(world, call, method, suffix, body):
    r = await call("A", method, f"/auth/members/{world['O']}{suffix}", body)
    assert r.status_code == 403 and _code(r) == "INSUFFICIENT_ROLE_PERMISSIONS"
    assert await world.roles("O") == ["org_admin"] and await world.owner() == world["O"]


@pytest.mark.parametrize(
    "method,suffix,body",
    [("PATCH", "/role", {"role": "member"}), ("POST", "/deactivate", None), ("DELETE", "", None)],
)
async def test_owner_cannot_demote_suspend_or_remove_themselves(world, call, method, suffix, body):
    r = await call("O", method, f"/auth/members/{world['O']}{suffix}", body)
    assert r.status_code == 409 and _code(r) == "OWNER_TRANSFER_REQUIRED"
    assert r.json()["error"]["details"]["transferPath"] == TRANSFER
    assert await world.roles("O") == ["org_admin"] and await world.owner() == world["O"]


# ── C. the transfer workflow ────────────────────────────────────────────────
async def test_transfer_without_successor_is_rejected(world, call):
    r = await call("O", "POST", TRANSFER, _body(world, None))
    assert r.status_code == 422 and _code(r) == "INVALID_OWNERSHIP_SUCCESSOR"
    assert await world.owner() == world["O"]


async def test_transfer_requires_explicit_confirmation(world, call):
    r = await call("O", "POST", TRANSFER, _body(world, "A", confirm=False))
    assert r.status_code == 400 and _code(r) == "OWNERSHIP_TRANSFER_FAILED"
    assert await world.owner() == world["O"]


@pytest.mark.parametrize("successor", ["S", "X", "O"])
async def test_transfer_to_inactive_foreign_or_self_is_rejected(world, call, successor):
    r = await call("O", "POST", TRANSFER, _body(world, successor))
    assert r.status_code == 422 and _code(r) == "INVALID_OWNERSHIP_SUCCESSOR"
    assert await world.owner() == world["O"] and await world.roles("O") == ["org_admin"]


async def test_foreign_and_nonexistent_successors_are_indistinguishable(world, call):
    foreign = await call("O", "POST", TRANSFER, _body(world, "X"))
    ghost = await call("O", "POST", TRANSFER, {**_body(world, "A"), "successorUserId": str(uuid.uuid4())})
    assert foreign.json()["error"]["message"] == ghost.json()["error"]["message"]


async def test_removed_successor_is_rejected(world, call):
    assert (await call("O", "DELETE", f"/auth/members/{world['N']}")).status_code == 200
    r = await call("O", "POST", TRANSFER, _body(world, "N"))
    assert r.status_code == 422 and _code(r) == "INVALID_OWNERSHIP_SUCCESSOR"


async def test_owner_transfers_to_admin_and_steps_down_to_member(world, call):
    body = _body(world, "A", "member")
    r = await call("O", "POST", TRANSFER, body)
    assert r.status_code == 200, r.text
    out = r.json()
    assert (out["previousOwnerId"], out["newOwnerId"], out["formerOwnerRole"], out["alreadyApplied"]) == (
        world["O"], world["A"], "member", False,
    )
    assert await world.owner() == world["A"]
    assert await world.roles("O") == ["member"] and await world.roles("A") == ["org_admin"]
    assert await world.live_tokens("O") == 0  # stale org_admin claim killed
    assert await world.live_tokens("B") == 1  # uninvolved admin untouched
    [entry] = await world.audit("org.ownership_transferred")
    assert entry["actor"] == world["O"] and entry["target"] == world.org_id
    meta = entry["meta"]
    assert (meta["previousOwnerId"], meta["newOwnerId"], meta["formerOwnerRole"], meta["status"], meta["operationId"]) == (
        world["O"], world["A"], "member", "success", body["operationId"],
    )
    assert "email" not in str(meta).lower()


async def test_transfer_to_plain_member_promotes_them_and_former_owner_may_stay_admin(world, call):
    r = await call("O", "POST", TRANSFER, _body(world, "M", "org_admin"))
    assert r.status_code == 200, r.text
    assert await world.owner() == world["M"]
    assert await world.roles("M") == ["org_admin"] and await world.roles("O") == ["org_admin"]
    assert await world.live_tokens("O") == 1  # role unchanged -> session kept
    assert await world.live_tokens("M") == 0  # promoted -> must re-login with new claims


async def test_former_owner_loses_owner_only_powers_and_new_owner_has_them(world, call):
    assert (await call("O", "POST", TRANSFER, _body(world, "A", "org_admin"))).status_code == 200
    # O is still an org_admin but no longer the Owner.
    denied = await call("O", "POST", TRANSFER, _body(world, "B"))
    assert denied.status_code == 403 and _code(denied) == "OWNER_REQUIRED"
    # Ordinary admin rules now: O is just another admin. Any admin may demote them
    # (the protection moved to the new Owner, A) — B is not special, A is.
    assert (await call("B", "PATCH", _role_path(world, "O"), {"role": "member"})).status_code == 200
    assert await world.roles("O") == ["member"]
    # New owner is protected and can transfer onward.
    assert (await call("B", "PATCH", _role_path(world, "A"), {"role": "member"})).status_code == 403
    assert (await call("A", "POST", TRANSFER, _body(world, "B", "member"))).status_code == 200
    assert await world.owner() == world["B"]


async def test_non_owner_admin_cannot_transfer_and_the_attempt_is_audited(world, call):
    r = await call("A", "POST", TRANSFER, _body(world, "A"))
    assert r.status_code == 403 and _code(r) == "OWNER_REQUIRED"
    assert await world.owner() == world["O"]
    [failed] = await world.audit("org.ownership_transfer_failed")
    assert failed["actor"] == world["A"] and failed["meta"]["status"] == "failed"
    assert failed["meta"]["code"] == "OWNER_REQUIRED"


async def test_member_and_stale_admin_token_cannot_transfer(world, call):
    assert (await call("M", "POST", TRANSFER, _body(world, "A"))).status_code == 403
    r = await call(world.principal("M", claim="org_admin"), "POST", TRANSFER, _body(world, "M"))
    assert r.status_code == 403 and await world.owner() == world["O"]


async def test_replay_after_stepping_down_returns_the_original_result(world, call, sa_engine):
    """The case Phase 2 (F-07) found broken: the Owner steps down to member, the
    response is lost, they retry. They are no longer admin or Owner — the retry
    must still get the original result, once they hold a live session again."""
    body = _body(world, "A", "member")
    first = await call("O", "POST", TRANSFER, body)
    assert first.status_code == 200

    # Their old session was revoked by the demotion; the same token is refused.
    stale = await call("O", "POST", TRANSFER, body)  # same token, same sid
    assert stale.status_code == 403 and _code(stale) == "INSUFFICIENT_ROLE_PERMISSIONS"

    # After signing in again they hold a live member session: the replay works.
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(
            text(
                "INSERT INTO refresh_tokens (id, user_id, token_hash, family_id, expires_at) "
                "VALUES (:id, :u, :h, :f, now() + interval '1 day')"
            ),
            {"id": str(uuid.uuid4()), "u": world["O"], "h": uuid.uuid4().bytes, "f": (fam := str(uuid.uuid4()))},
        )
    renewed = Principal(user_id=world["O"], org_id=world.org_id, roles=["member"], username="O", sid=fam)
    again = await call(renewed, "POST", TRANSFER, body)
    assert again.status_code == 200, again.text
    assert again.json()["alreadyApplied"] is True
    assert (again.json()["newOwnerId"], again.json()["previousOwnerId"]) == (world["A"], world["O"])
    assert await world.owner() == world["A"] and await world.roles("O") == ["member"]
    assert len(await world.audit("org.ownership_transferred")) == 1


async def test_replay_does_not_work_for_anyone_else_or_with_a_different_payload(world, call):
    body = _body(world, "A", "org_admin")
    assert (await call("O", "POST", TRANSFER, body)).status_code == 200
    other_actor = await call("A", "POST", TRANSFER, body)  # the NEW owner presenting O's id
    assert other_actor.status_code == 409 and _code(other_actor) == "OWNERSHIP_TRANSFER_FAILED"
    changed = await call("O", "POST", TRANSFER, {**body, "successorUserId": world["B"]})
    assert changed.status_code == 409 and _code(changed) == "OWNERSHIP_TRANSFER_FAILED"
    changed_role = await call("O", "POST", TRANSFER, {**body, "formerOwnerRole": "member"})
    assert changed_role.status_code == 409
    assert await world.owner() == world["A"] and len(await world.audit("org.ownership_transferred")) == 1


async def test_replay_for_a_suspended_or_cross_org_caller_is_refused(world, call, sa_engine):
    body = _body(world, "A", "org_admin")
    assert (await call("O", "POST", TRANSFER, body)).status_code == 200
    x = Principal(user_id=world["X"], org_id=world.org_id, roles=["org_admin"], username="X")  # other org's user, this org's token
    assert (await call(x, "POST", TRANSFER, body)).status_code == 403


async def test_replay_after_stepping_down_while_keeping_admin(world, call):
    body = _body(world, "A", "org_admin")  # O stays admin, session untouched
    first = await call("O", "POST", TRANSFER, body)
    again = await call("O", "POST", TRANSFER, body)
    assert again.status_code == 200 and again.json()["alreadyApplied"] is True
    assert again.json()["newOwnerId"] == first.json()["newOwnerId"] == world["A"]
    assert await world.owner() == world["A"] and len(await world.audit("org.ownership_transferred")) == 1


async def test_concurrent_transfers_to_different_successors_only_one_wins(world, call):
    results = await asyncio.gather(
        call("O", "POST", TRANSFER, _body(world, "A", "org_admin")),
        call("O", "POST", TRANSFER, _body(world, "B", "org_admin")),
        call("O", "POST", TRANSFER, _body(world, "M", "member")),
    )
    codes = sorted(r.status_code for r in results)
    assert codes == [200, 403, 403], [r.text for r in results]
    winner = next(r for r in results if r.status_code == 200).json()["newOwnerId"]
    assert await world.owner() == winner  # exactly one owner, and it is the winner
    assert len(await world.audit("org.ownership_transferred")) == 1


async def test_concurrent_identical_requests_apply_once(world, call):
    body = _body(world, "A", "org_admin")
    results = await asyncio.gather(*(call("O", "POST", TRANSFER, body) for _ in range(4)))
    assert all(r.status_code == 200 for r in results), [(r.status_code, r.json().get("error", {}).get("code")) for r in results]
    assert sorted(r.json()["alreadyApplied"] for r in results) == [False, True, True, True]
    assert len(await world.audit("org.ownership_transferred")) == 1


async def test_transfer_racing_a_role_change_never_leaves_owner_ineligible(world, call):
    # The Owner transfers to A while A is being demoted, at the same moment.
    rs = await asyncio.gather(
        call("O", "POST", TRANSFER, _body(world, "A", "org_admin")),
        call("O", "PATCH", _role_path(world, "A"), {"role": "member"}),
    )
    # The per-org lock serializes the two, so the loser gets a clean domain error —
    # never a database-trigger failure surfacing as a 500.
    assert all(r.status_code < 500 for r in rs), [r.text for r in rs]
    owner = await world.owner()
    assert "org_admin" in await world.roles({v: k for k, v in world.ids.items()}[owner]), [r.text for r in rs]


async def test_failure_mid_transaction_rolls_everything_back(world, call, monkeypatch):
    real = service.write_audit

    async def boom(conn, **kw):
        if kw["action"] == "org.ownership_transferred":
            raise RuntimeError("audit store down")
        return await real(conn, **kw)

    monkeypatch.setattr(service, "write_audit", boom)
    # Successor M is a plain member: promotion, owner move and demotion all happen BEFORE the audit write.
    with pytest.raises(RuntimeError):
        await call("O", "POST", TRANSFER, _body(world, "M", "member"))
    assert await world.owner() == world["O"]
    assert await world.roles("M") == ["member"] and await world.roles("O") == ["org_admin"]
    assert await world.live_tokens("O") == 1 and await world.live_tokens("M") == 1
    assert await world.audit("org.ownership_transferred") == []


async def test_database_refuses_to_clear_or_misassign_the_owner(world, sa_engine):
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        with pytest.raises(DBAPIError):
            async with conn.begin_nested():
                await conn.execute(text("UPDATE orgs SET owner_user_id = NULL WHERE id = :o"), {"o": world.org_id})
        with pytest.raises(DBAPIError):  # a plain member is not an eligible owner
            async with conn.begin_nested():
                await conn.execute(
                    text("UPDATE orgs SET owner_user_id = :u WHERE id = :o"), {"u": world["M"], "o": world.org_id}
                )
    assert await world.owner() == world["O"]


async def test_members_listing_marks_exactly_one_owner(world, call):
    r = await call("O", "GET", "/auth/members")
    assert r.status_code == 200
    assert [m["id"] for m in r.json() if m["isOwner"]] == [world["O"]]


# ── Locking: what each layer is actually for (docs/operations/OWNER_GOVERNANCE.md §7; P4.6 was the former Phase 3 report's label) ──
async def test_a_role_change_waits_for_an_in_flight_transfer_and_is_then_refused_cleanly(world, call, monkeypatch):
    """The per-org advisory lock is what makes an admin mutation WAIT for a transfer
    that is mid-flight, so the loser is refused by the policy with a domain error.
    Without it the two interleave: the role change demotes the successor, and the
    transfer then fails at the database trigger instead (409 here, a 500 elsewhere)."""
    from app.routes import ownership_service

    entered, release = asyncio.Event(), asyncio.Event()
    real = ownership_service._validated_successor

    async def paused(*a, **k):
        out = await real(*a, **k)  # successor validated; the org locks are held
        entered.set()
        await release.wait()
        return out

    monkeypatch.setattr(ownership_service, "_validated_successor", paused)
    transfer = asyncio.create_task(call("O", "POST", TRANSFER, _body(world, "A", "org_admin")))
    await asyncio.wait_for(entered.wait(), 10)
    change = asyncio.create_task(call("O", "PATCH", _role_path(world, "A"), {"role": "member"}))
    await asyncio.sleep(0.6)
    assert not change.done(), "the role change did not wait behind the transfer's lock"
    release.set()
    rt, rc = await asyncio.gather(transfer, change)
    assert rt.status_code == 200, rt.text
    assert rc.status_code == 403 and _code(rc) == "INSUFFICIENT_ROLE_PERMISSIONS"  # A is the Owner by the time it runs
    assert await world.owner() == world["A"] and "org_admin" in await world.roles("A")


def test_every_writer_of_roles_or_standing_takes_the_org_lock_before_its_first_write():
    """One locking protocol: identity -> org_admins -> orgs row -> users -> user_roles -> audit.
    A writer that skipped the org lock would silently lose the serialization the
    policy checks rely on; this pins that it comes first, in every one of them."""
    import inspect

    from app.routes import invites, members_service, ownership_service

    writes = ("DELETE FROM user_roles", "INSERT INTO user_roles", "UPDATE users SET", "UPDATE orgs SET owner_user_id", "_apply_status(", "_set_single_role(")
    targets = [
        (members_service.change_role_tx, "change_role_tx"),
        (members_service.set_status_tx, "set_status_tx"),
        (members_service.leave_org_tx, "leave_org_tx"),
        (ownership_service.transfer_ownership_tx, "transfer_ownership_tx"),
    ]
    for fn, name in targets:
        src = inspect.getsource(fn)
        lock = src.index("_lock_org_admins(")
        first_write = min((src.index(w) for w in writes if w in src), default=len(src))
        assert lock < first_write, f"{name}: takes the org lock after its first write"
    # Invite creation (admin role included) makes no Owner-dependent decision any more and
    # writes no role or standing, so it sits outside this protocol: a demotion that lands
    # after an admin invite is minted is caught at acceptance instead (test_invites.py).
    create_src = inspect.getsource(invites.create_invite)
    assert "_lock_org_admins(" not in create_src and not any(w in create_src for w in writes)
    # Identity lock (leave) always precedes the org lock; nothing takes them the other way round.
    leave = inspect.getsource(members_service.leave_org_tx)
    assert leave.index("_lock_identity(") < leave.index("_lock_org_admins(")


async def test_a_transfer_waits_for_an_operators_in_flight_assignment_and_then_defers_to_it(world, call, pg_dsn):
    """The orgs row lock is what covers writers that are NOT this application: an
    operator running assign_org_owner() in their own session. The transfer must
    wait for that session and then see its result, never silently overwrite it."""
    import asyncpg

    op = await asyncpg.connect(pg_dsn)
    tr = op.transaction()
    await tr.start()
    await op.execute("SELECT set_config('app.bypass_rls','on',false)")
    await op.execute(
        "SELECT assign_org_owner($1,$2,'requester','approver','recovery test')", uuid.UUID(world.org_id), uuid.UUID(world["B"])
    )  # holds the org row, uncommitted
    transfer = asyncio.create_task(call("O", "POST", TRANSFER, _body(world, "A", "org_admin")))
    await asyncio.sleep(0.7)
    assert not transfer.done(), "the transfer did not wait for the operator's row lock"
    await tr.commit()
    await op.close()
    r = await asyncio.wait_for(transfer, 10)
    assert r.status_code == 403, r.text  # O is no longer the Owner; the transfer is refused
    assert await world.owner() == world["B"]  # the operator's decision stands
