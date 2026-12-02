"""BlissWork-owned donations, auth-svc's half, against a REAL Postgres at the RLS-scoped role.

AEIV owns the single Razorpay webhook and relays signed events to the one public AEIV receiver. auth-svc verifies the
signature, stores the event, and -- for an event that names Razorpay donation ids -- hands the STORED envelope to
billing-svc (`POST /internal/v1/billing/donations/events`), which re-fetches the payment from Razorpay and settles.
auth-svc decides nothing about a donation and never trusts an event's claim of success. billing-svc is a small in-memory
fake here (`FakeBillingSvc`) that speaks the real internal contract, so what is proven is auth-svc's half: what it
verifies, stores, forwards, retries and refuses. The hosted hand-over is RETIRED and is asserted to be so.

NOT AEIV's contract: AEIV's real Razorpay-routing vectors are not in this repository (see
tests/integration/test_aeiv_vector_compat.py, which runs against them the moment they are dropped in). The envelopes
used here are the documented shape {id,type,api_version,created_at,data} with BlissWork-authored synthetic content.
"""
from __future__ import annotations

import json
import time
import uuid
from datetime import datetime, timedelta, timezone
from pathlib import Path

import httpx
import pytest
import pytest_asyncio

from app import authz_publish
from app.billing import billing_svc_client, events
from app.config import settings
from app.jobs import billing_sync
from tests.aeiv_sim import EVENT_KID, EVENT_SECRET
from tests.integration.test_aeiv_billing import _grant_comp, _principal, as_user, env  # noqa: F401  (shared fixtures)
from tests.integration.test_billing_sync_job import job  # noqa: F401

pytestmark = pytest.mark.integration
URL = "/v1/integrations/aeiv/billing/webhook"
BS_TOKEN = "bs-internal-token-0123456789abcdef"
SYNTHETIC = json.loads((Path(__file__).resolve().parents[1] / "fixtures" / "aeiv" / "synthetic_envelopes.json").read_text())


# ── fakes ───────────────────────────────────────────────────────────────────────

class FakeBillingSvc:
    """billing-svc's internal event contract, in memory: POST /internal/v1/billing/donations/events."""

    def __init__(self) -> None:
        self.applied: list[dict] = []        # every body received (one entry per call)
        self.outcome = "processed"
        self.down = False
        self.http_status: int | None = None  # force an HTTP status instead of the outcome
        self.calls: list[str] = []

    def transport(self) -> httpx.MockTransport:
        def handler(req: httpx.Request) -> httpx.Response:
            if self.down:
                raise httpx.ConnectError("billing-svc is down")
            self.calls.append(f"{req.method} {req.url.path}")
            if req.headers.get("x-internal-token") != BS_TOKEN:
                return httpx.Response(401, json={"error": {"code": "unauthorized"}})
            if req.method == "POST" and req.url.path == "/internal/v1/billing/donations/events":
                self.applied.append(json.loads(req.content))
                if self.http_status is not None:
                    return httpx.Response(self.http_status, json={})
                return httpx.Response(200, json={"outcome": self.outcome})
            return httpx.Response(404, json={})
        return httpx.MockTransport(handler)


@pytest_asyncio.fixture
async def bsvc(job, monkeypatch):  # noqa: F811
    monkeypatch.setattr(settings, "billing_internal_base", "http://billing-svc:8010")
    monkeypatch.setattr(settings, "billing_internal_token", BS_TOKEN)
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)  # suspension flags are tested elsewhere
    fake = FakeBillingSvc()
    billing_svc_client.set_transport(fake.transport())
    job.bsvc = fake
    yield job
    billing_svc_client.set_transport(None)


def dsnap(donation_id: str, *, org: str, user: str = "user_9", status="paid", version=1, amount=2500, refunded=0,
          order="order_TESTVEC7R0000000Q", ref="pay_TESTVECTOR0002", paid_at="2027-01-15T08:00:05.000Z") -> dict:
    """A SYNTHETIC donation-shaped `data` object (BlissWork-authored). The Razorpay-looking ids are what make an
    event 'about a donation' to the receiver; the rest is padding that must never decide anything."""
    return {"donation_id": donation_id, "razorpay_order_id": order, "status": status, "amount_minor": amount,
            "currency": "USD", "amount_refunded_minor": refunded, "payment_reference": ref, "paid_at": paid_at,
            "organization_ref": org, "user_ref": user, "version": version}


