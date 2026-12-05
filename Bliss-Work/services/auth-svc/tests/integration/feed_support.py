"""Shared helpers for the AEIV events-feed tests (recovery / replay).

The feed tests need a cheap, repeatable "an event arrives, is stored and is applied exactly once" vehicle. It is a
signed `subscription.updated` event for an organisation BlissWork does not have: such an event is stored, finished as
`orphaned` and is idempotent, which is exactly what the feed mechanics (cursors, replay, late commits, crashes,
retries) have to preserve. `bsvc.bsvc.applied` records, per event id, every time the inbox settled one; `down=True`
makes the inbox fail every apply, as an outage of the apply path would.
"""
from __future__ import annotations

import uuid

import pytest_asyncio

from app import authz_publish
from app.billing import events
from tests.integration.test_billing_sync_job import job  # noqa: F401  (shared fixture)

VEHICLE_DONE = events.ORPHANED  # the terminal status the vehicle events end in


class _Applied:
    def __init__(self) -> None:
        self.applied: list[dict] = []
        self.down = False


@pytest_asyncio.fixture
async def bsvc(job, monkeypatch):  # noqa: F811
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)  # suspension flags are tested elsewhere
    rec = _Applied()
    real = events._apply

    async def wrapped(conn, event_id, now):
        if rec.down:
            raise RuntimeError("simulated outage of the apply path")
        out = await real(conn, event_id, now)
        if out.status == VEHICLE_DONE:
            rec.applied.append({"eventId": event_id})
        return out

    monkeypatch.setattr(events, "_apply", wrapped)
    job.bsvc = rec
    yield job


def vehicle(e, *, version: int = 1, **_ignored):
    """A subscription-shaped event for an organisation that does not exist (see module docstring)."""
    org = str(uuid.uuid4())
    return e.sim.event("subscription.updated", {
        "organization_ref": org, "aeiv_customer_id": "cus_V", "aeiv_subscription_id": f"sub_{uuid.uuid4().hex[:10]}",
        "status": "active", "grants_access": True, "plan_type": "monthly", "quantity": 1, "version": version})


async def _status(e, event_id: str) -> str:
    return (await e.q("SELECT processing_status AS s FROM billing_events WHERE event_id=:i", i=event_id))[0]["s"]
