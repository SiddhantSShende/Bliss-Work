"""Organization deletion reaches billingdb (billing-svc is decommissioned, so the purge is the offline
`python -m app.org_purge <org>`): every org-scoped table is covered (drift guard), one org's rows are removed with
its children and outbox payloads, another org is untouched, and a repeat is a no-op."""
from __future__ import annotations

import json
import uuid

import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration


async def _scalar(sql: str, **params):
    from app.db import session

    async with session() as db:
        return (await db.execute(text(sql), params)).scalar_one()


async def test_every_org_scoped_table_is_covered(db_app):
    from app.org_purge import ORG_TABLES

    tables = set(
        (
            await _fetch(
                "SELECT DISTINCT table_name FROM information_schema.columns c WHERE table_schema = 'public' "
                "AND column_name = 'org_id' AND EXISTS (SELECT 1 FROM information_schema.tables t "
                "WHERE t.table_name = c.table_name AND t.table_type = 'BASE TABLE')"
            )
        )
    )
    assert tables - set(ORG_TABLES) == set(), f"org-scoped billingdb tables outlive their org: {tables - set(ORG_TABLES)}"


async def _fetch(sql: str) -> list[str]:
    from app.db import session

    async with session() as db:
        return [r[0] for r in (await db.execute(text(sql))).all()]


async def test_purge_removes_the_org_and_its_children_and_nothing_else(db_app):
    from app.db import session
    from app.org_purge import purge_org

    gone, kept = str(uuid.uuid4()), str(uuid.uuid4())
    async with session() as db:
        for org in (gone, kept):
            await db.execute(text("INSERT INTO billing_accounts (org_id) VALUES (:o)"), {"o": org})
            await db.execute(
                text("INSERT INTO credit_ledger (id, org_id, delta, balance_after, reason) VALUES (:i, :o, 5, 5, 'seed')"),
                {"i": str(uuid.uuid4()), "o": org},
            )
            await db.execute(
                text("INSERT INTO support_donations (id, user_id, org_id, amount_usd, idempotency_key, receipt) VALUES (:i, :u, :o, 5, :k, :k)"),
                {"i": str(uuid.uuid4()), "u": str(uuid.uuid4()), "o": org, "k": f"k-{uuid.uuid4()}"},
            )
            await db.execute(
                text("INSERT INTO outbox (id, topic, kafka_key, payload) VALUES (:i, 'billing.events', :o, CAST(:p AS jsonb))"),
                {"i": str(uuid.uuid4()), "o": org, "p": json.dumps({"type": "x", "orgId": org})},
            )
        await db.commit()

    first = await purge_org(gone)
    assert first["billing_accounts"] == 1 and first["credit_ledger"] == 1 and first["support_donations"] == 1 and first["outbox"] == 1
    for table in ("billing_accounts", "credit_ledger", "support_donations"):
        assert await _scalar(f"SELECT count(*) FROM {table} WHERE org_id = :o", o=gone) == 0
        assert await _scalar(f"SELECT count(*) FROM {table} WHERE org_id = :o", o=kept) == 1
    assert await _scalar("SELECT count(*) FROM outbox WHERE payload->>'orgId' = :o", o=kept) == 1
    assert await purge_org(gone) == {}  # a repeat is a harmless no-op


async def test_a_malformed_org_id_fails_loudly(db_app):
    from app.org_purge import purge_org

    with pytest.raises(ValueError):
        await purge_org("not-a-uuid")
