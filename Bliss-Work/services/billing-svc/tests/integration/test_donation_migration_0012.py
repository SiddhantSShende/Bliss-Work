"""Migration 0012: upgrade over real earlier data, the rollback refusing to destroy BlissWork-Razorpay donations,
the rollback preserving historical rows, and re-applying. Runs in a SCRATCH database so the shared one is untouched."""
from __future__ import annotations

import uuid
from pathlib import Path
from urllib.parse import urlsplit, urlunsplit

import asyncpg
import pytest

pytestmark = pytest.mark.integration

ROOT = Path(__file__).resolve().parents[2]
MIGRATIONS = sorted((ROOT / "migrations").glob("*.sql"))
UP = ROOT / "migrations" / "0012_donations_blisswork_razorpay.sql"
DOWN = ROOT / "rollback" / "0012_donations_blisswork_razorpay_down.sql"
ORG, USER = str(uuid.uuid4()), str(uuid.uuid4())


@pytest.fixture
async def scratch(database_url):
    parts = urlsplit(database_url)
    name = "mig_" + uuid.uuid4().hex[:10]
    admin = await asyncpg.connect(database_url)
    await admin.execute(f'CREATE DATABASE "{name}"')
    conn = await asyncpg.connect(urlunsplit(parts._replace(path="/" + name)))
    try:
        yield conn
    finally:
        await conn.close()
        await admin.execute(f'DROP DATABASE "{name}" WITH (FORCE)')
        await admin.close()


async def _apply_through_0011(conn):
    for f in MIGRATIONS:
        if f.name < UP.name:
            await conn.execute(f.read_text())


async def _cols(conn, table):
    return {r["column_name"] for r in await conn.fetch(
        "SELECT column_name FROM information_schema.columns WHERE table_name = $1", table)}


async def _seed_history(conn):
    await conn.execute(
        "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, idempotency_key, receipt, payment_provider) "
        "VALUES ($1, $2, $3, 1, 9000, 90, 'pending', 'legacy1', 'rc1', 'razorpay'), ($4, $2, $3, 5, 45000, 90, 'pending', 'legacy2', 'rc2', 'razorpay')",
        uuid.uuid4(), uuid.UUID(ORG), uuid.UUID(USER), uuid.uuid4())
    await conn.execute(
        "INSERT INTO support_donations (id, org_id, user_id, amount_usd, status, idempotency_key, receipt, payment_provider, currency, "
        "aeiv_order_id, payment_reference, completed_at) VALUES ($1, $2, $3, 25, 'completed', 'hosted', 'rc3', 'aeiv', 'USD', 'ord_x', 'pay_x', now())",
        uuid.uuid4(), uuid.UUID(ORG), uuid.UUID(USER))


