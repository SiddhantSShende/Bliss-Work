"""Integration-test fixtures: a real Postgres with the auth-svc schema + RLS.

Dual-mode so it runs both in CI and against a hand-started DB:
  * TEST_DATABASE_URL set  → connect to that DB (CI service container / local ephemeral).
  * otherwise               → spin a throwaway Postgres via testcontainers.

Applies the production migrations exactly as the service does (every *.sql in
migrations/, sorted), so the RLS policies under test are the real ones.
"""
from __future__ import annotations

import os
import pathlib

import asyncpg
import httpx
import pytest
import pytest_asyncio
from sqlalchemy import event, text
from sqlalchemy.ext.asyncio import create_async_engine

MIGRATIONS = pathlib.Path(__file__).resolve().parents[2] / "migrations"
_RLS_TABLES = (
    "audit_log",
    "invite_batches",
    "invites",
    "user_roles",
    # Both FK-reference users(id) with default (blocking) ON DELETE — must be
    # cleared before "users" below, or a test that commits real rows here
    # (e.g. via the sa_engine fixture, whose writes persist instead of
    # rolling back) breaks every subsequent test's cleanup with a
    # ForeignKeyViolationError.
    "mfa_backup_codes",
    "users",
    "org_keys",
    "orgs",
)


@pytest_asyncio.fixture
async def pg_dsn():
    """Resolve a migrated, RLS-ready Postgres DSN (asyncpg-style
    `postgresql://...`) — the one-time setup shared by both connection styles
    below, so it runs once per test regardless of which one that test needs."""
    dsn = os.environ.get("TEST_DATABASE_URL")
    container = None
    if not dsn:
        from testcontainers.postgres import PostgresContainer  # lazy: only needed sans DSN

        container = PostgresContainer("postgres:17-alpine")
        container.start()
        dsn = (
            f"postgresql://{container.username}:{container.password}"
            f"@{container.get_container_host_ip()}:{container.get_exposed_port(5432)}/{container.dbname}"
        )

    conn = await asyncpg.connect(dsn)
    try:
        for sql_file in sorted(MIGRATIONS.glob("*.sql")):
            await conn.execute(sql_file.read_text())
        # Deterministic start: clear the RLS tables (bypass so cross-org deletes work).
        await conn.execute("SELECT set_config('app.bypass_rls', 'on', false)")
        # Migration 0027's owner/audit guards refuse exactly this kind of
        # blanket delete for a live org. Test cleanup is the one legitimate
        # place to switch triggers off: session_replication_role is
        # superuser-only, so it is not something the app's database role (or any
        # ordinary session) can do — and it is reset right after.
        await conn.execute("SET session_replication_role = replica")
        for table in _RLS_TABLES:
            await conn.execute(f"DELETE FROM {table}")
        await conn.execute("DELETE FROM org_owner_assignments")
        await conn.execute("SET session_replication_role = DEFAULT")
        await conn.execute("SELECT set_config('app.bypass_rls', '', false)")
        # RLS is bypassed by SUPERUSERS even with FORCE — only owners/other roles
        # are subject to it. Prod connects as a least-priv per-service role, so we
        # create one and SET ROLE to it; otherwise the policies wouldn't apply and
        # the test would be meaningless.
        await conn.execute(
            "DO $$ BEGIN "
            "IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='rls_test') "
            "THEN CREATE ROLE rls_test NOSUPERUSER; END IF; END $$;"
        )
        await conn.execute(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO rls_test"
        )
        # roles.id is still `serial` (0001_init.sql) — inserting as rls_test
        # needs nextval() on its sequence too; GRANT ... ON ALL TABLES does not
        # imply sequence privileges. (audit_log.id was also bigserial before
        # migrations/0018_audit_log_uuid_id.sql switched it to an
        # app-generated UUIDv7 like every other table's id.)
        await conn.execute(
            "GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO rls_test"
        )
    finally:
        await conn.close()
    yield dsn
    if container is not None:
        container.stop()


@pytest_asyncio.fixture
async def db(pg_dsn: str):
    conn = await asyncpg.connect(pg_dsn)
    await conn.execute("SET ROLE rls_test")
    try:
        yield conn
    finally:
        await conn.close()


@pytest_asyncio.fixture
async def sa_conn(pg_dsn: str):
    """A SQLAlchemy `AsyncConnection` to the same migrated + RLS-ready database,
    for exercising `app.service` functions directly — they take an
    `AsyncConnection` (`text()`, `conn.execute(...)`), not an asyncpg one, and
    `db` above hands out the latter. See test_audit_context.py."""
    sa_dsn = pg_dsn.replace("postgresql://", "postgresql+asyncpg://", 1)
    engine = create_async_engine(sa_dsn)
    try:
        async with engine.connect() as conn:
            await conn.execute(text("SET ROLE rls_test"))
            yield conn
    finally:
        await engine.dispose()


