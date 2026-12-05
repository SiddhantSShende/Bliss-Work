"""Events AEIV sends AFTER BlissWork deleted an organisation (G-04).

AEIV's handoff: BlissWork deletes the organisation, tells AEIV, and AEIV then sends `subscription.cancelled` and `subscription.deleted`.
Those are EXPECTED and must not page. Everything genuinely suspicious must still be loud: money for a deleted organisation, an unknown
organisation or subscription, a subscription id that is not the one recorded, a cross-tenant claim. Real Postgres + signed webhook."""
from __future__ import annotations

import uuid
from datetime import timedelta

import pytest

from app.billing import notify
from app.jobs import billing_sync
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_aeiv_deletion_notice import _engines, paid_org, request_user_purge  # noqa: F401  (autouse wiring + helpers)
from tests.integration.test_subscription_lifecycle import T0, _wiring, snap  # noqa: F401

pytestmark = pytest.mark.integration
D = timedelta


@pytest.fixture
def alerts(monkeypatch, env):  # noqa: F811
    seen = []
    real = notify.notify_platform

    async def spy(conn, kind, dedup, org_id=None, **facts):
        seen.append((kind, facts.get("eventType") or facts.get("reason")))
        return await real(conn, kind, dedup, org_id, **facts)

    monkeypatch.setattr(notify, "notify_platform", spy)
    monkeypatch.setattr(billing_sync, "engine", env.engine)
    return seen


async def status_of(env_, event_id):
    r = (await env_.q("SELECT processing_status AS s, error FROM billing_events WHERE event_id=:i", i=event_id))[0]
    return r["s"], r["error"]


async def deleted_org(env_, sub="sub_A"):
    oid = await paid_org(env_, sub=sub)
    await request_user_purge(env_, oid)
    return oid


def cancelled(env_, oid, version=2, sub="sub_A"):
    return env_.sim.event("subscription.cancelled", snap(env_, oid, version, T0, sub=sub, status="cancelled", grants=False, payment=None))


def deleted(env_, version, sub="sub_A"):
    return env_.sim.event("subscription.deleted", {"aeiv_subscription_id": sub, "version": version})


# ── expected: quiet, audited, idempotent, ordered ──────────────────────────────────────────────────────────────────

async def test_the_expected_cancelled_then_deleted_after_a_blissworks_deletion_are_recorded_quietly(env, alerts):  # noqa: F811
    oid = await deleted_org(env)
    c, d = cancelled(env, oid, 2), deleted(env, 3)
    assert (await env.post(c)).status_code == 200 and (await env.post(d)).status_code == 200
    sc, ec = await status_of(env, c["id"])
    sd, ed = await status_of(env, d["id"])
    assert sc == "processed" and "expected after BlissWork deleted the organization" in ec                      # the audit row
    assert sd == "processed" and "expected after BlissWork deleted the organization" in ed
    assert alerts == []                                                                                           # nothing paged
    assert (await env.sub(oid))["last_event_version"] == 3 and (await env.sub(oid))["aeiv_subscription_id"] == "sub_A"
    assert (await env.q("SELECT org_id::text AS o FROM billing_events WHERE event_id=:i", i=d["id"]))[0]["o"] == oid  # tied to the deleted org
    assert await billing_sync._events_attention() == 0                                                            # not in the "needs a person" count


async def test_expected_events_keep_idempotency_and_version_ordering(env, alerts):  # noqa: F811
    oid = await deleted_org(env)
    d3 = deleted(env, 3)
    assert (await env.post(d3)).status_code == 200
    n = await env.n_events()
    assert (await env.post(d3)).status_code == 200 and await env.n_events() == n                                    # same event id: no-op
    late = cancelled(env, oid, 2)                                                                                   # an older version arriving late
    assert (await env.post(late)).status_code == 200
    assert (await status_of(env, late["id"]))[0] == "stale" and (await env.sub(oid))["last_event_version"] == 3
    assert alerts == [] and await billing_sync._events_attention() == 0


# ── still loud: genuine orphans, mismatches, money, cross-tenant ───────────────────────────────────────────────────

