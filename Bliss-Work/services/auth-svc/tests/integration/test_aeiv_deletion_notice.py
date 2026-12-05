"""AEIV is told, reliably, that BlissWork deleted an organisation (G-03): durable, authenticated, retried, idempotent, alertable.

Real Postgres; the AEIV side is the in-repo simulator (it implements the documented `POST /organizations/{ref}/deleted`).
Proves BlissWork's half only."""
from __future__ import annotations

import asyncio
from datetime import datetime, timedelta, timezone

import httpx
import pytest
import pytest_asyncio
from sqlalchemy import text

from app import service
from app.billing import aeiv_client, aeiv_deletion_notice as adn
from app.config import settings
from app.jobs import billing_sync, purge_orgs
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_subscription_lifecycle import T0, _wiring, buy  # noqa: F401
from tests.integration.test_billing_notices import org_with_admins

pytestmark = pytest.mark.integration
D = timedelta
NOW = datetime.now(timezone.utc) + D(hours=1)          # notices are stamped by the database clock; 'now' for the sender is just after it


@pytest_asyncio.fixture(autouse=True)
async def _engines(monkeypatch, env):  # noqa: F811
    async with env.engine.begin() as c:                          # notices of other tests' organisations must not be delivered here
        await service.set_bypass_rls(c)
        await c.execute(text("DELETE FROM aeiv_deletion_notices"))
    monkeypatch.setattr(purge_orgs, "engine", env.engine)

    class _NoCache:
        def purge_org(self, org_id):
            return None

    monkeypatch.setattr(purge_orgs, "cryptor", lambda: _NoCache())

    async def no_warn(dry_run=False):
        return 0

    monkeypatch.setattr(purge_orgs, "warn_expiring", no_warn)


class Spy:
    def __init__(self):
        self.rows = []

    def __getattr__(self, level):
        return lambda event, **kw: self.rows.append((level, event, kw))

    def events(self, level):
        return [e for (lv, e, _) in self.rows if lv == level]


async def paid_org(env_, sub="sub_A"):
    oid, _ = await org_with_admins(env_, admins=1)
    await buy(env_, oid, sub=sub)
    return oid


async def request_user_purge(env_, oid):
    """What POST /auth/org/delete does, once its grace period has passed: purge_orgs then destroys the organisation."""
    async with env_.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE orgs SET delete_requested_at=now()-interval '40 days', purge_after=now()-interval '10 days' WHERE id=:o"), {"o": oid})
    assert await purge_orgs.run() == 1


async def notice(env_, oid):
    rows = await env_.q("SELECT * FROM aeiv_deletion_notices WHERE org_id=:o", o=oid)
    return rows[0] if rows else None


async def queue(env_, oid):
    async with env_.engine.begin() as c:
        await service.set_bypass_rls(c)
        return await adn.enqueue(c, oid)


# ── every deletion path queues a durable notice ────────────────────────────────────────────────────────────────────

async def test_the_user_requested_purge_queues_a_durable_notice_in_the_purge_transaction(env):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    n = await notice(env, oid)
    assert (await env.q("SELECT deleted_at FROM orgs WHERE id=:o", o=oid))[0]["deleted_at"] is not None
    assert n["status"] == "pending" and n["attempts"] == 0 and n["delivered_at"] is None


async def test_an_organisation_aeiv_can_never_have_heard_of_gets_no_notice(env):  # noqa: F811
    oid, _ = await org_with_admins(env, admins=1)               # no subscription, no handover token, no AEIV event
    await request_user_purge(env, oid)
    assert await notice(env, oid) is None


async def test_an_organisation_that_only_started_a_checkout_does_get_one(env):  # noqa: F811
    oid, _ = await org_with_admins(env, admins=1)
    async with env.engine.begin() as c:                          # a handover token was minted: AEIV may hold an unpaid checkout for it
        await service.set_bypass_rls(c)
        uid = (await c.execute(text("SELECT id FROM users WHERE org_id=:o LIMIT 1"), {"o": oid})).scalar()
        await c.execute(text("INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose) VALUES ('abc123', :o, :u, 'checkout')"), {"o": oid, "u": uid})
    await request_user_purge(env, oid)
    assert (await notice(env, oid))["status"] == "pending"


async def test_queueing_twice_never_makes_two_notices(env):  # noqa: F811
    oid = await paid_org(env)
    assert await queue(env, oid) is True and await queue(env, oid) is False
    assert (await env.q("SELECT count(*) AS n FROM aeiv_deletion_notices WHERE org_id=:o", o=oid))[0]["n"] == 1


# ── delivery: authenticated, idempotent ────────────────────────────────────────────────────────────────────────────

async def test_delivery_calls_the_documented_endpoint_signed_once_and_never_again(env):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    r = await adn.deliver_due(NOW)
    assert (r.delivered, r.retried, r.failed_permanent) == (1, 0, 0)
    n = await notice(env, oid)
    assert n["status"] == "delivered" and n["attempts"] == 1 and n["delivered_at"] is not None and n["last_error"] is None
    assert env.sim.deleted == [oid]                                                   # the simulator verified our signature
    assert env.sim.bad_signature_seen == 0
    assert any(c.startswith("POST ") and c.endswith(f"/organizations/{oid}/deleted") for c in env.sim.pull_calls)
    r2 = await adn.deliver_due(NOW + D(days=1))
    assert (r2.delivered, r2.retried) == (0, 0) and env.sim.deleted == [oid]           # a delivered notice is never sent again