async def _status(e, event_id: str) -> str:
    return (await e.q("SELECT processing_status AS s FROM billing_events WHERE event_id=:i", i=event_id))[0]["s"]


async def _row(e, event_id: str):
    return (await e.q("SELECT * FROM billing_events WHERE event_id=:i", i=event_id))[0]


async def _requeue(e) -> None:
    await e.q("UPDATE billing_events SET next_retry_at = now() - interval '1 second' WHERE processing_status='failed' RETURNING 1")


# ═══ the receiver: signature, replay, expiry ══════════════════════════════════════

async def test_a_signed_event_is_stored_then_forwarded_exactly_as_delivered(bsvc):
    oid = await bsvc.org()
    data = dsnap(str(uuid.uuid4()), org=oid)
    ev = bsvc.sim.event("synthetic.payment.captured", data)
    r = await bsvc.post(ev)
    assert r.status_code == 200 and r.json() == {"received": True}
    assert await _status(bsvc, ev["id"]) == "processed"
    # EXACT contract with billing-svc: the envelope id as delivered, the type, the data object. Nothing else.
    assert bsvc.bsvc.applied == [{"eventId": ev["id"], "eventType": "synthetic.payment.captured", "data": data}]
    stored = await _row(bsvc, ev["id"])
    assert (stored["event_type"], stored["signature_status"]) == ("synthetic.payment.captured", "verified")
    assert stored["payload"]["data"] == data, "the full envelope is kept, so nothing is lost if billing-svc is down"


async def test_the_event_id_is_the_envelopes_exactly_not_normalised(bsvc):
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org="o"))
    ev["id"] = "evt_Mixed-Case.id_01"  # whatever AEIV delivers is what is stored and forwarded
    raw, h = bsvc.sim.sign(ev)
    assert (await bsvc.client.post(URL, content=raw, headers=h)).status_code == 200
    assert bsvc.bsvc.applied[0]["eventId"] == "evt_Mixed-Case.id_01"
    assert await _status(bsvc, "evt_Mixed-Case.id_01") == "processed"


async def test_a_duplicate_delivery_is_answered_2xx_and_forwarded_once(bsvc):
    oid = await bsvc.org()
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev)).status_code == 200
    assert (await bsvc.post(ev)).status_code == 200
    assert await bsvc.n_events() == 1 and len(bsvc.bsvc.applied) == 1


async def test_replaying_the_very_same_signed_request_is_harmless(bsvc):
    """A captured request replayed byte for byte (same body, same signature, still inside the window)."""
    oid = await bsvc.org()
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    raw, h = bsvc.sim.sign(ev)
    for _ in range(3):
        assert (await bsvc.client.post(URL, content=raw, headers=h)).status_code == 200
    assert await bsvc.n_events() == 1 and len(bsvc.bsvc.applied) == 1


@pytest.mark.parametrize("case", ["bad_sig", "tampered", "wrong_key", "stale_t", "future_t", "unknown_kid", "no_sig", "no_kid"])
async def test_a_bad_signature_or_timestamp_is_401_stores_and_forwards_nothing(bsvc, case):
    oid = await bsvc.org()
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid), record=False)
    raw, h = bsvc.sim.sign(ev)
    if case == "bad_sig":
        h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    elif case == "tampered":
        raw = raw.replace(b'"amount_minor":2500', b'"amount_minor":1')
    elif case == "wrong_key":
        raw, h = bsvc.sim.sign(ev, secret="x" * 40)
    elif case == "stale_t":
        raw, h = bsvc.sim.sign(ev, t=int(time.time()) - 301)  # expired
    elif case == "future_t":
        raw, h = bsvc.sim.sign(ev, t=int(time.time()) + 301)
    elif case == "no_sig":
        del h["X-AEIV-Signature"]
    elif case == "no_kid":
        del h["X-AEIV-Key-Id"]
    else:
        h["X-AEIV-Key-Id"] = "nope"
    r = await bsvc.client.post(URL, content=raw, headers=h)
    assert r.status_code == 401 and r.json() == {"error": "unauthorized"}
    assert await bsvc.n_events() == 0 and bsvc.bsvc.applied == [] and bsvc.bsvc.calls == []