async def test_an_unknown_organisation_is_still_an_alerted_orphan(env, alerts):  # noqa: F811
    ghost = str(uuid.uuid4())
    ev = env.sim.event("subscription.cancelled", snap(env, ghost, 2, T0, status="cancelled", grants=False, payment=None))
    assert (await env.post(ev)).status_code == 200
    assert (await status_of(env, ev["id"]))[0] == "orphaned" and alerts == [("PLATFORM_ORPHAN", "subscription.cancelled")]


async def test_an_unknown_subscription_deletion_is_still_an_alerted_orphan(env, alerts):  # noqa: F811
    await deleted_org(env)
    ev = deleted(env, 9, sub="sub_NEVER_RECORDED")
    assert (await env.post(ev)).status_code == 200
    assert (await status_of(env, ev["id"]))[0] == "orphaned" and alerts == [("PLATFORM_ORPHAN", "subscription.deleted")]


async def test_a_deleted_organisation_with_a_different_subscription_id_is_still_alerted(env, alerts):  # noqa: F811
    oid = await deleted_org(env, sub="sub_A")
    ev = cancelled(env, oid, 2, sub="sub_OTHER")                    # not the id BlissWork recorded for that organisation
    assert (await env.post(ev)).status_code == 200
    assert (await status_of(env, ev["id"]))[0] == "orphaned" and alerts == [("PLATFORM_ORPHAN", "subscription.cancelled")]


@pytest.mark.parametrize("etype", ["subscription.activated", "subscription.renewed", "subscription.updated", "subscription.reactivated",
                                   "subscription.refunded", "subscription.expired", "subscription.payment_failed"])
async def test_any_other_event_for_a_deleted_organisation_stays_loud_above_all_payments(env, alerts, etype):  # noqa: F811
    oid = await deleted_org(env)
    ev = env.sim.event(etype, snap(env, oid, 5, T0, ref="pay_AFTERDELETE"))
    assert (await env.post(ev)).status_code == 200
    assert (await status_of(env, ev["id"]))[0] == "orphaned" and alerts == [("PLATFORM_ORPHAN", etype)]
    assert (await env.q("SELECT count(*) AS n FROM subscription_payments WHERE payment_reference='pay_AFTERDELETE'"))[0]["n"] == 0


@pytest.mark.parametrize("version", [0, -1, "3", True, None])
async def test_a_post_deletion_event_without_a_valid_version_is_not_treated_as_expected(env, alerts, version):  # noqa: F811
    await deleted_org(env)
    ev = env.sim.event("subscription.deleted", {"aeiv_subscription_id": "sub_A", "version": version})
    assert (await env.post(ev)).status_code == 200
    assert (await status_of(env, ev["id"]))[0] in ("orphaned", "conflict") and alerts and await billing_sync._events_attention() == 1


async def test_cross_tenant_claims_are_not_expected_events(env, alerts):  # noqa: F811
    gone = await deleted_org(env, sub="sub_GONE")
    live = await paid_org(env, sub="sub_LIVE")
    live_before = await env.sub(live)
    # the deleted organisation's reference carrying the LIVE organisation's subscription id
    ev1 = cancelled(env, gone, 2, sub="sub_LIVE")
    # the live organisation's reference carrying the DELETED organisation's subscription id
    ev2 = cancelled(env, live, 2, sub="sub_GONE")
    for ev in (ev1, ev2):
        assert (await env.post(ev)).status_code == 200
    assert (await status_of(env, ev1["id"]))[0] == "orphaned"
    s2, e2 = await status_of(env, ev2["id"])
    assert s2 == "processed" and "not entitled" in e2          # an unpaid snapshot of another subscription changes nothing (existing rule) ...
    assert len(alerts) == 1                                      # ... and only the genuinely inconsistent claim paged
    after = await env.sub(live)
    assert after["aeiv_subscription_id"] == "sub_LIVE" and after["last_event_version"] == live_before["last_event_version"] and after["subscription_status"] == live_before["subscription_status"]


async def test_an_unauthenticated_post_deletion_event_is_rejected_and_stores_nothing(env, alerts):  # noqa: F811
    oid = await deleted_org(env)
    ev = cancelled(env, oid, 2)
    raw, h = env.sim.sign(ev, secret="x" * 40)
    n = await env.n_events()
    r = await env.client.post("/v1/integrations/aeiv/billing/webhook", content=raw, headers=h)
    assert r.status_code == 401 and await env.n_events() == n and alerts == []
