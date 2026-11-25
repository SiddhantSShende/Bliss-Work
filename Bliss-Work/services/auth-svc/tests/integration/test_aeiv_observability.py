"""What the alert rules in infra/observability/prometheus/rules/billing_sync.yml depend on: the metric NAMES billing-sync
pushes, the count of events a person must look at (any kind, last 7 days), and the webhook's rejection counter."""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

import pytest

from app.jobs import billing_sync
from app.routes import aeiv_webhook
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_aeiv_billing import URL
from tests.integration.test_billing_sync_job import job  # noqa: F401

pytestmark = pytest.mark.integration

FEED = {"pages": 3, "late": 1, "cursor_resets": 2, "forward_pages": 2, "replay_pages": 1, "forward_complete": True,
        "replay_complete": False, "replay_passes_finished": 0, "incomplete": True}


def test_every_metric_the_alert_rules_use_is_pushed():
    lines = billing_sync._metric_lines({"feed": FEED, "events_attention": 4, "donation_events_attention": 1,
                                        "donations": {"errors": 0, "unapplied": 0}}, "degraded", 1.5, 1000.0)
    got = {l.split(" ")[0]: l.split(" ")[1] for l in lines}
    assert got["blisswork_billing_sync_feed_incomplete"] == "1"
    assert got["blisswork_billing_sync_feed_cursor_resets"] == "2" and got["blisswork_billing_sync_feed_late"] == "1"
    assert got["blisswork_billing_sync_feed_forward_pages"] == "2" and got["blisswork_billing_sync_feed_replay_pages"] == "1"
    assert got["blisswork_billing_sync_events_attention"] == "4" and got["blisswork_billing_sync_last_run_ok"] == "0"
    assert "blisswork_billing_sync_last_tick_timestamp_seconds" in got, "a degraded run still completed its tick"


def test_a_failed_run_pushes_no_tick_and_no_feed_series_when_the_feed_was_not_read():
    got = {l.split(" ")[0] for l in billing_sync._metric_lines({}, "failed", 0.1, 1.0)}
    assert "blisswork_billing_sync_last_tick_timestamp_seconds" not in got
    assert not any("feed_" in n for n in got)


async def test_events_attention_counts_subscription_and_donation_events_of_the_last_week_only(job):  # noqa: F811
    ins = ("INSERT INTO billing_events (event_id, event_type, payload, processing_status, received_at) "
           "VALUES (:i, :t, '{}', :s, now() - make_interval(days => :d)) RETURNING 1")
    for i, (t, s, d) in enumerate([("subscription.updated", "conflict", 1), ("donation.disputed", "failed", 2),
                                   ("subscription.activated", "orphaned", 6), ("subscription.updated", "processed", 1),
                                   ("subscription.updated", "stale", 1), ("subscription.updated", "orphaned", 30)]):
        await job.q(ins, i=f"evt_{i:026d}", t=t, s=s, d=d)
    assert await billing_sync._events_attention() == 3


async def test_a_rejected_webhook_is_counted_by_reason(env):  # noqa: F811
    before = aeiv_webhook.REJECTED.labels("signature")._value.get()
    s0 = datetime.now(timezone.utc)
    ev = env.sim.event("subscription.activated", env.sim.snapshot(await env.org(), start=s0, end=s0 + timedelta(days=30)))
    raw, h = env.sim.sign(ev)
    h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    assert (await env.client.post(URL, content=raw, headers=h)).status_code == 401
    assert aeiv_webhook.REJECTED.labels("signature")._value.get() == before + 1
    assert aeiv_webhook.REJECTED.labels("unavailable")._value.get() >= 0


async def test_misconfigured_event_secrets_are_counted_as_unavailable(env, monkeypatch):  # noqa: F811
    from app.config import settings
    monkeypatch.setattr(settings, "aeiv_event_secrets", "")
    before = aeiv_webhook.REJECTED.labels("unavailable")._value.get()
    ev = env.sim.event("donation.paid", {"donation_id": "x", "organization_ref": "y", "version": 1, "status": "paid"})
    raw, h = env.sim.sign(ev)
    assert (await env.client.post(URL, content=raw, headers=h)).status_code == 503
    assert aeiv_webhook.REJECTED.labels("unavailable")._value.get() == before + 1
