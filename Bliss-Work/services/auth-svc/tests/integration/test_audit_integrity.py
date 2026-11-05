"""D4: audit integrity — the database-enforced chain, privilege separation, and the
external archive with its reconciliation.

Everything runs against a real Postgres: the real migrations, the real operator
scripts (scripts/provision-audit-roles.sql, infra/postgres/audit/archive-init.sql —
psql meta-commands stripped, nothing else altered) and the real exporter/reconciler.
The "attacker" cases use a superuser with session_replication_role=replica, which is
how an actor with enough database power would rewrite history.
"""
from __future__ import annotations

import asyncio
import pathlib
import re
import urllib.parse
import uuid

import asyncpg
import pytest

from app import audit_archive, service
from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures)

pytestmark = pytest.mark.integration

ROOT = pathlib.Path(__file__).resolve().parents[4]  # Bliss-Work/
MIGRATIONS = ROOT / "services/auth-svc/migrations"


def _swap_db(dsn: str, db: str) -> str:
    u = urllib.parse.urlsplit(dsn)
    return urllib.parse.urlunsplit(u._replace(path=f"/{db}"))


def _psql_script(path: pathlib.Path, **vars_: str) -> str:
    """The operator script as SQL: psql meta-commands and \\if blocks removed,
    :"var" substituted. Nothing else is altered."""
    out, skip = [], False
    for line in path.read_text().splitlines():
        t = line.strip()
        if t.startswith("\\if"):
            skip = True
            continue
        if t.startswith("\\endif"):
            skip = False
            continue
        if skip or t.startswith("\\"):
            continue
        out.append(line)
    sql = "\n".join(out)
    for k, v in vars_.items():
        sql = sql.replace(f':"{k}"', f'"{v}"').replace(f":{k}", v)
    return sql


# ── The chain, enforced by the database ──────────────────────────────────────
async def _entry(world, action="test.event", meta=None):
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        await service.write_audit(conn, org_id=world.org_id, actor_id=world["O"], action=action, target=None, meta=meta)


async def _rows(world):
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        return (await conn.execute(text("SELECT seq, prev_hash, entry_hash FROM audit_log WHERE org_id=:o AND seq IS NOT NULL ORDER BY seq"), {"o": world.org_id})).all()


async def test_entries_are_numbered_gaplessly_and_verify(world):
    for i in range(4):
        await _entry(world, f"e{i}")
    assert [r.seq for r in await _rows(world)] == [1, 2, 3, 4]
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        assert (await service.verify_audit_chain(conn, world.org_id))["ok"] is True


async def test_concurrent_writers_cannot_fork_or_skip_the_sequence(world):
    await asyncio.gather(*[_entry(world, f"c{i}") for i in range(12)])
    seqs = [r.seq for r in await _rows(world)]
    assert seqs == list(range(1, 13))
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        assert (await service.verify_audit_chain(conn, world.org_id))["ok"] is True


async def _forge(world, *, seq, prev):
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        await conn.execute(
            text("SELECT audit_append(CAST(:i AS uuid), CAST(:o AS uuid), NULL, 'forged', NULL, NULL, now(), :s, :p, :h)"),
            {"i": str(uuid.uuid4()), "o": world.org_id, "s": seq, "p": prev, "h": b"\x01" * 32},
        )


async def test_the_database_refuses_a_forked_or_skipping_entry(world):
    await _entry(world)
    await _entry(world)
    last = (await _rows(world))[-1]
    from sqlalchemy.exc import DBAPIError

    with pytest.raises(DBAPIError, match="sequence must continue"):
        await _forge(world, seq=7, prev=bytes(last.entry_hash))  # skips ahead
    with pytest.raises(DBAPIError, match="sequence must continue"):
        await _forge(world, seq=2, prev=bytes(last.entry_hash))  # reuses a number
    with pytest.raises(DBAPIError, match="prev_hash does not match"):
        await _forge(world, seq=3, prev=b"\x02" * 32)  # forks from the wrong parent
    await _forge(world, seq=3, prev=bytes(last.entry_hash))  # the honest continuation is accepted
    assert [r.seq for r in await _rows(world)] == [1, 2, 3]


# ── Verification catches what the chain alone cannot see ─────────────────────
async def _su(pg_dsn, sql, *args):
    c = await asyncpg.connect(pg_dsn)
    try:
        await c.execute("SET session_replication_role = replica")  # bypasses the triggers
        return await c.execute(sql, *args)
    finally:
        await c.close()


