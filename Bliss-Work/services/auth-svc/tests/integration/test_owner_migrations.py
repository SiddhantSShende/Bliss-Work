"""Migrations 0026/0027 on representative legacy data, in throwaway databases.

Each test creates its own database on the scratch server, applies 0001-0025,
seeds orgs in every ownership situation that exists in the wild, then applies
0026 and 0027 — twice, because the runner re-executes a file whenever its
checksum changes. Nothing here touches the shared test database.

The point of the matrix is F-03: ownership is NEVER guessed. Only a recorded
founder who is still an active admin of their own org is assigned; every other
case must come out ownerless and listed in `org_owner_review` for a human.
"""
from __future__ import annotations

import pathlib
import urllib.parse
import uuid

import asyncpg
import pytest

pytestmark = pytest.mark.integration

MIGRATIONS = pathlib.Path(__file__).resolve().parents[2] / "migrations"


def _sql(name: str) -> str:
    return (MIGRATIONS / name).read_text()


def _swap_db(dsn: str, db: str) -> str:
    u = urllib.parse.urlsplit(dsn)
    return urllib.parse.urlunsplit(u._replace(path=f"/{db}"))


@pytest.fixture
async def legacy_db(pg_dsn):
    """A database migrated to 0025 (before the Owner concept existed)."""
    name = f"mig_{uuid.uuid4().hex[:12]}"
    admin = await asyncpg.connect(pg_dsn)
    await admin.execute(f'CREATE DATABASE "{name}"')
    conn = await asyncpg.connect(_swap_db(pg_dsn, name))
    try:
        for f in sorted(MIGRATIONS.glob("*.sql")):
            if f.name < "0026":
                await conn.execute(f.read_text())
        await conn.execute("SELECT set_config('app.bypass_rls', 'on', false)")
        yield conn
    finally:
        await conn.close()
        await admin.execute(f'DROP DATABASE "{name}" WITH (FORCE)')
        await admin.close()


async def _org(conn, name, *, founder=None, members=()):
    """members: (key, role, status). Returns {key: id}; org id under 'org'."""
    org = uuid.uuid4()
    ids = {k: uuid.uuid4() for k, *_ in members}
    created_by = ids.get(founder) if isinstance(founder, str) else founder
    await conn.execute("INSERT INTO orgs (id, name, slug, created_by) VALUES ($1,$2,$3,$4)", org, name, f"{name}-{org}", created_by)
    for i, (k, role, status) in enumerate(members):
        await conn.execute(
            "INSERT INTO users (id, org_id, username, password_hash, status, created_at) VALUES ($1,$2,$3,'x',$4, now() - make_interval(days => $5))",
            ids[k], org, k, status, 100 - i,
        )
        if role:
            await conn.execute(
                "INSERT INTO user_roles (user_id, role_id, org_id) SELECT $1, id, $2 FROM roles WHERE name=$3", ids[k], org, role,
            )
    return {"org": org, **ids}


async def _legacy_world(c):
    w = {}
    w["founder_ok"] = await _org(c, "founder_ok", founder="f", members=[("old", "org_admin", "active"), ("f", "org_admin", "active")])
    w["founder_removed"] = await _org(c, "founder_removed", founder="f", members=[("f", None, "removed"), ("a1", "org_admin", "active"), ("a2", "org_admin", "active")])
    w["founder_demoted"] = await _org(c, "founder_demoted", founder="f", members=[("f", "member", "active"), ("a1", "org_admin", "active")])
    w["no_founder_many"] = await _org(c, "no_founder_many", founder=None, members=[("a1", "org_admin", "active"), ("a2", "org_admin", "active")])
    w["no_admins"] = await _org(c, "no_admins", founder="f", members=[("f", "member", "active"), ("m", "member", "active")])
    w["founder_suspended"] = await _org(c, "founder_suspended", founder="f", members=[("f", "org_admin", "suspended"), ("a1", "org_admin", "active")])
    w["only_suspended_admin"] = await _org(c, "only_suspended_admin", founder=None, members=[("a1", "org_admin", "suspended")])
    other = await _org(c, "other", founder="x", members=[("x", "org_admin", "active")])
    w["cross_org_founder"] = await _org(c, "cross_org_founder", founder=other["x"], members=[("a1", "org_admin", "active")])
    w["other"] = other
    return w


async def _owners(c) -> dict:
    return {r["name"]: r["owner_user_id"] for r in await c.fetch("SELECT name, owner_user_id FROM orgs")}


async def _apply(c):
    """Every migration from 0026 on, in order — what the runner applies."""
    for f in sorted(MIGRATIONS.glob("*.sql")):
        if f.name >= "0026":
            await c.execute(f.read_text())


