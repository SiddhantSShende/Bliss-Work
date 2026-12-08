"""The Owner invariant, attacked with raw SQL — no application code involved.

Phase 2 found that the only trigger guarded `UPDATE OF owner_user_id`, so the
Owner's admin role, status and user row could be changed or deleted underneath
it. These tests connect as the unprivileged `rls_test` role (the shape of the
app's role: it can write the tables but is not a superuser) and run exactly the
statements an old replica, an ops script or a future bug would issue.

    TEST_DATABASE_URL=postgresql://postgres:scratch@127.0.0.1:55444/postgres \\
        .venv/bin/python -m pytest tests/integration/test_owner_invariants_db.py -q
"""
from __future__ import annotations

import asyncio
import uuid

import asyncpg
import pytest

pytestmark = pytest.mark.integration

GUARD = (asyncpg.CheckViolationError, asyncpg.RaiseError)


async def _connect(dsn: str) -> asyncpg.Connection:
    conn = await asyncpg.connect(dsn)
    await conn.execute("SET ROLE rls_test")
    await conn.execute("SELECT set_config('app.bypass_rls', 'on', false)")
    return conn


class Org:
    """org + owner O + admin A + member M + suspended S, built the way the app
    builds it: org first (no owner), users and grants, then the owner by UPDATE."""

    def __init__(self, conn: asyncpg.Connection) -> None:
        self.conn = conn
        self.id = uuid.uuid4()
        self.u = {k: uuid.uuid4() for k in "OAMS"}

    async def build(self) -> "Org":
        c = self.conn
        await c.execute("INSERT INTO orgs (id, name, slug, created_by) VALUES ($1,'t',$2,$3)", self.id, f"s-{self.id}", self.u["O"])
        role = {n: await c.fetchval("SELECT id FROM roles WHERE name=$1", n) for n in ("org_admin", "member")}
        self.role = role
        for k, r, st in (("O", "org_admin", "active"), ("A", "org_admin", "active"), ("M", "member", "active"), ("S", "org_admin", "suspended")):
            # MFA-enrolled: an owner change needs a successor with verified MFA (0028).
            await c.execute(
                "INSERT INTO users (id, org_id, username, password_hash, status, mfa_enrolled, mfa_totp_secret_enc) "
                "VALUES ($1,$2,$3,'x',$4, true, '\\x01')", self.u[k], self.id, k, st,
            )
            await c.execute("INSERT INTO user_roles (user_id, role_id, org_id) VALUES ($1,$2,$3)", self.u[k], role[r], self.id)
        await c.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", self.u["O"], self.id)
        return self

    async def owner(self):
        return await self.conn.fetchval("SELECT owner_user_id FROM orgs WHERE id=$1", self.id)


@pytest.fixture
async def org(pg_dsn):
    conn = await _connect(pg_dsn)
    try:
        yield await Org(conn).build()
    finally:
        await conn.close()


async def refused(coro):
    with pytest.raises(GUARD):
        await coro


# ── direct attacks on the Owner's standing ──────────────────────────────────
async def test_deleting_the_owners_admin_role_is_refused(org):
    await refused(org.conn.execute("DELETE FROM user_roles WHERE user_id=$1", org.u["O"]))


async def test_changing_the_owners_role_to_member_is_refused(org):
    await refused(org.conn.execute("UPDATE user_roles SET role_id=$1 WHERE user_id=$2", org.role["member"], org.u["O"]))


async def test_reassigning_or_moving_the_owners_grant_is_refused(org):
    await refused(org.conn.execute("UPDATE user_roles SET user_id=$1 WHERE user_id=$2", org.u["M"], org.u["O"]))
    await refused(org.conn.execute("UPDATE user_roles SET org_id=$1 WHERE user_id=$2", uuid.uuid4(), org.u["O"]))


@pytest.mark.parametrize("status", ["suspended", "removed"])
async def test_suspending_or_removing_the_owner_is_refused(org, status):
    await refused(org.conn.execute("UPDATE users SET status=$1 WHERE id=$2", status, org.u["O"]))