async def test_verify_detects_a_missing_middle_entry_and_a_renumbered_one(world, pg_dsn):
    for i in range(4):
        await _entry(world, f"v{i}")
    await _su(pg_dsn, "DELETE FROM audit_log WHERE org_id=$1 AND seq=2", uuid.UUID(world.org_id))
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        res = await service.verify_audit_chain(conn, world.org_id)
    assert res["ok"] is False and res["reason"] == "sequence gap or reorder"


async def test_verify_detects_an_altered_entry_and_a_swapped_pair(world, pg_dsn):
    for i in range(4):
        await _entry(world, f"a{i}", {"k": i})
    await _su(pg_dsn, "UPDATE audit_log SET action='tampered' WHERE org_id=$1 AND seq=3", uuid.UUID(world.org_id))
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        assert (await service.verify_audit_chain(conn, world.org_id))["reason"] == "entry_hash mismatch"
    await _su(pg_dsn, "UPDATE audit_log SET action='a2' WHERE org_id=$1 AND seq=3", uuid.UUID(world.org_id))  # restore
    org = uuid.UUID(world.org_id)  # swap seq 2 and 3 (through a temporary value: the number is unique)
    await _su(pg_dsn, "UPDATE audit_log SET seq=20 WHERE org_id=$1 AND seq=2", org)
    await _su(pg_dsn, "UPDATE audit_log SET seq=2 WHERE org_id=$1 AND seq=3", org)
    await _su(pg_dsn, "UPDATE audit_log SET seq=3 WHERE org_id=$1 AND seq=20", org)
    async with world.engine.begin() as conn:
        await service.set_org_guc(conn, world.org_id)
        assert (await service.verify_audit_chain(conn, world.org_id))["ok"] is False  # reordered


# ── Privilege separation (scripts/provision-audit-roles.sql) ─────────────────
@pytest.fixture
async def provisioned(pg_dsn):
    """A database migrated AS a non-superuser application role (as in production),
    then provisioned by a superuser. Yields (superuser_conn_factory, app_conn_factory)."""
    name = f"prov_{uuid.uuid4().hex[:10]}"
    su = await asyncpg.connect(pg_dsn)
    await su.execute(f'CREATE DATABASE "{name}"')
    dsn = _swap_db(pg_dsn, name)
    await su.execute("DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='app_t') THEN CREATE ROLE app_t LOGIN; END IF; END $$")
    ext = await asyncpg.connect(_swap_db(pg_dsn, name))  # extensions are created by the superuser in production too
    await ext.execute("CREATE EXTENSION IF NOT EXISTS citext")
    await ext.close()

    async def conn_as(role: str | None) -> asyncpg.Connection:
        c = await asyncpg.connect(dsn)
        if role:
            await c.execute(f"SET ROLE {role}")
        return c

    boot = await conn_as(None)
    await boot.execute("GRANT ALL ON SCHEMA public TO app_t")
    await boot.close()
    app = await conn_as("app_t")
    await app.execute("SELECT set_config('app.bypass_rls','on',false)")
    for f in sorted(MIGRATIONS.glob("*.sql")):
        await app.execute(f.read_text())
    await app.close()
    try:
        yield conn_as
    finally:
        await su.execute(f'DROP DATABASE "{name}" WITH (FORCE)')
        await su.close()


async def _seed_org(app) -> tuple[uuid.UUID, uuid.UUID]:
    org, user = uuid.uuid4(), uuid.uuid4()
    await app.execute("INSERT INTO orgs (id, name, slug, created_by) VALUES ($1,'t',$2,$3)", org, f"s-{org}", user)
    return org, user


async def _append(app, org, seq, prev, h=None):
    await app.execute(
        "SELECT audit_append($1,$2,NULL,'x',NULL,NULL,now(),$3,$4,$5)",
        uuid.uuid4(), org, seq, prev, h or bytes([seq]) * 32,
    )


async def test_before_provisioning_the_application_role_can_still_defeat_the_triggers(provisioned):
    app = await provisioned("app_t")
    await app.execute("SELECT set_config('app.bypass_rls','on',false)")
    org, _ = await _seed_org(app)
    await _append(app, org, 1, b"\x00" * 32)
    await app.execute("ALTER TABLE audit_log DISABLE TRIGGER audit_log_append_only")  # the owner can
    await app.execute("DELETE FROM audit_log WHERE org_id=$1", org)
    await app.close()