async def test_a_second_event_key_is_accepted_during_rotation(bsvc, monkeypatch):
    oid = await bsvc.org()
    monkeypatch.setattr(settings, "aeiv_event_secrets", f"{EVENT_KID}:{EVENT_SECRET},av2:{'n' * 40}")
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev, secret="n" * 40, kid="av2")).status_code == 200
    assert len(bsvc.bsvc.applied) == 1


async def test_without_event_secrets_the_receiver_is_503_so_aeiv_retries_and_nothing_is_stored(bsvc, monkeypatch):
    monkeypatch.setattr(settings, "aeiv_event_secrets", "")
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org="o"), record=False)
    r = await bsvc.post(ev)
    assert r.status_code == 503 and await bsvc.n_events() == 0 and bsvc.bsvc.applied == []


# ═══ malformed input never damages anything ═══════════════════════════════════════

async def test_signed_but_unparseable_json_is_kept_and_answered_200_never_forwarded(bsvc):
    ev = {"id": "evt_BAD01", "type": "x", "data": {}}
    raw, h = bsvc.sim.sign(ev, body="{this is not json")
    assert (await bsvc.client.post(URL, content=raw, headers=h)).status_code == 200
    assert await bsvc.n_events() == 1 and bsvc.bsvc.applied == []
    r = await _row(bsvc, "evt_BAD01")
    assert r["event_type"] == "unparseable" and r["processing_status"] == "conflict"


@pytest.mark.parametrize("body", ["[1,2,3]", '"just a string"', "{}", '{"id": ""}', "null"])
async def test_signed_bodies_that_are_not_an_event_are_acknowledged_and_store_nothing_forwardable(bsvc, body):
    raw, h = bsvc.sim.sign({"id": "", "type": "x"}, body=body)
    h["X-AEIV-Event-Id"] = ""
    assert (await bsvc.client.post(URL, content=raw, headers=h)).status_code == 200
    assert await bsvc.n_events() == 0 and bsvc.bsvc.applied == []


async def test_a_malformed_event_never_changes_an_existing_donation_event_or_the_subscription(bsvc):
    oid = await bsvc.org()
    good = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(good)).status_code == 200
    before = await _row(bsvc, good["id"])
    sub_before = await bsvc.sub(oid)
    junk = bsvc.sim.event("synthetic.payment.captured", {"payload": "x" * 300, "nested": [[[[[[[[[["order_TOODEEP00000"]]]]]]]]]]})
    assert (await bsvc.post(junk)).status_code == 200
    assert await _row(bsvc, good["id"]) == before and await bsvc.sub(oid) == sub_before
    assert len(bsvc.bsvc.applied) == 1, "a payload whose ids are buried beyond the depth bound names no donation"


# ═══ synthetic envelopes: every shape reaches billing-svc; none is decided here ═════

@pytest.mark.parametrize("envelope", SYNTHETIC["envelopes"], ids=lambda e: e["type"])
async def test_each_synthetic_envelope_shape_is_forwarded_with_its_type_and_data_untouched(bsvc, envelope):
    assert SYNTHETIC["_synthetic"] is True
    bsvc.sim.n += 1
    raw, h = bsvc.sim.sign(envelope)
    assert (await bsvc.client.post(URL, content=raw, headers=h)).status_code == 200
    assert bsvc.bsvc.applied == [{"eventId": envelope["id"], "eventType": envelope["type"], "data": envelope["data"]}]
    assert await _status(bsvc, envelope["id"]) == "processed"


@pytest.mark.parametrize("envelope", SYNTHETIC["no_hint_envelopes"], ids=lambda e: e["type"])
async def test_events_naming_no_razorpay_id_are_kept_visibly_and_never_forwarded(bsvc, envelope):
    raw, h = bsvc.sim.sign(envelope)
    assert (await bsvc.client.post(URL, content=raw, headers=h)).status_code == 200
    assert bsvc.bsvc.applied == []
    r = await _row(bsvc, envelope["id"])
    if envelope["type"].startswith("donation."):
        assert r["processing_status"] == "stale" and "retired" in r["error"]  # recorded, not applied, not alerting
    else:
        assert r["processing_status"] == "conflict" and "unsupported event type" in r["error"]  # a person should see it