async def test_deleting_or_moving_the_owners_user_row_is_refused(org):
    await refused(org.conn.execute("DELETE FROM users WHERE id=$1", org.u["O"]))
    await refused(org.conn.execute("UPDATE users SET org_id=$1 WHERE id=$2", uuid.uuid4(), org.u["O"]))
    await refused(org.conn.execute("UPDATE users SET id=$1 WHERE id=$2", uuid.uuid4(), org.u["O"]))


async def test_bulk_statements_that_include_the_owner_are_refused_atomically(org):
    await refused(org.conn.execute("DELETE FROM user_roles WHERE org_id=$1", org.id))
    await refused(org.conn.execute("UPDATE users SET status='suspended' WHERE org_id=$1", org.id))
    await refused(org.conn.execute("DELETE FROM users WHERE org_id=$1", org.id))
    # Nothing was half-applied.
    assert await org.conn.fetchval("SELECT count(*) FROM users WHERE org_id=$1", org.id) == 4
    assert await org.conn.fetchval("SELECT count(*) FROM user_roles WHERE org_id=$1", org.id) == 4


async def test_the_old_replicas_sql_cannot_demote_or_remove_the_owner(org):
    """Mixed-version deploy: the pre-Owner `change_role_tx` / `_apply_status`
    statements, verbatim, against the new schema."""
    c = org.conn
    await refused(c.execute("DELETE FROM user_roles WHERE user_id=$1", org.u["O"]))
    await refused(c.execute(
        "UPDATE users SET status='removed', removed_at=now() WHERE id=$1 AND org_id=$2", org.u["O"], org.id
    ))


async def test_ordinary_users_are_unaffected(org):
    c = org.conn
    await c.execute("UPDATE user_roles SET role_id=$1 WHERE user_id=$2", org.role["member"], org.u["A"])  # demote an admin
    await c.execute("UPDATE users SET status='suspended' WHERE id=$1", org.u["M"])
    await c.execute("UPDATE users SET status='active' WHERE id=$1", org.u["M"])
    await c.execute("DELETE FROM user_roles WHERE user_id=$1", org.u["M"])
    await c.execute("DELETE FROM users WHERE id=$1", org.u["M"])
    assert await org.owner() == org.u["O"]


async def test_the_owner_may_still_change_non_governance_columns(org):
    await org.conn.execute("UPDATE users SET status='active', password_hash='y' WHERE id=$1", org.u["O"])