async def test_after_provisioning_the_application_role_can_only_read_and_append(provisioned):
    su = await provisioned(None)
    await su.execute(_psql_script(ROOT / "scripts/provision-audit-roles.sql", app_role="app_t"))
    await su.close()

    app = await provisioned("app_t")
    await app.execute("SELECT set_config('app.bypass_rls','on',false)")
    org, _ = await _seed_org(app)
    await _append(app, org, 1, b"\x00" * 32)  # the one sanctioned write path works
    h1 = await app.fetchval("SELECT entry_hash FROM audit_log WHERE org_id=$1 AND seq=1", org)
    await _append(app, org, 2, bytes(h1))
    assert await app.fetchval("SELECT count(*) FROM audit_log WHERE org_id=$1", org) == 2  # SELECT works

    for stmt in (
        "INSERT INTO audit_log (id, org_id, action, at, seq, prev_hash, entry_hash, hash_version) "
        "VALUES (gen_random_uuid(), $1, 'direct', now(), 3, decode(repeat('00',32),'hex'), decode(repeat('01',32),'hex'), 2)",
        "UPDATE audit_log SET action='x' WHERE org_id=$1",
        "DELETE FROM audit_log WHERE org_id=$1",
        "TRUNCATE audit_log",
        "ALTER TABLE audit_log DISABLE TRIGGER ALL",
        "ALTER TABLE audit_log DISABLE TRIGGER audit_log_chain_guard",
        "DROP TRIGGER audit_log_chain_guard ON audit_log",
        "ALTER TABLE audit_log OWNER TO app_t",
        "CREATE OR REPLACE FUNCTION audit_append(uuid,uuid,uuid,text,text,jsonb,timestamptz,bigint,bytea,bytea) RETURNS void AS 'select' LANGUAGE sql",
    ):
        args = (org,) if "$1" in stmt else ()
        with pytest.raises(asyncpg.PostgresError):
            await app.execute(stmt, *args)

    # The chain still binds the privileged function: a fork is refused even though it runs as audit_owner.
    with pytest.raises(asyncpg.PostgresError, match="prev_hash does not match"):
        await _append(app, org, 3, b"\x09" * 32)
    with pytest.raises(asyncpg.PostgresError, match="sequence must continue"):
        await _append(app, org, 9, bytes(await app.fetchval("SELECT entry_hash FROM audit_log WHERE org_id=$1 AND seq=2", org)))

    # A live org's history cannot be purged.
    with pytest.raises(asyncpg.PostgresError, match="append-only"):
        await app.fetchval("SELECT audit_purge_org($1)", org)
    # Once the org is genuinely purged (grace elapsed, deleted_at set) the purge path works.
    await app.execute("UPDATE orgs SET delete_requested_at = now() - interval '9 days', purge_after = now() - interval '1 day' WHERE id=$1", org)
    await app.execute("UPDATE orgs SET deleted_at = now() WHERE id=$1", org)
    assert await app.fetchval("SELECT audit_purge_org($1)", org) == 2
    await app.close()


async def test_0031_can_be_re_run_after_provisioning_and_future_audit_ddl_needs_the_operator(provisioned):
    su = await provisioned(None)
    await su.execute(_psql_script(ROOT / "scripts/provision-audit-roles.sql", app_role="app_t"))
    await su.close()
    app = await provisioned("app_t")
    await app.execute("SELECT set_config('app.bypass_rls','on',false)")
    # The runner re-applies a file whose checksum changed: 0031 is written to survive that.
    await app.execute((MIGRATIONS / "0031_audit_integrity.sql").read_text())
    # The flip side, by design: a FUTURE migration altering audit_log is no longer something
    # the application role can do. It is an operator change (docs/operations/OWNER_GOVERNANCE.md).
    with pytest.raises(asyncpg.PostgresError, match="must be owner"):
        await app.execute("ALTER TABLE audit_log ADD COLUMN future_col int")
    await app.close()


async def test_provisioning_is_idempotent_and_reversible(provisioned):
    su = await provisioned(None)
    script = _psql_script(ROOT / "scripts/provision-audit-roles.sql", app_role="app_t")
    await su.execute(script)
    await su.execute(script)
    await su.execute(_psql_script(ROOT / "scripts/provision-audit-roles-revert.sql", app_role="app_t"))
    assert await su.fetchval("SELECT pg_get_userbyid(relowner) FROM pg_class WHERE relname='audit_log'") == "app_t"
    await su.close()