async def test_two_senders_at_once_send_it_once(env):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    a, b = await asyncio.gather(adn.deliver_due(NOW), adn.deliver_due(NOW))
    assert a.delivered + b.delivered == 1 and env.sim.deleted == [oid]


# ── retries, process failure, permanent failure ────────────────────────────────────────────────────────────────────

async def test_a_failed_delivery_is_retried_with_bounded_back_off_and_then_succeeds(env):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    aeiv_client.set_transport(httpx.MockTransport(lambda r: httpx.Response(503)))
    assert (await adn.deliver_due(NOW)).retried == 1
    n = await notice(env, oid)
    assert (n["status"], n["attempts"], n["last_error"]) == ("pending", 1, "503_") and n["next_attempt_at"] == NOW + D(seconds=60)
    assert (await adn.deliver_due(NOW + D(seconds=30))).retried == 0                    # not due yet: no hammering
    assert (await adn.deliver_due(NOW + D(seconds=61))).retried == 1                    # second failure doubles the wait
    assert (await notice(env, oid))["next_attempt_at"] == NOW + D(seconds=61) + D(seconds=120)
    aeiv_client.set_transport(env.sim.transport())                                      # AEIV recovers
    assert (await adn.deliver_due(NOW + D(hours=1))).delivered == 1
    assert (await notice(env, oid))["status"] == "delivered" and env.sim.deleted == [oid]


def test_the_back_off_is_bounded():
    assert adn._backoff(1) == D(seconds=60) and adn._backoff(2) == D(seconds=120) and adn._backoff(30) == D(hours=6)


async def test_a_sender_that_dies_mid_call_loses_nothing_the_lease_expires_and_it_is_retried(env, monkeypatch):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)

    async def killed(org_ref):
        raise asyncio.CancelledError()                                                  # the process is killed during the HTTP call

    real_notify = aeiv_client.notify_deleted
    monkeypatch.setattr(aeiv_client, "notify_deleted", killed)
    with pytest.raises(asyncio.CancelledError):
        await adn.deliver_due(NOW)
    n = await notice(env, oid)
    assert n["status"] == "sending" and n["attempts"] == 1                              # claimed, never finished
    monkeypatch.setattr(aeiv_client, "notify_deleted", real_notify)                     # the restarted process has a working client
    assert (await adn.deliver_due(NOW + D(minutes=1))).delivered == 0                    # the lease has not expired: another sender may be working
    assert (await adn.deliver_due(NOW + D(minutes=6))).delivered == 1                    # lease expired: picked up again
    assert env.sim.deleted == [oid] and (await notice(env, oid))["attempts"] == 2


async def test_permanent_failure_is_final_visible_and_alerted(env, monkeypatch):  # noqa: F811
    spy = Spy()
    monkeypatch.setattr(adn, "log", spy)
    monkeypatch.setattr(settings, "billing_aeiv_notice_max_attempts", 2)
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    aeiv_client.set_transport(httpx.MockTransport(lambda r: httpx.Response(500)))
    assert (await adn.deliver_due(NOW)).retried == 1
    r = await adn.deliver_due(NOW + D(hours=1))
    assert r.failed_permanent == 1 and r.failures == 1
    n = await notice(env, oid)
    assert n["status"] == "failed_permanent" and n["attempts"] == 2
    assert "aeiv_deletion_notice_failed_permanently" in spy.events("error")
    assert (await adn.deliver_due(NOW + D(days=3))).retried == 0                         # final: no further attempts
    m = await adn.collect_metrics(NOW + D(days=3))
    assert m["failed_permanent"] == 1 and m["pending"] == 0


async def test_an_answer_about_another_organisation_is_not_our_confirmation(env):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    aeiv_client.set_transport(httpx.MockTransport(lambda r: httpx.Response(200, json={"organization_ref": "someone-else", "cancelled": [], "announced_deleted": []})))
    assert (await adn.deliver_due(NOW)).retried == 1
    assert (await notice(env, oid))["status"] == "pending"


async def test_without_aeiv_credentials_nothing_is_dropped_or_marked_delivered(env, monkeypatch):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    r = await adn.deliver_due(NOW)
    assert r.skipped_unconfigured and r.delivered == 0
    assert (await notice(env, oid))["status"] == "pending" and (await adn.collect_metrics(NOW + D(days=2)))["pending"] == 1
    assert (await adn.collect_metrics(NOW + D(days=2)))["oldest_pending_seconds"] > 0


async def test_the_metrics_are_counts_and_ages_with_no_tenant_identifiers(env):  # noqa: F811
    oid = await paid_org(env)
    await request_user_purge(env, oid)
    m = await adn.collect_metrics(NOW)
    assert set(m) == {"pending", "failed_permanent", "retrying", "oldest_pending_seconds"} and m["pending"] == 1
    lines = billing_sync._metric_lines({"deletion_notices_pending": 1, "deletion_notices_failed_permanent": 0,
                                        "deletion_notices_oldest_pending_seconds": 5, "deletion_notices_delivered": 2}, "ok", 1.0, 2.0)
    assert "blisswork_billing_sync_deletion_notices_pending 1" in lines and "blisswork_billing_sync_deletion_notices_failed_permanent 0" in lines
    assert oid not in "\n".join(lines)