# ── who may be the owner ────────────────────────────────────────────────────
async def test_owner_cannot_be_cleared_or_given_to_an_ineligible_user(org):
    await refused(org.conn.execute("UPDATE orgs SET owner_user_id=NULL WHERE id=$1", org.id))
    await refused(org.conn.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["M"], org.id))  # member
    await refused(org.conn.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["S"], org.id))  # suspended admin
    await refused(org.conn.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", uuid.uuid4(), org.id))  # nobody
    assert await org.owner() == org.u["O"]


async def test_owner_cannot_be_a_user_of_another_org(org, pg_dsn):
    other = await Org(org.conn).build()
    await refused(org.conn.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", other.u["A"], org.id))


async def test_an_org_cannot_be_inserted_with_an_owner(org):
    await refused(
        org.conn.execute(
            "INSERT INTO orgs (id, name, slug, owner_user_id) VALUES ($1,'x',$2,$3)",
            uuid.uuid4(), f"s-{uuid.uuid4()}", org.u["A"],
        )
    )


async def test_ownership_moves_to_an_eligible_admin_and_the_old_owner_becomes_ordinary(org):
    c = org.conn
    await c.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id)
    assert await org.owner() == org.u["A"]
    # The former owner is now just an admin: demotable, suspendable.
    await c.execute("UPDATE user_roles SET role_id=$1 WHERE user_id=$2", org.role["member"], org.u["O"])
    await c.execute("UPDATE users SET status='suspended' WHERE id=$1", org.u["O"])
    # …and the new owner is protected.
    await refused(c.execute("DELETE FROM user_roles WHERE user_id=$1", org.u["A"]))


# ── the one-way door: deleted_at ────────────────────────────────────────────
async def test_an_org_cannot_be_marked_deleted_without_an_elapsed_grace_period(org):
    await refused(org.conn.execute("UPDATE orgs SET deleted_at=now() WHERE id=$1", org.id))
    await org.conn.execute("UPDATE orgs SET delete_requested_at=now(), purge_after=now() + interval '3 days' WHERE id=$1", org.id)
    await refused(org.conn.execute("UPDATE orgs SET deleted_at=now() WHERE id=$1", org.id))


async def test_a_purged_org_can_be_torn_down_but_never_restored(org):
    c = org.conn
    await c.execute("UPDATE orgs SET delete_requested_at=now() - interval '8 days', purge_after=now() - interval '1 day' WHERE id=$1", org.id)
    await c.execute("UPDATE orgs SET deleted_at=now() WHERE id=$1", org.id)
    # purge-style teardown now works, owner included
    await c.execute("DELETE FROM user_roles WHERE org_id=$1", org.id)
    await c.execute("DELETE FROM users WHERE org_id=$1", org.id)
    await refused(c.execute("UPDATE orgs SET deleted_at=NULL WHERE id=$1", org.id))


# ── append-only records ─────────────────────────────────────────────────────
async def _audit(org):
    await org.conn.execute(
        "INSERT INTO audit_log (id, org_id, action, at) VALUES ($1,$2,'x',now())", uuid.uuid4(), org.id
    )


async def test_audit_log_cannot_be_rewritten_or_deleted_while_the_org_is_live(org):
    await _audit(org)
    await refused(org.conn.execute("UPDATE audit_log SET action='y' WHERE org_id=$1", org.id))
    await refused(org.conn.execute("DELETE FROM audit_log WHERE org_id=$1", org.id))
    assert await org.conn.fetchval("SELECT count(*) FROM audit_log WHERE org_id=$1", org.id) == 1


async def test_audit_log_of_a_purged_org_can_be_deleted_but_still_not_edited(org):
    await _audit(org)
    await org.conn.execute("UPDATE orgs SET delete_requested_at=now() - interval '8 days', purge_after=now() - interval '1 day' WHERE id=$1", org.id)
    await org.conn.execute("UPDATE orgs SET deleted_at=now() WHERE id=$1", org.id)
    await refused(org.conn.execute("UPDATE audit_log SET action='y' WHERE org_id=$1", org.id))
    await org.conn.execute("DELETE FROM audit_log WHERE org_id=$1", org.id)


# ── operator assignment ─────────────────────────────────────────────────────
async def test_assign_org_owner_records_who_approved_it_and_validates_the_owner(org):
    c = org.conn
    await c.execute("SELECT assign_org_owner($1,$2,'requester@example.test','approver@example.test','owner left the company; ticket 123')", org.id, org.u["A"])
    assert await org.owner() == org.u["A"]
    row = await c.fetchrow("SELECT previous_owner_id, new_owner_id, requested_by, approved_by FROM org_owner_assignments WHERE org_id=$1", org.id)
    assert (row["previous_owner_id"], row["new_owner_id"], row["requested_by"], row["approved_by"]) == (
        org.u["O"], org.u["A"], "requester@example.test", "approver@example.test")
    # an ineligible choice is refused and leaves no record
    await refused(c.execute("SELECT assign_org_owner($1,$2,'requester','approver','r')", org.id, org.u["M"]))
    assert await c.fetchval("SELECT count(*) FROM org_owner_assignments WHERE org_id=$1", org.id) == 1
    # approval and reason are mandatory
    with pytest.raises(asyncpg.CheckViolationError):
        await c.execute("SELECT assign_org_owner($1,$2,'requester','  ','r')", org.id, org.u["O"])
    # and the record is append-only
    await refused(c.execute("UPDATE org_owner_assignments SET reason='x' WHERE org_id=$1", org.id))
    await refused(c.execute("DELETE FROM org_owner_assignments WHERE org_id=$1", org.id))


# ── concurrency: two real connections, both interleavings ───────────────────
async def _blocked(task: "asyncio.Task", seconds: float = 0.4) -> bool:
    done, _ = await asyncio.wait({task}, timeout=seconds)
    return not done


async def test_transfer_racing_a_role_delete_exactly_one_wins_transfer_first(pg_dsn):
    a = await _connect(pg_dsn)
    b = await _connect(pg_dsn)
    try:
        org = await Org(a).build()
        ta = a.transaction()
        await ta.start()
        await a.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id)  # T1: A becomes owner
        t2 = asyncio.create_task(b.execute("DELETE FROM user_roles WHERE user_id=$1", org.u["A"]))  # T2: strips A's admin role
        assert await _blocked(t2), "the role delete must wait for the transfer"
        await ta.commit()
        with pytest.raises(GUARD):
            await t2
        assert await org.owner() == org.u["A"]
        assert await a.fetchval("SELECT count(*) FROM user_roles WHERE user_id=$1", org.u["A"]) == 1
    finally:
        await a.close()
        await b.close()