async def test_a_legacy_hosted_checkout_event_that_does_carry_razorpay_ids_is_forwarded_for_independent_verification(bsvc):
    """The retired `donation.paid` name is not what decides anything: with Razorpay ids it is a hint like any other,
    and billing-svc (not auth-svc) concludes -- for an AEIV-hosted row it answers `ignored`."""
    oid = await bsvc.org()
    bsvc.bsvc.outcome = "ignored"
    ev = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev)).status_code == 200
    assert len(bsvc.bsvc.applied) == 1 and bsvc.bsvc.applied[0]["eventType"] == "donation.paid"
    r = await _row(bsvc, ev["id"])
    assert r["processing_status"] == "processed" and r["error"] == "billing-svc: ignored"


async def test_the_events_own_claim_of_success_is_never_used_here(bsvc):
    """A 'paid'/'captured' claim changes nothing in auth-svc: the inbox status comes ONLY from billing-svc's answer."""
    oid = await bsvc.org()
    bsvc.bsvc.outcome = "retry"
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid, status="captured"))
    assert (await bsvc.post(ev)).status_code == 200
    assert await _status(bsvc, ev["id"]) == "failed", "billing-svc could not verify with Razorpay: queued, not 'processed'"


# ═══ billing-svc's answer decides the inbox status; nothing is ever dropped ═══════

@pytest.mark.parametrize("outcome,status,note", [("processed", "processed", None), ("duplicate", "processed", "billing-svc: duplicate"),
                                                 ("ignored", "processed", "billing-svc: ignored")])
async def test_finished_answers_mark_the_event_done_and_it_is_never_retried(bsvc, outcome, status, note):
    oid = await bsvc.org()
    bsvc.bsvc.outcome = outcome
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev)).status_code == 200
    r = await _row(bsvc, ev["id"])
    assert (r["processing_status"], r["error"]) == (status, note)
    assert await events.process_pending() == 0 and len(bsvc.bsvc.applied) == 1


@pytest.mark.parametrize("make_unavailable", [
    lambda f: setattr(f, "down", True),
    lambda f: setattr(f, "http_status", 503),
    lambda f: setattr(f, "http_status", 500),
    lambda f: setattr(f, "http_status", 502),
    lambda f: setattr(f, "http_status", 429),
    lambda f: setattr(f, "http_status", 401),   # a wrong/rotated internal token is configuration, not an answer
    lambda f: setattr(f, "http_status", 404),   # rolling deploy: auth-svc is ahead of billing-svc
    lambda f: setattr(f, "outcome", "retry"),   # billing-svc could not reach Razorpay
    lambda f: setattr(f, "outcome", "something-new"),  # version skew: do not guess
])
async def test_when_billing_svc_cannot_conclude_the_event_stays_queued_and_is_retried_to_completion(bsvc, make_unavailable):
    oid = await bsvc.org()
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    make_unavailable(bsvc.bsvc)
    r = await bsvc.post(ev)
    assert r.status_code == 200, "AEIV is answered 2xx once the event is durably stored, whatever billing-svc is doing"
    assert await bsvc.n_events() == 1 and await _status(bsvc, ev["id"]) in ("received", "failed")
    row = await _row(bsvc, ev["id"])
    assert row["processing_status"] == "failed" and row["retry_count"] == 1 and row["next_retry_at"] is not None

    bsvc.bsvc.down, bsvc.bsvc.http_status, bsvc.bsvc.outcome = False, None, "processed"  # billing-svc recovers
    assert await events.process_pending() == 0, "back-off is respected: not retried before next_retry_at"
    await _requeue(bsvc)
    assert await events.process_pending() == 1
    assert await _status(bsvc, ev["id"]) == "processed"
    assert bsvc.bsvc.applied[-1]["eventId"] == ev["id"]
    assert await events.process_pending() == 0, "a processed event is never retried"


async def test_the_receiver_answers_200_when_billing_svc_hangs_longer_than_the_processing_budget(bsvc, monkeypatch):
    import asyncio

    from app.routes import aeiv_webhook

    monkeypatch.setattr(aeiv_webhook, "_PROCESS_BUDGET_SECONDS", 0.05)

    async def slow(*a, **k):
        await asyncio.sleep(1)
        return {"outcome": "processed"}

    monkeypatch.setattr(billing_svc_client, "forward_donation_event", slow)
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org="o"))
    r = await bsvc.post(ev)
    assert r.status_code == 200 and await _status(bsvc, ev["id"]) == "received", "stored; the worker finishes it"