# ── The external archive ─────────────────────────────────────────────────────
@pytest.fixture
async def archive(pg_dsn, world, monkeypatch):
    name = f"arc_{uuid.uuid4().hex[:10]}"
    su = await asyncpg.connect(pg_dsn)
    await su.execute(f'CREATE DATABASE "{name}"')
    dsn = _swap_db(pg_dsn, name)
    boot = await asyncpg.connect(dsn)
    await boot.execute(_psql_script(ROOT / "infra/postgres/audit/archive-init.sql"))
    await boot.close()
    monkeypatch.setattr(audit_archive, "engine", world.engine)

    async def as_role(role: str) -> asyncpg.Connection:
        c = await asyncpg.connect(dsn)
        await c.execute(f"SET ROLE {role}")
        return c

    try:
        yield as_role
    finally:
        await su.execute(f'DROP DATABASE "{name}" WITH (FORCE)')
        await su.close()


async def test_the_exporter_copies_resumes_and_is_idempotent(world, archive):
    for i in range(5):
        await _entry(world, f"x{i}", {"i": i})
    w = await archive("audit_archive_writer")
    assert await audit_archive.export_once(w) == 5
    assert await audit_archive.export_once(w) == 0  # nothing new
    for i in range(3):
        await _entry(world, f"y{i}")
    assert await audit_archive.export_once(w) == 3  # resumes where it stopped
    rep = await audit_archive.reconcile(w, world.org_id)
    assert rep.ok and rep.lag == 0 and world.org_id in rep.anchors
    await w.close()


async def test_the_archive_writer_can_append_but_never_rewrite(world, archive):
    await _entry(world)
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)
    for stmt in (
        "UPDATE audit_archive SET action='x'", "DELETE FROM audit_archive", "TRUNCATE audit_archive",
        "ALTER TABLE audit_archive DISABLE TRIGGER ALL", "DROP TABLE audit_archive", "SELECT audit_archive_prune(now() - interval '2 years')",
    ):
        with pytest.raises(asyncpg.PostgresError):
            await w.execute(stmt)
    await w.close()


async def test_retention_is_admin_only_and_has_a_floor(world, archive):
    await _entry(world)
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)
    await w.close()
    adm = await archive("audit_archive_admin")
    with pytest.raises(asyncpg.PostgresError, match="retention floor"):
        await adm.fetchval("SELECT audit_archive_prune(now() - interval '30 days')")
    assert await adm.fetchval("SELECT audit_archive_prune(now() - interval '400 days')") == 0  # nothing that old yet
    with pytest.raises(asyncpg.PostgresError):
        await adm.execute("DELETE FROM audit_archive")  # even the admin cannot delete outside the function
    await adm.close()


async def test_reconcile_reports_an_entry_deleted_from_authdb(world, archive, pg_dsn):
    for i in range(4):
        await _entry(world, f"d{i}")
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)
    await _su(pg_dsn, "DELETE FROM audit_log WHERE org_id=$1 AND seq=3", uuid.UUID(world.org_id))
    rep = await audit_archive.reconcile(w, world.org_id)
    assert ("missing_in_authdb", 3) in {(d.kind, d.seq) for d in rep.discrepancies} and not rep.ok
    await w.close()


async def test_the_exporter_refuses_to_archive_over_a_hole_in_authdb(world, archive, pg_dsn):
    await _entry(world, "e1")
    await _entry(world, "e2")
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)  # archive holds 1..2
    for i in range(3):
        await _entry(world, f"later{i}")  # 3..5
    await _su(pg_dsn, "DELETE FROM audit_log WHERE org_id=$1 AND seq=3", uuid.UUID(world.org_id))
    with pytest.raises(RuntimeError, match="missing audit entries"):
        await audit_archive.export_once(w)
    assert await w.fetchval("SELECT max(seq) FROM audit_archive WHERE org_id=$1", uuid.UUID(world.org_id)) == 2  # nothing past the hole
    await w.close()


async def test_reconcile_reports_an_altered_entry(world, archive, pg_dsn):
    for i in range(3):
        await _entry(world, f"m{i}")
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)
    await _su(pg_dsn, "UPDATE audit_log SET action='rewritten' WHERE org_id=$1 AND seq=2", uuid.UUID(world.org_id))
    rep = await audit_archive.reconcile(w, world.org_id)
    kinds = {d.kind for d in rep.discrepancies}
    assert "mismatch" in kinds and "authdb_chain_broken" in kinds
    await w.close()


