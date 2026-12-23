"""org.deleted must actually purge the org's integration rows.

Runs purge_org() against the REAL migrated schema — this is exactly what would
have caught connection_verifications being dropped by 0009 while org_consumer.py
still tried to DELETE FROM it on every purge, permanently breaking every org
deletion (the whole transaction rolled back, so nothing was ever purged; the
Kafka offset never committed, so it retried forever).
"""
from __future__ import annotations

import uuid

from sqlalchemy import text

import pytest

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
USER = "22222222-2222-2222-2222-222222222222"


async def _seed_connection(db_app) -> None:
    from crypto import cryptor
    from app.db import session, set_org_context

    async with session() as db:
        await set_org_context(db, ORG)
        access_enc = await cryptor().encrypt(db, ORG, "fake-access-token")
        await db.execute(
            text(
                """
                INSERT INTO integration_connections
                    (id, org_id, owner_user_id, created_by, scope_kind, provider,
                     status, display_label, access_token_enc)
                VALUES
                    (gen_random_uuid(), :o, :u, :u, 'user', 'teams',
                     'connected', 'work teams', :a)
                """
            ),
            {"o": ORG, "u": USER, "a": access_enc},
        )
        await db.execute(
            text(
                """
                INSERT INTO message_send_attempts (message_id, org_id, status)
                VALUES (gen_random_uuid(), :o, 'sending')
                """
            ),
            {"o": ORG},
        )
        await db.commit()


async def test_purge_org_does_not_raise_and_removes_the_connection(db_app):
    from app.org_consumer import purge_org
    from app.db import session, set_bypass_rls

    await _seed_connection(db_app)

    await purge_org(ORG)  # must not raise — see connection_verifications above

    async with session() as db:
        await set_bypass_rls(db)
        remaining = (
            await db.execute(
                text("SELECT count(*) AS n FROM integration_connections WHERE org_id = :o"),
                {"o": ORG},
            )
        ).one()
        assert remaining.n == 0
        message_attempts = (
            await db.execute(
                text("SELECT count(*) AS n FROM message_send_attempts WHERE org_id = :o"),
                {"o": ORG},
            )
        ).one()
        assert message_attempts.n == 0


async def test_purge_org_is_idempotent_on_an_org_with_nothing_to_delete(db_app):
    from app.org_consumer import purge_org

    # A redelivered org.deleted event, or one for an org with no integrations
    # data at all, must be a harmless no-op — not an error.
    await purge_org("99999999-9999-9999-9999-999999999999")


# ── Drift guard + "a deleted org stays deleted" (added with migration 0024_purged_orgs_guard) ───────────
async def _org_tables_in_schema() -> set[str]:
    from app.db import session, set_bypass_rls

    async with session() as db:
        await set_bypass_rls(db)
        rows = (
            await db.execute(
                text(
                    "SELECT c.relname FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid "
                    "AND a.attname = 'org_id' AND NOT a.attisdropped "
                    "WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition "
                    "AND c.relnamespace = 'public'::regnamespace AND c.relname <> 'purged_orgs'"
                )
            )
        ).scalars().all()
    return set(rows)


async def test_every_org_scoped_table_is_in_the_purge_list(db_app):
    from app.org_consumer import _TABLES

    missing = sorted(await _org_tables_in_schema() - set(_TABLES))
    assert not missing, (
        f"org-scoped tables {missing} are not purged by org.deleted, so they outlive their organization. "
        "Add them to _TABLES (children before parents, org_keys last)."
    )


async def _insert_sqlstate(table: str, org_id: str):
    from sqlalchemy.exc import DBAPIError

    from app.db import session, set_bypass_rls

    async with session() as db:
        await set_bypass_rls(db)
        try:
            # Only org_id is supplied: the guard trigger is BEFORE INSERT, so for a deleted org it fires first
            # (23514); for a live org the missing NOT NULL columns are reported instead (23502).
            await db.execute(text(f"INSERT INTO {table} (org_id) VALUES (:o)"), {"o": org_id})
            await db.commit()
            return None
        except DBAPIError as exc:
            await db.rollback()
            return getattr(exc.orig, "sqlstate", None) or getattr(exc.orig, "pgcode", None)


async def test_a_purged_org_cannot_be_recreated_by_a_late_write(db_app):
    from app.org_consumer import purge_org

    org = str(uuid.uuid4())
    assert await _insert_sqlstate("integration_connections", org) == "23502"  # a live org: only the NOT NULL columns object
    await purge_org(org)
    assert await _insert_sqlstate("integration_connections", org) == "23514"  # purged: refused, and 23514 is a PERMANENT error
    await purge_org(org)  # a redelivered org.deleted is still a harmless no-op
    other = str(uuid.uuid4())
    assert await _insert_sqlstate("integration_connections", other) == "23502"  # another org is unaffected
