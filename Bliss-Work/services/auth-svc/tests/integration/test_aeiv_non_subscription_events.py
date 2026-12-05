"""BlissWork has NO donation feature. auth-svc's side of that, against a REAL Postgres at the RLS-scoped role.

An AEIV event that is not a subscription event (including a legacy `donation.*` event) is stored (never discarded), marked
for a person (or `stale` for a donation event), and NEVER applied, forwarded or used to look up, settle or update anything.
auth-svc carries no donation client, setting or route; the old hosted-donation endpoints are gone (404).
"""
from __future__ import annotations

import importlib.util
import json
import uuid
from datetime import datetime, timedelta, timezone

import pytest

from app.config import settings
from app.jobs import billing_sync
from tests.integration.test_aeiv_billing import _grant_comp, _principal, as_user, env  # noqa: F401  (shared fixtures)
from tests.integration.test_billing_sync_job import job  # noqa: F401

pytestmark = pytest.mark.integration
D = timedelta
DONATION_SHAPED = {"donation_id": str(uuid.uuid4()), "razorpay_order_id": "order_TESTORDER0000001",
                   "razorpay_payment_id": "pay_TESTPAYMENT00001", "status": "paid", "amount_minor": 2500, "currency": "USD"}


async def _status(e, event_id: str) -> str:
    return (await e.q("SELECT processing_status AS s FROM billing_events WHERE event_id=:i", i=event_id))[0]["s"]


def test_auth_svc_has_no_donation_relay_code_or_settings():
    for gone in ("app.billing.billing_svc_client", "app.billing.donation_hints", "app.billing.donation", "app.routes.billing_donation"):
        assert importlib.util.find_spec(gone) is None, gone
    for name in ("donations_enabled", "donation_reconcile_min_age_minutes", "donation_reconcile_batch"):
        assert not hasattr(settings, name), name


@pytest.mark.parametrize("etype,expected", [
    ("donation.paid", "stale"), ("donation.refunded", "stale"), ("donation.disputed", "stale"),
    ("payment.captured", "conflict"), ("synthetic.payment.captured", "conflict"), ("unrelated.ping", "conflict"),
])
async def test_a_signed_non_subscription_event_is_kept_and_never_applied(env, etype, expected):  # noqa: F811
    oid = await env.org()
    ev = env.sim.event(etype, {**DONATION_SHAPED, "organization_ref": oid})
    r = await env.post(ev)
    assert r.status_code == 200 and r.json() == {"received": True}  # AEIV is never told to retry or park it
    assert await _status(env, ev["id"]) == expected
    row = (await env.q("SELECT payload, error FROM billing_events WHERE event_id=:i", i=ev["id"]))[0]
    assert row["payload"]["data"]["donation_id"] == DONATION_SHAPED["donation_id"], "kept in full, for a person"
    assert row["error"]


async def test_such_an_event_never_touches_subscription_state_or_a_complimentary_grant(env):  # noqa: F811
    oid = await env.org()
    gid = await _grant_comp(env, oid)
    before = await env.sub(oid)
    grant_before = (await env.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0]
    notes = lambda: env.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='billing.notice'")  # noqa: E731
    notes_before = (await notes())[0]["n"]
    transitions = lambda: env.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o", o=oid)  # noqa: E731
    transitions_before = (await transitions())[0]["n"]
    for t in ("donation.paid", "payment.captured"):
        assert (await env.post(env.sim.event(t, {**DONATION_SHAPED, "organization_ref": oid}))).status_code == 200
    after = await env.sub(oid)
    assert after == before and after["complimentary_grant_id"] is not None
    assert (await env.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0] == grant_before
    assert (await notes())[0]["n"] == notes_before and (await transitions())[0]["n"] == transitions_before


async def test_a_duplicate_delivery_is_answered_2xx_and_stored_once(env):  # noqa: F811
    ev = env.sim.event("donation.paid", {**DONATION_SHAPED, "organization_ref": await env.org()})
    assert (await env.post(ev)).status_code == 200 and (await env.post(ev)).status_code == 200
    assert await env.n_events() == 1


async def test_a_bad_signature_on_a_donation_event_is_401_and_stores_nothing(env):  # noqa: F811
    ev = env.sim.event("donation.paid", {**DONATION_SHAPED, "organization_ref": await env.org()}, record=False)
    raw, h = env.sim.sign(ev)
    h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    assert (await env.client.post("/v1/integrations/aeiv/billing/webhook", content=raw, headers=h)).status_code == 401
    assert await env.n_events() == 0


async def test_billing_sync_neither_asks_aeiv_about_donations_nor_reports_them(job):  # noqa: F811
    oid = await job.org()
    job.sim.event("donation.paid", {**DONATION_SHAPED, "organization_ref": oid})  # present in the feed
    assert await billing_sync.run() == 0
    stats = (await job.q("SELECT stats FROM billing_sync_runs"))[0]["stats"]
    assert "donations" not in stats and "donation_events_attention" not in stats and "inspected" in stats
    assert not any("donation" in c for c in job.sim.pull_calls), "AEIV is never asked about a donation"
    assert stats["events_attention"] == 0  # a retired donation event is `stale`, not something a person must chase


# ── the retired donation endpoints are gone ────────────────────────────────────────────────────────────────

async def test_the_removed_donation_endpoints_are_gone_and_mint_nothing(env, as_user):  # noqa: F811
    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    for body in ({"donationId": str(uuid.uuid4())}, {}):
        assert (await env.client.post("/auth/billing/donations/handover", json=body)).status_code == 404
    assert (await env.client.get("/auth/billing/donations/availability")).status_code == 404
    assert await env.q("SELECT * FROM billing_handover_tokens WHERE purpose='donation'") == []


async def test_subscription_handover_carries_no_donation_or_payment_fields(env, as_user):  # noqa: F811
    import base64

    oid = await env.org()
    as_user(await _principal(env, oid, admin=True))
    for purpose in ("checkout", "manage"):
        r = await env.client.post("/auth/billing/handover", json={"purpose": purpose})
        assert r.status_code == 200
        payload = r.json()["url"].split("session=", 1)[1].split(".")[1]
        c = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
        assert c["purpose"] == purpose and not {"donation_id", "amount_minor"} & set(c)
