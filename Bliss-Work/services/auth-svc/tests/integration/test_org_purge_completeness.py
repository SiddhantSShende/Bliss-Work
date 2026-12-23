"""purge_one() against a REAL Postgres: an organization's deletion leaves nothing of the org behind.

Two kinds of proof, because each catches what the other cannot:

* DRIFT GUARD. Every table in the migrated schema that carries an `org_id` / `workspace_id` column must either be
  deleted by PURGE_STATEMENTS or sit on the explicit RETAINED list below with its reason. A table added by a later
  migration that nobody remembered to purge fails here, instead of silently outliving its organization.
* BEHAVIOUR. A seeded organization (members, an identity used only here, an identity shared with another org,
  invites, subscription and billing records, exemptions, queued events) is purged; every org-scoped row is gone,
  the shared identity and the OTHER organization's rows are untouched, and the tombstone + `org.deleted`
  announcement exist.

Marked `integration` (needs Docker/Postgres); excluded from the unit gate.
"""
from __future__ import annotations

import json
import re
import uuid
from datetime import datetime, timedelta, timezone

import pytest
from sqlalchemy import text

from app import service
from app.config import settings
from app.jobs import purge_orgs
from crypto import init_cryptor

pytestmark = pytest.mark.integration

# Org-scoped tables that purge_one deliberately keeps (or deletes by a path other than PURGE_STATEMENTS).
RETAINED = {
    "org_keys": "deleted by purge_one itself (the crypto-shred), before the statements run",
    "audit_log": "removed by the audit_purge_org() function (migration 0031), the only legal delete path",
    "deleted_orgs": "the tombstone: org id, slug, requester, request time — written by purge_one, never purged",
    "aeiv_deletion_notices": "the durable notice telling AEIV the org is gone; must survive until delivered",
    "organization_deletion_jobs": "the job record (status/steps) of the deletion itself; no personal data",
    "organization_subscriptions": "SCRUBBED, not deleted: only (org id, AEIV subscription id, last event id/version) remain, so AEIV's "
    "expected post-deletion events are recognised and stay quiet (billing/events.py _expected_after_deletion)",
}


@pytest.fixture(autouse=True)
def _init_cryptor():
    init_cryptor(settings)


async def _org_scoped_tables(conn) -> list[str]:
    rows = await conn.execute(
        text(
            "SELECT DISTINCT c.table_name FROM information_schema.columns c "
            "JOIN information_schema.tables t USING (table_schema, table_name) "
            "WHERE c.table_schema = 'public' AND t.table_type = 'BASE TABLE' "
            "AND c.column_name IN ('org_id', 'workspace_id') ORDER BY 1"
        )
    )
    return [r[0] for r in rows]


async def test_every_org_scoped_table_is_purged_or_explicitly_retained(sa_engine):
    async with sa_engine.begin() as conn:
        tables = await _org_scoped_tables(conn)
    statements = " ".join(purge_orgs.PURGE_STATEMENTS)
    missing = [
        t
        for t in tables
        if t not in RETAINED and not re.search(rf"DELETE FROM {t}\b", statements)
    ]
    assert not missing, (
        f"org-scoped tables that outlive their organization: {missing}. Add a DELETE to "
        "PURGE_STATEMENTS (children before `users`) or, with a reason, to RETAINED."
    )
    stale = [t for t in RETAINED if t not in tables]
    assert not stale, f"RETAINED names tables that no longer exist: {stale}"


async def _seed_user(conn, org_id: str, name: str, identity_id: str | None) -> str:
    uid = str(uuid.uuid4())
    await conn.execute(
        text(
            "INSERT INTO users (id, org_id, username, password_hash, identity_id, display_name) "
            "VALUES (:id, :org, :u, 'x', :iid, :dn)"
        ),
        {"id": uid, "org": org_id, "u": f"{name}-{uid[:8]}", "iid": identity_id, "dn": name},
    )
    return uid


async def _seed_identity(conn, label: str) -> str:
    iid = str(uuid.uuid4())
    await conn.execute(
        text("INSERT INTO identities (id, email_bidx, password_hash) VALUES (:id, :b, 'h')"),
        {"id": iid, "b": uuid.uuid4().bytes + uuid.uuid4().bytes},
    )
    return iid


