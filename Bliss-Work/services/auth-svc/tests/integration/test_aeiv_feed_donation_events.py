"""Events about BlissWork donations through the events-feed PULL (a missed webhook), beside subscription events.

auth-svc stores each pulled event once and, if it names Razorpay donation ids, forwards the stored envelope to billing-svc
exactly once (the inbox deduplicates by event id). What billing-svc then concludes (it re-fetches from Razorpay, so the
ORDER in which events arrive can never roll a donation back) is billing-svc's own tested rule. The event names below
are BlissWork-authored synthetic ones, not AEIV's contract.
"""
from __future__ import annotations

import uuid
from datetime import datetime, timedelta, timezone

import httpx
import pytest

from app.billing import reconcile
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_aeiv_feed_recovery import checkpoints
from tests.integration.test_billing_sync_job import job  # noqa: F401
from tests.integration.test_donation_flow import _status, bsvc, dsnap  # noqa: F401

pytestmark = pytest.mark.integration
D = timedelta

PAID, REFUND, DISPUTE, REFUNDED = ("synthetic.payment.captured", "synthetic.refund.processed",
                                   "synthetic.dispute.created", "synthetic.refund.processed")


def chain(bsvc, oid: str, *types: str):
    did = str(uuid.uuid4())
    return did, [bsvc.sim.event(t, dsnap(did, org=oid, version=i + 1)) for i, t in enumerate(types)]


def forwarded(bsvc) -> list[tuple[str, str]]:
    return [(a["eventType"], a["eventId"]) for a in bsvc.bsvc.applied]


async def test_a_dispute_that_only_the_pull_feed_delivers_is_forwarded(bsvc):
    oid = await bsvc.org()
    did, (paid, disp) = chain(bsvc, oid, PAID, DISPUTE)
    assert (await bsvc.post(paid)).status_code == 200            # the dispute webhook was missed
    res = await reconcile.pull_feed()
    assert res.applied == 1 and await _status(bsvc, disp["id"]) == "processed"
    assert forwarded(bsvc) == [(PAID, paid["id"]), (DISPUTE, disp["id"])]
    assert (await checkpoints(bsvc))[-1] == disp["id"]
    assert [a["data"]["donation_id"] for a in bsvc.bsvc.applied] == [did, did]


async def test_an_event_delivered_by_webhook_and_then_pulled_is_forwarded_once(bsvc):
    oid = await bsvc.org()
    _, (paid, disp) = chain(bsvc, oid, PAID, DISPUTE)
    for ev in (paid, disp):
        assert (await bsvc.post(ev)).status_code == 200
    res = await reconcile.pull_feed()
    assert res.applied == 0 and len(bsvc.bsvc.applied) == 2, "the pull saw both again: stored once, forwarded once"
    assert (await checkpoints(bsvc))[-1] == disp["id"], "the pull's own checkpoint still advanced"


async def test_a_duplicate_event_is_harmless_whether_redelivered_or_served_twice_by_the_feed(bsvc):
    oid = await bsvc.org()
    _, (paid, disp) = chain(bsvc, oid, PAID, DISPUTE)
    for ev in (paid, disp, disp):
        assert (await bsvc.post(ev)).status_code == 200            # AEIV redelivers
    bsvc.sim.feed_forced = httpx.Response(200, json={"events": [disp, disp], "next_cursor": disp["id"], "has_more": False})
    await reconcile.pull_feed()                                  # the feed serves it twice in one page
    bsvc.sim.feed_forced = None
    await reconcile.pull_feed()
    assert [e for e in forwarded(bsvc) if e[0] == DISPUTE] == [(DISPUTE, disp["id"])]
    rows = await bsvc.q("SELECT count(*) AS n FROM billing_events WHERE event_id=:i", i=disp["id"])
    assert rows[0]["n"] == 1


async def test_events_in_one_feed_page_are_forwarded_in_feed_order(bsvc):
    oid = await bsvc.org()
    _, evs = chain(bsvc, oid, PAID, REFUND, DISPUTE, REFUNDED)
    res = await reconcile.pull_feed()
    assert res.applied == 4 and [e[1] for e in forwarded(bsvc)] == [e["id"] for e in evs]
    assert [await _status(bsvc, e["id"]) for e in evs] == ["processed"] * 4


async def test_an_event_committed_late_is_found_by_the_replay_and_forwarded_once(bsvc):
    oid = await bsvc.org()
    _, (paid, disp, refd) = chain(bsvc, oid, PAID, DISPUTE, REFUNDED)
    bsvc.sim.hidden.add(disp["id"])                              # the dispute commits at AEIV after the refund was served
    await reconcile.pull_feed()
    assert [e[1] for e in forwarded(bsvc)] == [paid["id"], refd["id"]]
    bsvc.sim.commit(disp["id"])
    res = await reconcile.pull_feed()
    assert res.late == 1 and await _status(bsvc, disp["id"]) == "processed"
    assert sorted(e[1] for e in forwarded(bsvc)) == sorted([paid["id"], disp["id"], refd["id"]])
    await reconcile.pull_feed()
    assert len(forwarded(bsvc)) == 3, "once found, never forwarded again"


async def test_billing_svc_down_during_a_pull_keeps_the_pulled_event_for_retry(bsvc):
    oid = await bsvc.org()
    _, (paid,) = chain(bsvc, oid, PAID)
    bsvc.bsvc.down = True
    await reconcile.pull_feed()
    assert await _status(bsvc, paid["id"]) == "failed", "stored and queued, never lost"
    assert (await checkpoints(bsvc))[-1] == paid["id"], "the feed checkpoint is about reading, not about applying"
    bsvc.bsvc.down = False
    await bsvc.q("UPDATE billing_events SET next_retry_at = now() - interval '1 second' WHERE processing_status='failed' RETURNING 1")
    from app.billing import events

    assert await events.process_pending() == 1 and await _status(bsvc, paid["id"]) == "processed"


async def test_subscription_events_beside_donation_events_are_unaffected(bsvc):
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    sub = bsvc.sim.event("subscription.activated", bsvc.sim.snapshot(oid, version=1, qty=12, start=s0, end=s0 + D(days=30)))
    _, (paid, disp) = chain(bsvc, oid, PAID, DISPUTE)
    sub2 = bsvc.sim.event("subscription.updated", bsvc.sim.snapshot(oid, version=2, qty=25, start=s0, end=s0 + D(days=30)))
    res = await reconcile.pull_feed()
    assert res.applied == 4
    assert (await bsvc.sub(oid))["member_limit"] == 25 and (await bsvc.sub(oid))["last_event_version"] == 2
    assert [await _status(bsvc, e["id"]) for e in (sub, sub2)] == ["processed", "processed"]
    assert [e[0] for e in forwarded(bsvc)] == [PAID, DISPUTE], "billing-svc never saw a subscription event"