async def test_without_billing_svc_configured_the_event_is_kept_queued(bsvc, monkeypatch):
    monkeypatch.setattr(settings, "billing_internal_base", "")
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org="o"))
    assert (await bsvc.post(ev)).status_code == 200
    assert await _status(bsvc, ev["id"]) == "failed" and bsvc.bsvc.calls == []


@pytest.mark.parametrize("code", [400, 413, 422])
async def test_a_permanent_refusal_of_the_payload_is_parked_for_a_person_not_looped(bsvc, code):
    oid = await bsvc.org()
    bsvc.bsvc.http_status = code
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev)).status_code == 200
    r = await _row(bsvc, ev["id"])
    assert r["processing_status"] == "conflict" and str(code) in r["error"]
    assert await events.process_pending() == 0


# ═══ subscriptions are untouched ═════════════════════════════════════════════════

async def test_a_donation_event_never_touches_subscription_state_or_a_complimentary_grant(bsvc):
    oid = await bsvc.org()
    gid = await _grant_comp(bsvc, oid)
    before = await bsvc.sub(oid)
    grant_before = (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0]
    notes_before = (await bsvc.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='billing.notice'"))[0]["n"]
    transitions_before = (await bsvc.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o", o=oid))[0]["n"]
    for t in ("synthetic.payment.captured", "synthetic.dispute.created"):
        ev = bsvc.sim.event(t, dsnap(str(uuid.uuid4()), org=oid))
        assert (await bsvc.post(ev)).status_code == 200
        assert await _status(bsvc, ev["id"]) == "processed"
    after = await bsvc.sub(oid)
    assert after == before and after["complimentary_grant_id"] is not None
    assert (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0] == grant_before
    assert (await bsvc.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='billing.notice'"))[0]["n"] == notes_before
    assert (await bsvc.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o", o=oid))[0]["n"] == transitions_before


async def test_subscription_events_still_take_their_original_path_and_never_reach_billing_svc(bsvc):
    """REGRESSION: subscription.* events are applied exactly as before, even if their data happened to hold ids that
    look like Razorpay's (a payment reference such as pay_...)."""
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    activated = bsvc.sim.event("subscription.activated", bsvc.sim.snapshot(oid, qty=12, start=s0, end=s0 + timedelta(days=30))
                               | {"payment": {"reference": "pay_SubscriptionRef01"}})
    don = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    renewed = bsvc.sim.event("subscription.renewed", bsvc.sim.snapshot(oid, version=2, qty=12, start=s0, end=s0 + timedelta(days=60)))
    for ev in (activated, don, renewed):
        assert (await bsvc.post(ev)).status_code == 200
    s = await bsvc.sub(oid)
    assert s["subscription_status"] == "ACTIVE" and s["member_limit"] == 12 and s["last_event_version"] == 2
    assert s["last_payment_reference"] == "pay_SubscriptionRef01"
    assert [a["eventType"] for a in bsvc.bsvc.applied] == ["synthetic.payment.captured"]


async def test_a_donation_event_for_an_organisation_named_by_a_non_uuid_is_still_stored_and_forwarded(bsvc):
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org="org_123"))
    assert (await bsvc.post(ev)).status_code == 200
    assert await _status(bsvc, ev["id"]) == "processed" and len(bsvc.bsvc.applied) == 1


# ═══ the hosted hand-over is retired ═════════════════════════════════════════════

async def test_the_hosted_handover_is_gone_and_mints_nothing(bsvc, as_user):
    oid = await bsvc.org()
    as_user(await _principal(bsvc, oid, admin=True))
    for body in ({"donationId": str(uuid.uuid4())}, {}):
        r = await bsvc.client.post("/auth/billing/donations/handover", json=body)
        assert r.status_code == 410
        assert r.json()["error"]["code"] == "DONATION_HANDOVER_RETIRED" and "aeiv" not in r.text.lower()
    assert await bsvc.q("SELECT * FROM billing_handover_tokens WHERE purpose='donation'") == []
    assert bsvc.bsvc.calls == [], "no call to billing-svc, no AEIV URL, no token"


async def test_the_handover_stays_gone_even_with_every_old_setting_present(bsvc, as_user, monkeypatch):
    oid = await bsvc.org()
    as_user(await _principal(bsvc, oid, admin=True))
    monkeypatch.setattr(settings, "donations_enabled", True)
    assert settings.aeiv_api_secrets and settings.billing_internal_base  # everything the old flow needed is configured
    assert (await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": str(uuid.uuid4())})).status_code == 410


async def test_availability_is_always_false_and_deprecated_so_an_old_client_never_offers_a_hosted_flow(bsvc, as_user, monkeypatch):
    oid = await bsvc.org()
    as_user(await _principal(bsvc, oid, admin=False))
    expected = {"available": False, "deprecated": True, "configUrl": "/api/v1/billing/donations/config"}
    assert (await bsvc.client.get("/auth/billing/donations/availability")).json() == expected
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    assert (await bsvc.client.get("/auth/billing/donations/availability")).json() == expected


async def test_checkout_and_manage_handover_for_subscriptions_still_work_unchanged(bsvc, as_user):
    import base64

    oid = await bsvc.org()
    as_user(await _principal(bsvc, oid, admin=True))
    for purpose in ("checkout", "manage"):
        r = await bsvc.client.post("/auth/billing/handover", json={"purpose": purpose})
        assert r.status_code == 200
        payload = r.json()["url"].split("session=", 1)[1].split(".")[1]
        c = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
        assert c["purpose"] == purpose and not {"donation_id", "amount_minor"} & set(c)


# ═══ billing-sync: no donation pull; retry and attention still work ═══════════════

async def test_billing_sync_no_longer_asks_aeiv_about_donations_and_reports_it(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    bsvc.sim.donations[did] = dsnap(did, org=oid)
    assert await billing_sync.run() == 0
    stats = (await bsvc.q("SELECT stats FROM billing_sync_runs"))[0]["stats"]
    assert stats["donations"] == "retired_moved_to_billing_svc" and "inspected" in stats
    assert not any("/donations" in c for c in bsvc.sim.pull_calls), "AEIV is never asked about a donation"
    assert bsvc.bsvc.calls == []


async def test_billing_sync_retries_an_event_billing_svc_could_not_conclude_and_reports_events_needing_a_person(bsvc):
    oid = await bsvc.org()
    bsvc.bsvc.outcome = "retry"
    ev = bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    stuck = bsvc.sim.event("synthetic.unrelated.ping", {"organization_ref": oid, "hello": "x"})  # no hints -> conflict
    await bsvc.post(ev)
    await bsvc.post(stuck)
    bsvc.bsvc.outcome = "processed"
    await _requeue(bsvc)
    assert await billing_sync.run() == 0
    assert await _status(bsvc, ev["id"]) == "processed"
    stats = (await bsvc.q("SELECT stats FROM billing_sync_runs"))[0]["stats"]
    assert stats["retried"] >= 1 and stats["donation_events_attention"] == 1
    assert [a["eventId"] for a in bsvc.bsvc.applied].count(ev["id"]) == 2
    assert await _status(bsvc, stuck["id"]) == "conflict"


async def test_a_missed_event_is_recovered_from_the_shared_events_feed_and_forwarded_once(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    paid = bsvc.sim.event("synthetic.payment.captured", dsnap(did, org=oid))
    refund = bsvc.sim.event("synthetic.refund.processed", dsnap(did, org=oid, status="refunded", version=2, refunded=2500) | {"refund_id": "rfnd_SYNTHrefund01"})
    assert (await bsvc.post(paid)).status_code == 200            # delivered
    assert await billing_sync.run() == 0                         # `refund` was missed: the feed finds it
    assert [a["eventId"] for a in bsvc.bsvc.applied] == [paid["id"], refund["id"]]
    assert await _status(bsvc, refund["id"]) == "processed"
    n = len(bsvc.bsvc.applied)
    assert await billing_sync.run() == 0 and len(bsvc.bsvc.applied) == n, "replaying the feed is idempotent"


async def test_the_complimentary_grant_survives_a_full_sync_pass_unchanged(bsvc):
    oid = await bsvc.org()
    gid = await _grant_comp(bsvc, oid)
    before = (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0]
    sub_before = await bsvc.sub(oid)
    bsvc.sim.event("synthetic.payment.captured", dsnap(str(uuid.uuid4()), org=oid))
    assert await billing_sync.run() == 0
    assert (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0] == before
    after = await bsvc.sub(oid)
    assert (after["complimentary_grant_id"], after["member_limit"], after["subscription_status"]) == \
        (sub_before["complimentary_grant_id"], sub_before["member_limit"], sub_before["subscription_status"])