async def _seed_org_data(conn, org_id: str, *, due: bool) -> dict[str, str]:
    now = datetime.now(timezone.utc)
    await conn.execute(
        text(
            "INSERT INTO orgs (id, name, slug, delete_requested_at, delete_requested_by, purge_after) "
            "VALUES (:id, :n, :s, :req, :by, :after)"
        ),
        {
            "id": org_id,
            "n": f"Org {org_id[:8]}",
            "s": f"org-{org_id}",
            "req": now - timedelta(days=40) if due else None,
            "by": str(uuid.uuid4()) if due else None,
            "after": now - timedelta(days=1) if due else None,
        },
    )
    out: dict[str, str] = {}
    out["solo_identity"] = await _seed_identity(conn, "solo")
    out["shared_identity"] = await _seed_identity(conn, "shared")
    out["solo_user"] = await _seed_user(conn, org_id, "solo", out["solo_identity"])
    out["shared_user"] = await _seed_user(conn, org_id, "shared", out["shared_identity"])
    token_hash = uuid.uuid4().bytes + uuid.uuid4().bytes
    out["token_hex"] = token_hash.hex()
    role_id = (await conn.execute(text("SELECT id FROM roles ORDER BY id LIMIT 1"))).scalar_one()
    await conn.execute(
        text("INSERT INTO user_roles (user_id, role_id, org_id) VALUES (:u, :r, :org)"),
        {"u": out["solo_user"], "r": role_id, "org": org_id},
    )
    await conn.execute(
        text(
            "INSERT INTO invites (id, org_id, email, role_id, token_hash, expires_at) "
            "VALUES (:id, :org, :e, :r, :h, now() + interval '1 day')"
        ),
        {"id": str(uuid.uuid4()), "org": org_id, "e": f"inv-{org_id[:8]}@example.test", "r": role_id, "h": token_hash},
    )
    await conn.execute(
        text(
            "INSERT INTO routing_directory (key_type, key_value, home_site) VALUES ('invite', :k, 'site-a')"
        ),
        {"k": token_hash.hex()},
    )
    await conn.execute(
        text("INSERT INTO invite_batches (id, org_id, created_by, result) VALUES (:id, :org, :by, CAST('{}' AS jsonb))"),
        {"id": str(uuid.uuid4()), "org": org_id, "by": out["solo_user"]},
    )
    await conn.execute(
        text(
            "INSERT INTO subscription_payments (org_id, aeiv_subscription_id, payment_reference, plan_type, quantity, "
            "period_start, period_end) VALUES (:org, 'sub', :ref, 'monthly', 5, now(), now() + interval '30 days')"
        ),
        {"org": org_id, "ref": f"pay-{uuid.uuid4()}"},
    )
    await conn.execute(
        text(
            "INSERT INTO organization_subscriptions (org_id, aeiv_customer_id, aeiv_subscription_id, plan_type, current_period_end, "
            "last_payment_reference) VALUES (:org, 'cus_1', :sub, 'monthly', now() + interval '10 days', 'pay_1')"
        ),
        {"org": org_id, "sub": f"sub_{org_id[:8]}"},
    )
    await conn.execute(
        text(
            "INSERT INTO billing_events (event_id, org_id, event_type, payload) "
            "VALUES (:e, :org, 'subscription.updated', CAST('{}' AS jsonb))"
        ),
        {"e": f"evt-{uuid.uuid4()}", "org": org_id},
    )
    await conn.execute(
        text(
            "INSERT INTO admin_exemptions (id, scope, workspace_id, reason, created_by, approved_by) "
            "VALUES (:id, 'workspace', :org, 'test', 'a', 'b')"
        ),
        {"id": str(uuid.uuid4()), "org": org_id},
    )
    await conn.execute(
        text("INSERT INTO outbox (id, topic, kafka_key, payload) VALUES (:id, 'auth.events', :k, CAST(:p AS jsonb))"),
        {
            "id": str(uuid.uuid4()),
            "k": org_id,
            "p": json.dumps({"type": "invite.created", "orgId": org_id, "email": "someone@example.test"}),
        },
    )
    return out


async def _count(conn, sql: str, **params) -> int:
    return (await conn.execute(text(sql), params)).scalar_one()