@pytest_asyncio.fixture
async def sa_engine(pg_dsn: str):
    """A full `AsyncEngine` (not one connection) at the RLS-scoped
    least-privilege role, for tests that call a ROUTE HANDLER directly rather
    than a service function — handlers open their own `engine.begin()` block
    instead of accepting an injected connection, so `sa_conn`'s single
    already-ROLE-set connection doesn't fit; the handler needs an engine it
    can pull fresh connections from itself. `SET ROLE` is applied via a
    connect-pool event, not a one-time statement after connecting, because it
    has to reach every connection the pool ever hands out across the whole
    test, not just the first one."""
    sa_dsn = pg_dsn.replace("postgresql://", "postgresql+asyncpg://", 1)
    engine = create_async_engine(sa_dsn)

    @event.listens_for(engine.sync_engine, "connect")
    def _set_role(dbapi_conn, _record):
        cursor = dbapi_conn.cursor()
        cursor.execute("SET ROLE rls_test")
        cursor.close()
        # SET ROLE is transactional: left uncommitted, the first read-only use of this connection (any
        # `engine.connect()` that ends in a rollback) silently reverts it and the test then runs as the superuser,
        # for whom RLS is off - an isolation test would pass or fail for the wrong reason.
        dbapi_conn.commit()

    try:
        yield engine
    finally:
        await engine.dispose()


# ── Admin API fixtures (tests/integration/test_admin_*.py) ──────────────────
#
# Three layers, matching what each admin test actually needs:
#
#   * `admin_client` / `super_admin_token` / `org_admin_token` — the real ASGI
#     app over an in-process transport, with JWKS verification stubbed (same
#     pattern as `test_super_admin_login.py`'s `_stub_jwks_fetch`/`_client`).
#     No database is touched: every 401/403/405 case is rejected before a
#     handler ever opens a connection.
#
#   * `authdb_dsn` / `authdb_engine` — an EPHEMERAL, throwaway Postgres
#     (testcontainers, never the shared dev database) migrated with
#     auth-svc's own migrations, for the few tests that need a real
#     `admin_alerts`/`admin_exemptions`/`users`/`orgs` schema to exercise
#     real query logic end to end.
#
#   * `force_telemetry_billing_unavailable` — deterministically marks those
#     two sources unavailable so an `authdb_engine` test never depends on, or
#     risks reading, the dev stack's real telemetrydb/billingdb.


def admin_client() -> httpx.AsyncClient:
    from app.main import app

    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


def _ensure_test_signing_key(monkeypatch) -> None:
    """The real deployment reads JWT_PRIVATE_KEY_PATH from a key mounted into
    the container (/keys/ed25519_private.pem) — absent on a bare host. Since
    `keys._load_private_key` is process-wide `lru_cache`d with no args, this
    generates one throwaway Ed25519 key, writes it once to a session-scoped
    temp file, and points `settings` at it — safe because this key never
    signs anything outside this test process."""
    from app.config import settings
    from app.security import keys as keys_module

    if getattr(_ensure_test_signing_key, "_path", None) is None:
        import tempfile

        from cryptography.hazmat.primitives import serialization
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

        key = Ed25519PrivateKey.generate()
        pem = key.private_bytes(
            encoding=serialization.Encoding.PEM,
            format=serialization.PrivateFormat.PKCS8,
            encryption_algorithm=serialization.NoEncryption(),
        )
        fd, path = tempfile.mkstemp(suffix="_test_ed25519_private.pem")
        with open(fd, "wb") as f:
            f.write(pem)
        _ensure_test_signing_key._path = path

    monkeypatch.setattr(settings, "jwt_private_key_path", _ensure_test_signing_key._path)
    keys_module._load_private_key.cache_clear()
    keys_module._private_pem.cache_clear()


def _stub_admin_jwks_fetch(monkeypatch) -> None:
    from app.config import settings
    from app.security import auth_dep, keys

    _ensure_test_signing_key(monkeypatch)
    public_key = keys._public_key()

    async def _fake_get_key(kid: str):
        return public_key if kid == settings.jwt_kid else None

    monkeypatch.setattr(auth_dep._jwks_cache, "get_key", _fake_get_key)


def _mint_admin_token(roles: list[str]) -> str:
    from app.security.keys import mint_access_token

    token, _ttl = mint_access_token(
        user_id="test-user",
        org_id="00000000-0000-0000-0000-000000000000",
        roles=roles,
        username="Test Principal",
        ttl_seconds=3600,
        allow_super_admin="super_admin" in roles,  # the super-admin login's privilege, which this helper stands in for
    )
    return token