async def test_transfer_racing_a_role_delete_exactly_one_wins_delete_first(pg_dsn):
    a = await _connect(pg_dsn)
    b = await _connect(pg_dsn)
    try:
        org = await Org(a).build()
        tb = b.transaction()
        await tb.start()
        await b.execute("DELETE FROM user_roles WHERE user_id=$1", org.u["A"])  # T2 first: A loses admin (uncommitted)
        t1 = asyncio.create_task(a.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id))
        assert await _blocked(t1), "the transfer's eligibility check must wait on the role delete"
        await tb.commit()
        with pytest.raises(GUARD):
            await t1
        assert await org.owner() == org.u["O"]
    finally:
        await a.close()
        await b.close()


@pytest.mark.parametrize("first", ["transfer", "suspend"])
async def test_transfer_racing_a_suspension_exactly_one_wins(pg_dsn, first):
    a = await _connect(pg_dsn)
    b = await _connect(pg_dsn)
    try:
        org = await Org(a).build()
        if first == "transfer":
            ta = a.transaction()
            await ta.start()
            await a.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id)
            t2 = asyncio.create_task(b.execute("UPDATE users SET status='suspended' WHERE id=$1", org.u["A"]))
            assert await _blocked(t2)
            await ta.commit()
            with pytest.raises(GUARD):
                await t2
            assert await org.owner() == org.u["A"]
        else:
            tb = b.transaction()
            await tb.start()
            await b.execute("UPDATE users SET status='suspended' WHERE id=$1", org.u["A"])
            t1 = asyncio.create_task(a.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id))
            assert await _blocked(t1)
            await tb.commit()
            with pytest.raises(GUARD):
                await t1
            assert await org.owner() == org.u["O"]
        assert await a.fetchval("SELECT status FROM users WHERE id=$1", org.u["A"]) in ("active", "suspended")
    finally:
        await a.close()
        await b.close()