async def test_purge_removes_the_whole_organization_and_nothing_of_another(sa_engine):
    gone, kept = str(uuid.uuid4()), str(uuid.uuid4())
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        g = await _seed_org_data(conn, gone, due=True)
        k = await _seed_org_data(conn, kept, due=False)
        # The "shared" person also belongs to the OTHER org: that membership is what keeps their identity alive.
        await _seed_user(conn, kept, "shared-elsewhere", g["shared_identity"])

    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await purge_orgs.purge_one(conn, gone, f"org-{gone}", None)

    tables = [
        "users", "user_roles", "invites", "invite_batches", "subscription_payments",
        "billing_events", "admin_exemptions", "org_keys",
    ]
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        for t in tables:
            col = "workspace_id" if t == "admin_exemptions" else "org_id"
            assert await _count(conn, f"SELECT count(*) FROM {t} WHERE {col} = :o", o=gone) == 0, t
        # the subscription row is scrubbed to its three opaque fields, not deleted (see RETAINED)
        sub = (await conn.execute(text("SELECT aeiv_subscription_id, aeiv_customer_id, plan_type, current_period_end, last_payment_reference FROM organization_subscriptions WHERE org_id = :o"), {"o": gone})).one()
        assert sub.aeiv_customer_id is None and sub.plan_type is None and sub.current_period_end is None and sub.last_payment_reference is None
        # identities: the one used only here is gone, the shared one survives
        assert await _count(conn, "SELECT count(*) FROM identities WHERE id = :i", i=g["solo_identity"]) == 0
        assert await _count(conn, "SELECT count(*) FROM identities WHERE id = :i", i=g["shared_identity"]) == 1
        # invite routing entry gone; the other org's is untouched
        assert await _count(conn, "SELECT count(*) FROM routing_directory WHERE key_value = :k", k=g["token_hex"]) == 0
        assert await _count(conn, "SELECT count(*) FROM routing_directory WHERE key_value = :k", k=k["token_hex"]) == 1
        # queued events: the org's old ones are gone, only the announcement is left
        types = [
            r[0]
            for r in await conn.execute(
                text("SELECT payload->>'type' FROM outbox WHERE payload->>'orgId' = :o"), {"o": gone}
            )
        ]
        assert types == ["org.deleted"], types
        # tombstone + stub
        assert await _count(conn, "SELECT count(*) FROM deleted_orgs WHERE org_id = :o", o=gone) == 1
        assert await _count(conn, "SELECT count(*) FROM orgs WHERE id = :o AND deleted_at IS NOT NULL", o=gone) == 1
        # the other organization is complete
        for t in tables:
            if t == "org_keys":
                continue
            col = "workspace_id" if t == "admin_exemptions" else "org_id"
            assert await _count(conn, f"SELECT count(*) FROM {t} WHERE {col} = :o", o=kept) >= 1, f"{t} (other org)"
        assert await _count(conn, "SELECT count(*) FROM identities WHERE id = :i", i=k["solo_identity"]) == 1
        assert await _count(conn, "SELECT count(*) FROM outbox WHERE payload->>'orgId' = :o", o=kept) == 1


async def test_replay_reannounces_only_purged_orgs(sa_engine, monkeypatch):
    """The recovery path for a consumer that missed `org.deleted` (Kafka retention is 7 days)."""
    from app.jobs import replay_org_deleted

    gone, live = str(uuid.uuid4()), str(uuid.uuid4())
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await _seed_org_data(conn, gone, due=True)
        await _seed_org_data(conn, live, due=False)
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await purge_orgs.purge_one(conn, gone, f"org-{gone}", None)

    monkeypatch.setattr(replay_org_deleted, "engine", sa_engine)
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("DELETE FROM outbox WHERE payload->>'orgId' = :o"), {"o": gone})  # pretend the original is long gone

    assert await replay_org_deleted.run([gone]) == 1
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        types = [r[0] for r in await conn.execute(text("SELECT payload->>'type' FROM outbox WHERE payload->>'orgId' = :o"), {"o": gone})]
    assert types == ["org.deleted"]

    # A live organization can never be announced as deleted.
    with pytest.raises(SystemExit):
        await replay_org_deleted.run([live])
