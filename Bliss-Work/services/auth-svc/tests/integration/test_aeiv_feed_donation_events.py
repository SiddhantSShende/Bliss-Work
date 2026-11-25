"""`donation.disputed` / `donation.refunded` through the events-feed PULL, and subscription events beside them.

auth-svc stores each pulled event once and hands a donation snapshot to billing-svc, which applies it by
version (`snap.version <= stored` -> `stale`). The fake billing-svc below applies the same rule, so these tests
see what the ORDER of delivery does to the donation's final state. billing-svc's own rule has its own tests
(services/billing-svc/tests/integration/test_donation_events.py).
"""
from __future__ import annotations

import json
import uuid
from datetime import datetime, timedelta, timezone

import httpx
import pytest

from app.billing import billing_svc_client, reconcile
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_aeiv_feed_recovery import checkpoints
from tests.integration.test_billing_sync_job import job  # noqa: F401
from tests.integration.test_donation_flow import BS_TOKEN, _status, bsvc, dsnap  # noqa: F401

pytestmark = pytest.mark.integration
D = timedelta


class VersionedBillingSvc:
    """billing-svc's /apply: highest version wins, an older or repeated one is `stale`."""

    def __init__(self) -> None:
        self.state: dict[str, dict] = {}     # donation_id -> {"version", "status", "refunded"}
        self.calls: list[tuple[str, int, str]] = []   # (event type, version, outcome)

    def transport(self) -> httpx.MockTransport:
        def handler(req: httpx.Request) -> httpx.Response:
            if req.headers.get("x-internal-token") != BS_TOKEN:
                return httpx.Response(401, json={"error": {"code": "unauthorized"}})
            body = json.loads(req.content)
            data = body["data"]
            cur = self.state.get(data["donation_id"])
            if cur and data["version"] <= cur["version"]:
                outcome = "stale"
            else:
                self.state[data["donation_id"]] = {"version": data["version"], "status": data["status"],
                                                   "refunded": data["amount_refunded_minor"]}
                outcome = "applied"
            self.calls.append((body.get("eventType", ""), data["version"], outcome))
            return httpx.Response(200, json={"outcome": outcome})
        return httpx.MockTransport(handler)


@pytest.fixture
def vsvc(bsvc):  # noqa: F811
    v = VersionedBillingSvc()
    billing_svc_client.set_transport(v.transport())   # `bsvc` resets it to None at teardown
    return v


def chain(bsvc, oid: str, *specs):
    """Issue donation events for ONE donation: specs = (event type, status, version, refunded)."""
    did = str(uuid.uuid4())
    return did, [bsvc.sim.event(t, dsnap(did, org=oid, status=st, version=v, refunded=r)) for t, st, v, r in specs]


PAID = ("donation.paid", "paid", 1, 0)
PART = ("donation.partially_refunded", "partially_refunded", 2, 500)
DISP = ("donation.disputed", "disputed", 3, 500)
REFD = ("donation.refunded", "refunded", 4, 2500)


async def test_a_dispute_that_only_the_pull_feed_delivers_is_applied(bsvc, vsvc):
    oid = await bsvc.org()
    did, (paid, disp) = chain(bsvc, oid, PAID, DISP)
    assert (await bsvc.post(paid)).status_code == 200            # the dispute webhook was missed
    res = await reconcile.pull_feed()
    assert res.applied == 1 and await _status(bsvc, disp["id"]) == "processed"
    assert vsvc.calls == [("donation.paid", 1, "applied"), ("donation.disputed", 3, "applied")]
    assert vsvc.state[did]["status"] == "disputed" and (await checkpoints(bsvc))[-1] == disp["id"]


async def test_a_dispute_delivered_by_webhook_and_then_pulled_is_applied_once(bsvc, vsvc):
    oid = await bsvc.org()
    did, (paid, disp) = chain(bsvc, oid, PAID, DISP)
    for ev in (paid, disp):
        assert (await bsvc.post(ev)).status_code == 200
    n = len(vsvc.calls)
    res = await reconcile.pull_feed()
    assert res.applied == 0 and len(vsvc.calls) == n == 2, "the pull saw both again: stored once, applied once"
    assert (await checkpoints(bsvc))[-1] == disp["id"], "the pull's own checkpoint still advanced"
    assert vsvc.state[did]["status"] == "disputed"