@pytest.fixture
def super_admin_token(monkeypatch) -> str:
    _stub_admin_jwks_fetch(monkeypatch)
    return _mint_admin_token(["super_admin"])


@pytest.fixture
def org_admin_token(monkeypatch) -> str:
    """A validly-signed, but non-super-admin, JWT — the 403 case. Real
    signature, only the role claim differs, so this exercises
    `require_super_admin`'s role check rather than token verification."""
    _stub_admin_jwks_fetch(monkeypatch)
    return _mint_admin_token(["org_admin"])


def admin_auth_header(token: str) -> dict[str, str]:
    return {"Authorization": f"Bearer {token}"}


@pytest_asyncio.fixture
async def authdb_dsn():
    """A throwaway, migrated Postgres for authdb — never the shared dev DB.
    Mirrors `pg_dsn` above but only needs auth-svc's own migrations, not the
    RLS-table teardown that fixture does for org-scoped tests."""
    dsn = os.environ.get("ADMIN_TEST_DATABASE_URL")
    container = None
    if not dsn:
        from testcontainers.postgres import PostgresContainer

        container = PostgresContainer("postgres:17-alpine")
        container.start()
        dsn = (
            f"postgresql://{container.username}:{container.password}"
            f"@{container.get_container_host_ip()}:{container.get_exposed_port(5432)}/{container.dbname}"
        )

    conn = await asyncpg.connect(dsn)
    try:
        for sql_file in sorted(MIGRATIONS.glob("*.sql")):
            await conn.execute(sql_file.read_text())
    finally:
        await conn.close()
    yield dsn
    if container is not None:
        container.stop()


@pytest_asyncio.fixture
async def authdb_engine(authdb_dsn: str):
    sa_dsn = authdb_dsn.replace("postgresql://", "postgresql+asyncpg://", 1)
    engine = create_async_engine(sa_dsn)
    try:
        yield engine
    finally:
        await engine.dispose()


@pytest_asyncio.fixture
async def telemetrydb_engine():
    """A throwaway, migrated Postgres shaped like telemetry-svc's telemetrydb
    (user_sessions/activity_daily) — never the dev stack's real telemetrydb.
    Used only to exercise app/admin/telemetry.py's query functions directly
    against real tables; the admin HTTP routes keep using
    `force_telemetry_billing_unavailable` so routing-level tests never need
    a second real database."""
    telemetry_migrations = (
        pathlib.Path(__file__).resolve().parents[3] / "telemetry-svc" / "migrations"
    )
    # Dual-mode like `authdb_dsn`: TELEMETRY_TEST_DATABASE_URL (a throwaway database whose name ends in `_test`, e.g. the
    # one tools/dev/python-svc-sandbox.sh creates) avoids needing a Docker socket; otherwise testcontainers.
    dsn = os.environ.get("TELEMETRY_TEST_DATABASE_URL")
    container = None
    if dsn:
        assert dsn.rsplit("/", 1)[-1].split("?")[0].endswith("_test"), "refusing to reset a database not named *_test"
    else:
        from testcontainers.postgres import PostgresContainer

        container = PostgresContainer("postgres:17-alpine")
        container.start()
        dsn = (
            f"postgresql://{container.username}:{container.password}"
            f"@{container.get_container_host_ip()}:{container.get_exposed_port(5432)}/{container.dbname}"
        )

    async def _reset_and_migrate(apply_migrations: bool) -> None:
        conn = await asyncpg.connect(dsn)
        try:
            if container is None:  # a shared throwaway DB: leave it empty before and after
                await conn.execute("DROP SCHEMA public CASCADE; CREATE SCHEMA public;")
            if apply_migrations:
                for sql_file in sorted(telemetry_migrations.glob("*.sql")):
                    await conn.execute(sql_file.read_text())
        finally:
            await conn.close()

    await _reset_and_migrate(True)

    sa_dsn = dsn.replace("postgresql://", "postgresql+asyncpg://", 1)
    engine = create_async_engine(sa_dsn)
    try:
        yield engine
    finally:
        await engine.dispose()
        if container is not None:
            container.stop()
        else:
            await _reset_and_migrate(False)


@pytest.fixture
def force_telemetry_billing_unavailable(monkeypatch):
    from app.admin import db as admin_db
    from app.admin import routes as admin_routes

    async def _fake_source_status(kind, *, force: bool = False):
        return admin_db.SourceStatus(False, f"{kind}db", f"{kind}db is not configured for this test", 0.0)

    monkeypatch.setattr(admin_db, "source_status", _fake_source_status)
    # routes.py imported `source_status` by name at module load time, so the
    # binding in its own namespace needs patching too.
    monkeypatch.setattr(admin_routes, "source_status", _fake_source_status)