async def test_two_transfers_to_different_admins_serialize_to_one_owner(pg_dsn):
    a = await _connect(pg_dsn)
    b = await _connect(pg_dsn)
    try:
        org = await Org(a).build()
        # a third eligible admin
        extra = uuid.uuid4()
        await a.execute(
            "INSERT INTO users (id, org_id, username, password_hash, mfa_enrolled, mfa_totp_secret_enc) "
            "VALUES ($1,$2,'E','x', true, '\\x01')", extra, org.id,
        )
        await a.execute("INSERT INTO user_roles (user_id, role_id, org_id) VALUES ($1,$2,$3)", extra, org.role["org_admin"], org.id)
        ta = a.transaction()
        await ta.start()
        await a.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id)
        t2 = asyncio.create_task(b.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", extra, org.id))
        assert await _blocked(t2)  # same row: second waits for the first
        await ta.commit()
        await t2  # both are individually valid; last writer wins, never two owners
        assert await org.owner() == extra
        assert await a.fetchval("SELECT count(*) FROM orgs WHERE id=$1 AND owner_user_id IS NOT NULL", org.id) == 1
    finally:
        await a.close()
        await b.close()


# ── 0028: the new owner must have verified MFA ───────────────────────────────
async def _enrolment(c, user, *, enrolled: bool, secret: bool):
    await c.execute(
        "UPDATE users SET mfa_enrolled=$2, mfa_totp_secret_enc=$3 WHERE id=$1",
        user, enrolled, b"\x01" if secret else None,
    )


async def _make_ownerless(pg_dsn, org_id):
    """How an ownerless org can exist at all: a superuser bypassing the triggers."""
    su = await asyncpg.connect(pg_dsn)
    try:
        await su.execute("SET session_replication_role = replica")
        await su.execute("UPDATE orgs SET owner_user_id=NULL WHERE id=$1", org_id)
    finally:
        await su.close()


@pytest.mark.parametrize(
    "enrolled,secret",
    [(False, False), (True, False), (False, True)],
    ids=["never-enrolled", "flag-without-factor (half-finished)", "factor-left-behind-but-disabled"],
)
async def test_an_owner_change_to_a_user_without_verified_mfa_is_refused(org, enrolled, secret):
    await _enrolment(org.conn, org.u["A"], enrolled=enrolled, secret=secret)
    await refused(org.conn.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id))
    assert await org.owner() == org.u["O"]


async def test_the_function_agrees_with_the_trigger(org):
    f = "SELECT user_has_verified_mfa($1)"
    assert await org.conn.fetchval(f, org.u["A"]) is True
    await _enrolment(org.conn, org.u["A"], enrolled=True, secret=False)
    assert await org.conn.fetchval(f, org.u["A"]) is False
    assert await org.conn.fetchval(f, uuid.uuid4()) is False  # unknown user


async def test_assign_org_owner_also_requires_verified_mfa(pg_dsn):
    a = await _connect(pg_dsn)
    try:
        org = await Org(a).build()
        await _make_ownerless(pg_dsn, org.id)
        await _enrolment(a, org.u["A"], enrolled=False, secret=False)
        await refused(a.execute("SELECT assign_org_owner($1,$2,'requester','approver','recovery')", org.id, org.u["A"]))
        await _enrolment(a, org.u["A"], enrolled=True, secret=True)
        await a.execute("SELECT assign_org_owner($1,$2,'requester','approver','recovery')", org.id, org.u["A"])
        assert await org.owner() == org.u["A"]
    finally:
        await a.close()


async def test_the_founder_assignment_is_the_one_exemption(pg_dsn):
    # NULL -> created_by is what org creation and the 0026 backfill do, before
    # the founder could possibly have enrolled.
    a = await _connect(pg_dsn)
    try:
        org = await Org(a).build()
        await _make_ownerless(pg_dsn, org.id)
        await _enrolment(a, org.u["O"], enrolled=False, secret=False)  # the founder, no MFA
        await a.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["O"], org.id)
        assert await org.owner() == org.u["O"]
    finally:
        await a.close()


async def test_disabling_mfa_waits_for_an_in_flight_owner_change_and_is_then_refused(pg_dsn):
    # The eligibility check holds FOR SHARE on the successor's row, so a concurrent
    # "disable MFA" UPDATE cannot slip in between check and commit. Once the change
    # commits the user IS the Owner, and the users trigger refuses the disable.
    a = await _connect(pg_dsn)
    b = await _connect(pg_dsn)
    try:
        org = await Org(a).build()
        ta = a.transaction()
        await ta.start()
        await a.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", org.u["A"], org.id)
        t = asyncio.create_task(_enrolment(b, org.u["A"], enrolled=False, secret=False))
        assert await _blocked(t)
        await ta.commit()
        with pytest.raises(GUARD):
            await t
        assert await org.owner() == org.u["A"] and await a.fetchval("SELECT user_has_verified_mfa($1)", org.u["A"]) is True
    finally:
        await a.close()
        await b.close()