async def test_a_duplicate_dispute_event_is_harmless(bsvc, vsvc):
    oid = await bsvc.org()
    did, (paid, disp) = chain(bsvc, oid, PAID, DISP)
    assert (await bsvc.post(paid)).status_code == 200
    assert (await bsvc.post(disp)).status_code == 200
    assert (await bsvc.post(disp)).status_code == 200            # AEIV redelivers
    bsvc.sim.feed_forced = httpx.Response(200, json={"events": [disp, disp], "next_cursor": disp["id"], "has_more": False})
    await reconcile.pull_feed()                                  # and the feed serves it twice in one page
    bsvc.sim.feed_forced = None
    await reconcile.pull_feed()                                  # then the real feed (nothing new)
    assert [c for c in vsvc.calls if c[0] == "donation.disputed"] == [("donation.disputed", 3, "applied")]
    rows = await bsvc.q("SELECT count(*) AS n FROM billing_events WHERE event_id=:i", i=disp["id"])
    assert rows[0]["n"] == 1


async def test_a_dispute_after_a_paid_event_in_the_same_feed_page_is_applied_in_order(bsvc, vsvc):
    oid = await bsvc.org()
    did, evs = chain(bsvc, oid, PAID, PART, DISP, REFD)
    res = await reconcile.pull_feed()
    assert res.applied == 4 and [c[1:] for c in vsvc.calls] == [(1, "applied"), (2, "applied"), (3, "applied"), (4, "applied")]
    assert vsvc.state[did] == {"version": 4, "status": "refunded", "refunded": 2500}
    assert [await _status(bsvc, e["id"]) for e in evs] == ["processed"] * 4


async def test_an_older_version_arriving_late_through_the_feed_is_ignored_and_recorded_stale(bsvc, vsvc):
    oid = await bsvc.org()
    did, (paid, disp, refd) = chain(bsvc, oid, PAID, DISP, REFD)
    bsvc.sim.hidden.add(disp["id"])                              # the dispute commits at AEIV after the refund was served
    await reconcile.pull_feed()
    assert vsvc.state[did]["version"] == 4
    bsvc.sim.commit(disp["id"])
    res = await reconcile.pull_feed()                            # the replay finds it (id order) ...
    assert res.late == 1 and await _status(bsvc, disp["id"]) == "stale"
    assert vsvc.state[did] == {"version": 4, "status": "refunded", "refunded": 2500}, "the refund stands, never rolled back"
    assert ("donation.disputed", 3, "stale") in vsvc.calls


async def test_the_same_snapshot_version_repeated_is_stale_not_reapplied(bsvc, vsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    a = bsvc.sim.event("donation.disputed", dsnap(did, org=oid, status="disputed", version=3, refunded=500))
    b = bsvc.sim.event("donation.disputed", dsnap(did, org=oid, status="disputed", version=3, refunded=500))  # another event id, same version
    await reconcile.pull_feed()
    assert [(c[1], c[2]) for c in vsvc.calls] == [(3, "applied"), (3, "stale")]
    assert [await _status(bsvc, a["id"]), await _status(bsvc, b["id"])] == ["processed", "stale"]


async def test_subscription_events_beside_donation_disputes_are_unaffected(bsvc, vsvc):
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    sub = bsvc.sim.event("subscription.activated", bsvc.sim.snapshot(oid, version=1, qty=12, start=s0, end=s0 + D(days=30)))
    did, (paid, disp) = chain(bsvc, oid, PAID, DISP)
    sub2 = bsvc.sim.event("subscription.updated", bsvc.sim.snapshot(oid, version=2, qty=25, start=s0, end=s0 + D(days=30)))
    res = await reconcile.pull_feed()
    assert res.applied == 4
    assert (await bsvc.sub(oid))["member_limit"] == 25 and (await bsvc.sub(oid))["last_event_version"] == 2
    assert [await _status(bsvc, e["id"]) for e in (sub, sub2)] == ["processed", "processed"]
    assert [c[0] for c in vsvc.calls] == ["donation.paid", "donation.disputed"], "billing-svc never saw a subscription event"
    assert vsvc.state[did]["status"] == "disputed"