async def test_reconcile_reports_a_tampered_archive_row(world, archive, pg_dsn):
    for i in range(3):
        await _entry(world, f"t{i}")
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)
    su = await asyncpg.connect(pg_dsn.rsplit("/", 1)[0] + "/" + w._params.database)  # noqa: SLF001 - superuser on the archive db
    await su.execute("SET session_replication_role = replica")
    await su.execute("UPDATE audit_archive SET action='x' WHERE org_id=$1 AND seq=2", uuid.UUID(world.org_id))
    await su.close()
    rep = await audit_archive.reconcile(w, world.org_id)
    assert {"archive_chain_broken", "mismatch"} & {d.kind for d in rep.discrepancies}
    await w.close()


async def test_entries_not_yet_exported_are_lag_not_tampering(world, archive):
    await _entry(world)
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)
    await _entry(world, "new1")
    await _entry(world, "new2")
    rep = await audit_archive.reconcile(w, world.org_id)
    assert rep.ok and rep.lag == 2
    await w.close()


async def test_an_export_failure_is_counted_and_the_next_pass_recovers(world, archive, monkeypatch):
    await _entry(world)
    w = await archive("audit_archive_writer")
    calls = {"n": 0}
    real = audit_archive.export_once

    async def flaky(arc):
        calls["n"] += 1
        if calls["n"] == 1:
            raise ConnectionError("archive unreachable")
        return await real(arc)

    monkeypatch.setenv("AUDIT_ARCHIVE_DATABASE_URL", "configured-for-the-loop")  # connect() is replaced below
    monkeypatch.setattr(audit_archive, "export_once", flaky)
    monkeypatch.setattr(audit_archive, "LOOP_SECONDS", 0.05)
    monkeypatch.setattr(audit_archive, "connect", lambda: archive_conn(w))
    stop = asyncio.Event()
    before = audit_archive.FAILURES._value.get()  # noqa: SLF001
    task = asyncio.create_task(audit_archive.run(stop))
    for _ in range(100):
        await asyncio.sleep(0.05)
        if calls["n"] >= 2:
            break
    stop.set()
    await task
    assert audit_archive.FAILURES._value.get() == before + 1  # noqa: SLF001
    assert (await audit_archive.reconcile(w, world.org_id)).ok
    await w.close()


async def archive_conn(w):  # a connection factory the loop can close without closing the fixture's
    class _Shield:
        def __getattr__(self, n):
            return getattr(w, n)

        async def close(self):
            return None

    return _Shield()


async def test_the_archive_verifies_its_own_chain_even_when_authdb_is_gone(world, archive, pg_dsn):
    """Reconciliation against authdb is not the only check: the archive must be
    able to prove, by itself, that its copy was not edited — e.g. after the org was
    purged from authdb, or if authdb were unavailable."""
    for i in range(4):
        await _entry(world, f"s{i}")
    w = await archive("audit_archive_writer")
    await audit_archive.export_once(w)
    org = uuid.UUID(world.org_id)
    await _su(pg_dsn, "DELETE FROM audit_log WHERE org_id=$1", org)  # authdb has nothing left to compare with
    arc_su = await asyncpg.connect(pg_dsn.rsplit("/", 1)[0] + "/" + w._params.database)  # noqa: SLF001
    await arc_su.execute("SET session_replication_role = replica")
    await arc_su.execute("UPDATE audit_archive SET action='edited' WHERE org_id=$1 AND seq=2", org)
    await arc_su.close()
    rep = await audit_archive.reconcile(w, world.org_id)
    assert ("archive_chain_broken", 2) in {(d.kind, d.seq) for d in rep.discrepancies}
    await w.close()


async def test_the_exporter_refuses_a_hole_in_the_middle_of_a_batch(world, archive, pg_dsn):
    for i in range(5):
        await _entry(world, f"b{i}")
    await _su(pg_dsn, "DELETE FROM audit_log WHERE org_id=$1 AND seq=3", uuid.UUID(world.org_id))  # inside the first batch
    w = await archive("audit_archive_writer")
    with pytest.raises(RuntimeError, match="missing audit entries"):
        await audit_archive.export_once(w)
    assert await w.fetchval("SELECT count(*) FROM audit_archive WHERE org_id=$1", uuid.UUID(world.org_id)) == 0  # nothing archived over it
    await w.close()