async def test_only_a_verified_founder_is_ever_assigned(legacy_db):
    c = legacy_db
    w = await _legacy_world(c)
    await _apply(c)
    owners = await _owners(c)
    assert owners["founder_ok"] == w["founder_ok"]["f"]  # NOT the older admin
    assert owners["other"] == w["other"]["x"]
    for name in ("founder_removed", "founder_demoted", "no_founder_many", "no_admins",
                 "founder_suspended", "only_suspended_admin", "cross_org_founder"):
        assert owners[name] is None, f"{name} must not be guessed"


async def test_every_unassigned_org_is_listed_for_a_human_with_its_candidates(legacy_db):
    c = legacy_db
    w = await _legacy_world(c)
    await _apply(c)
    rows = {r["org_name"]: r for r in await c.fetch("SELECT * FROM org_owner_review")}
    assert set(rows) == {"founder_removed", "founder_demoted", "no_founder_many", "no_admins",
                         "founder_suspended", "only_suspended_admin", "cross_org_founder"}
    assert all(r["problem"] == "no_owner" for r in rows.values())
    assert set(rows["founder_removed"]["candidate_admin_ids"]) == {w["founder_removed"]["a1"], w["founder_removed"]["a2"]}
    assert rows["founder_suspended"]["candidate_admin_ids"] == [w["founder_suspended"]["a1"]]  # suspended founder excluded
    assert rows["no_admins"]["candidate_admin_ids"] is None  # admin-less orgs are explicit, not hidden
    assert rows["only_suspended_admin"]["candidate_admin_ids"] is None  # suspended users are never candidates
    assert rows["founder_removed"]["founder_status"] == "removed"


async def test_reapplying_is_idempotent_and_preserves_decisions(legacy_db):
    c = legacy_db
    w = await _legacy_world(c)
    await _apply(c)
    # a human decides one of them through the recorded path
    chosen = w["founder_removed"]["a2"]
    # Recovery needs a successor with verified MFA (0028).
    await c.execute("UPDATE users SET mfa_enrolled=true, mfa_totp_secret_enc='\\x01' WHERE id=$1", chosen)
    await c.execute("SELECT assign_org_owner($1,$2,'requester@example.test','approver@example.test','founder left; confirmed with the customer')", w["founder_removed"]["org"], chosen)
    before = await _owners(c)
    await _apply(c)
    assert await _owners(c) == before  # already-valid ownership is preserved
    assert (await _owners(c))["founder_removed"] == chosen
    assert "founder_removed" not in {r["org_name"] for r in await c.fetch("SELECT org_name FROM org_owner_review")}


async def test_an_invalid_existing_owner_is_reported_not_silently_repaired(legacy_db):
    c = legacy_db
    w = await _legacy_world(c)
    await _apply(c)
    bad = w["founder_suspended"]["f"]  # suspended admin of that org
    await c.execute("SET session_replication_role = replica")  # how invalid data could exist at all
    await c.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", bad, w["founder_suspended"]["org"])
    await c.execute("SET session_replication_role = DEFAULT")
    row = await c.fetchrow("SELECT problem, current_owner_id FROM org_owner_review WHERE org_name='founder_suspended'")
    assert (row["problem"], row["current_owner_id"]) == ("invalid_owner", bad)
    await _apply(c)  # re-running does not "fix" it behind anyone's back
    assert (await _owners(c))["founder_suspended"] == bad


async def test_a_failing_migration_leaves_nothing_assigned(legacy_db):
    c = legacy_db
    await _legacy_world(c)
    with pytest.raises(asyncpg.DivisionByZeroError):
        await c.execute(_sql("0026_org_owner.sql") + "\nSELECT 1/0;")  # one batch = one implicit transaction
    assert await c.fetchval("SELECT count(*) FROM information_schema.columns WHERE table_name='orgs' AND column_name='owner_user_id'") == 0


async def test_the_preflight_report_counts_what_needs_a_decision(legacy_db):
    c = legacy_db
    await _legacy_world(c)
    notices: list[str] = []
    c.add_log_listener(lambda _c, msg: notices.append(msg.message))
    await _apply(c)
    assert any("7 org(s) need an owner assigned, 0 have an invalid owner" in n for n in notices), notices


async def test_triggers_exist_after_both_migrations_and_the_old_orgs_insert_is_refused(legacy_db):
    c = legacy_db
    await _apply(c)
    names = {r["tgname"] for r in await c.fetch("SELECT tgname FROM pg_trigger WHERE NOT tgisinternal")}
    assert {"orgs_owner_guard", "orgs_owner_insert_guard", "orgs_deleted_guard", "user_roles_owner_guard",
            "users_owner_guard", "audit_log_append_only", "org_owner_assignments_append_only"} <= names
    with pytest.raises(asyncpg.CheckViolationError):  # what the pre-0027 org-creation code did
        await c.execute("INSERT INTO orgs (id, name, slug, created_by, owner_user_id) VALUES ($1,'x',$2,$3,$3)",
                        uuid.uuid4(), f"s-{uuid.uuid4()}", uuid.uuid4())