@pytest.mark.asyncio
async def test_upgrade_keeps_history_adds_the_new_schema_and_is_constrained(scratch):
    conn = scratch
    await _apply_through_0011(conn)
    await _seed_history(conn)
    before = await conn.fetch("SELECT id, status, payment_provider, amount_minor FROM support_donations ORDER BY idempotency_key")
    await conn.execute(UP.read_text())
    assert [tuple(r) for r in before] == [tuple(r) for r in await conn.fetch(
        "SELECT id, status, payment_provider, amount_minor FROM support_donations ORDER BY idempotency_key")]
    assert {"provider_order_status", "failure_reason", "dispute_status", "last_reconciled_at", "anomaly"} <= await _cols(conn, "support_donations")
    for t in ("support_donation_refunds", "support_donation_disputes", "support_donation_provider_events"):
        assert await _cols(conn, t)
    ins = ("INSERT INTO support_donations (id, org_id, user_id, amount_usd, status, idempotency_key, receipt, payment_provider, currency{x}) "
           "VALUES ($1, $2, $3, {amt}, '{st}', $4, $5, '{prov}', '{cur}'{v})")
    ok = ins.format(x="", amt=5, st="processing", prov="razorpay_usd", cur="USD", v="")
    await conn.execute(ok, uuid.uuid4(), uuid.UUID(ORG), uuid.UUID(USER), "n1", "rn1")
    with pytest.raises(asyncpg.CheckViolationError):      # below the one-dollar minimum is refused by the DATABASE
        await conn.execute(ins.format(x="", amt="0.50", st="pending", prov="razorpay_usd", cur="USD", v=""),
                           uuid.uuid4(), uuid.UUID(ORG), uuid.UUID(USER), "n2", "rn2")
    with pytest.raises(asyncpg.CheckViolationError):      # not a USD donation
        await conn.execute(ins.format(x="", amt=5, st="pending", prov="razorpay_usd", cur="EUR", v=""),
                           uuid.uuid4(), uuid.UUID(ORG), uuid.UUID(USER), "n3", "rn3")
    with pytest.raises(asyncpg.CheckViolationError):      # unknown status
        await conn.execute(ins.format(x="", amt=5, st="paid", prov="razorpay_usd", cur="USD", v=""),
                           uuid.uuid4(), uuid.UUID(ORG), uuid.UUID(USER), "n4", "rn4")
    did = await conn.fetchval("SELECT id FROM support_donations WHERE idempotency_key = 'n1'")
    await conn.execute("UPDATE support_donations SET gateway_order_id = 'order_UNIQ1', gateway_payment_id = 'pay_UNIQ1' WHERE id = $1", did)
    other = uuid.uuid4()
    await conn.execute(ok, other, uuid.UUID(ORG), uuid.UUID(USER), "n5", "rn5")
    with pytest.raises(asyncpg.UniqueViolationError):     # a Razorpay id can never belong to two donations
        await conn.execute("UPDATE support_donations SET gateway_payment_id = 'pay_UNIQ1' WHERE id = $1", other)
    await conn.execute("INSERT INTO support_donation_refunds (donation_id, razorpay_refund_id, razorpay_payment_id, amount_minor, status, source, idempotency_key) "
                       "VALUES ($1, 'rfnd_1', 'pay_UNIQ1', 100, 'pending', 'operator', 'k')", did)
    with pytest.raises(asyncpg.UniqueViolationError):     # one refund per (donation, idempotency key) and per provider refund id
        await conn.execute("INSERT INTO support_donation_refunds (donation_id, razorpay_refund_id, razorpay_payment_id, amount_minor, status, source, idempotency_key) "
                           "VALUES ($1, 'rfnd_2', 'pay_UNIQ1', 100, 'requested', 'operator', 'k')", did)
    await conn.execute("INSERT INTO support_donation_provider_events (event_id, event_type) VALUES ('evt_1', 't')")
    with pytest.raises(asyncpg.UniqueViolationError):     # an event id is processed once
        await conn.execute("INSERT INTO support_donation_provider_events (event_id, event_type) VALUES ('evt_1', 't')")
    with pytest.raises(asyncpg.ForeignKeyViolationError): # refunds hang off a real donation
        await conn.execute("INSERT INTO support_donation_refunds (donation_id, razorpay_payment_id, amount_minor, status, source) "
                           "VALUES ($1, 'pay_x', 1, 'requested', 'operator')", uuid.uuid4())


@pytest.mark.asyncio
async def test_rollback_refuses_while_blisswork_donations_exist_then_restores_the_old_schema_keeping_history(scratch):
    conn = scratch
    await _apply_through_0011(conn)
    await _seed_history(conn)
    await conn.execute(UP.read_text())
    did = uuid.uuid4()
    await conn.execute("INSERT INTO support_donations (id, org_id, user_id, amount_usd, status, idempotency_key, receipt, payment_provider, currency) "
                       "VALUES ($1, $2, $3, 5, 'pending', 'new', 'rcnew', 'razorpay_usd', 'USD')", did, uuid.UUID(ORG), uuid.UUID(USER))
    with pytest.raises(asyncpg.RaiseError, match="refusing to roll back"):
        await conn.execute(DOWN.read_text())
    assert await conn.fetchval("SELECT count(*) FROM support_donations WHERE payment_provider = 'razorpay_usd'") == 1
    await conn.execute("DELETE FROM support_donations WHERE id = $1", did)
    await conn.execute(DOWN.read_text())
    assert "provider_order_status" not in await _cols(conn, "support_donations")
    assert not await _cols(conn, "support_donation_refunds")
    rows = await conn.fetch("SELECT payment_provider, status FROM support_donations ORDER BY idempotency_key")
    assert [tuple(r) for r in rows] == [("aeiv", "completed"), ("razorpay", "pending"), ("razorpay", "pending")]
    await conn.execute(UP.read_text())   # and the migration re-applies cleanly after a rollback
    assert await _cols(conn, "support_donation_provider_events")
