"""AEIV-hosted donations ("Design 1") in auth-svc, against a REAL Postgres at the RLS-scoped role.

auth-svc owns: the hand-over token, the one public AEIV webhook (+ its durable inbox), the AEIV pull
client and the billing-sync job. billing-svc owns the donation rows; here it is a small in-memory fake
that speaks the real internal contract (`FakeBillingSvc`), so what is proven is auth-svc's half: what it
signs, what it stores, what it forwards, what it retries and what it refuses. billing-svc's half (applying
by version) is proven in its own suite, and `test_billing_sync_job.py` / `test_aeiv_billing.py` /
`test_complimentary.py` remain the subscription regression.

AEIV is the in-repo simulator (tests/aeiv_sim.py), written from the contract text. The donation
test-vectors file the AEIV contract cites (`test-vectors.json`) is NOT in this repository, so no test here
claims to reproduce AEIV's donation vectors: the token tests check the contract's claim rules and that
the signature is the same HMAC the subscription vectors (tests/test_aeiv_signing.py) already pin.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import time
import uuid
from datetime import datetime, timezone

import httpx
import pytest
import pytest_asyncio
from sqlalchemy import text

from app import authz_publish, service
from app.billing import aeiv_client, billing_svc_client, donation, reconcile, signing
from app.config import settings
from app.jobs import billing_sync
from tests.aeiv_sim import API_KID, API_SECRET, EVENT_KID, EVENT_SECRET
from tests.integration.test_aeiv_billing import _grant_comp, _principal, as_user, env  # noqa: F401  (shared fixtures)
from tests.integration.test_billing_sync_job import job  # noqa: F401

pytestmark = pytest.mark.integration
URL = "/v1/integrations/aeiv/billing/webhook"
BS_TOKEN = "bs-internal-token-0123456789abcdef"
PAID_AT = "2027-01-15T08:00:05.000Z"


# ── fakes ───────────────────────────────────────────────────────────────────────

class FakeBillingSvc:
    """billing-svc's internal donation contract, in memory."""

    def __init__(self) -> None:
        self.donations: dict[str, dict] = {}
        self.pending: list[dict] = []
        self.applied: list[dict] = []
        self.outcome = "applied"
        self.down = False
        self.calls: list[str] = []

    def transport(self) -> httpx.MockTransport:
        def handler(req: httpx.Request) -> httpx.Response:
            if self.down:
                raise httpx.ConnectError("billing-svc is down")
            self.calls.append(f"{req.method} {req.url.path}")
            if req.headers.get("x-internal-token") != BS_TOKEN:
                return httpx.Response(401, json={"error": {"code": "unauthorized"}})
            path = req.url.path.removeprefix("/internal/v1/billing/donations")
            if req.method == "GET" and path == "/pending":
                return httpx.Response(200, json={"donations": self.pending})
            if req.method == "GET":
                rec = self.donations.get(path.lstrip("/"))
                return httpx.Response(200, json=rec) if rec else httpx.Response(404, json={})
            if req.method == "POST" and path == "/apply":
                body = json.loads(req.content)
                self.applied.append(body)
                return httpx.Response(200, json={"outcome": self.outcome})
            return httpx.Response(404, json={})
        return httpx.MockTransport(handler)


@pytest_asyncio.fixture
async def bsvc(job, monkeypatch):  # noqa: F811
    from app.routes import billing_donation

    monkeypatch.setattr(billing_donation, "engine", job.engine)
    monkeypatch.setattr(settings, "billing_internal_base", "http://billing-svc:8010")
    monkeypatch.setattr(settings, "billing_internal_token", BS_TOKEN)
    monkeypatch.setattr(authz_publish.publisher, "_redis", None)  # suspension flags are tested elsewhere
    fake = FakeBillingSvc()
    billing_svc_client.set_transport(fake.transport())
    job.bsvc = fake
    yield job
    billing_svc_client.set_transport(None)


def dsnap(donation_id: str, *, org: str, user: str = "user_9", status="paid", version=1, amount=2500, refunded=0,
          order="ord_01J8Z3TESTVEC7R0000000000Q", ref="pay_TESTVECTOR0002", paid_at=PAID_AT) -> dict:
    return {"donation_id": donation_id, "aeiv_order_id": order, "status": status, "amount_minor": amount, "currency": "USD",
            "amount_refunded_minor": refunded, "payment_reference": ref, "paid_at": paid_at,
            "organization_ref": org, "user_ref": user, "version": version}


def record(donation_id: str, p, *, amount=2500, status="pending", provider="aeiv") -> dict:
    return {"id": donation_id, "orgId": p.org_id, "userId": p.user_id, "provider": provider, "status": status,
            "amountMinor": amount, "currency": "USD"}


def claims_of(url: str) -> tuple[dict, str]:
    token = url.split("session=", 1)[1]
    payload = token.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4))), token


# ═══ the token ════════════════════════════════════════════════════════════════════

def _claims(**over) -> dict:
    base = dict(donation_id=str(uuid.uuid4()), amount_minor=2500, org_id="org_123", org_name="Acme Ltd", admin_user_id="user_9",
                admin_email="admin@acme.test", jti="a" * 32, now=1800000000, app_url="https://app.example.test")
    return donation.build_claims(**{**base, **over})


def test_claims_carry_exactly_the_contracts_fields():
    c = _claims()
    assert c["purpose"] == "donation" and c["currency"] == "USD" and c["amount_minor"] == 2500
    assert {"org_id", "org_name", "admin_user_id", "admin_email", "jti", "iat", "exp", "donation_id"} <= set(c)
    assert c["exp"] - c["iat"] == 600 <= 900
    assert c["return_url"] == "https://app.example.test/app/settings?donation=return"


@pytest.mark.parametrize("amount", [99, 0, -5, 100_000_001, 25.5, "2500", True, None])
def test_an_amount_outside_the_contract_cannot_be_signed(amount):
    with pytest.raises(donation.InvalidDonationClaims):
        _claims(amount_minor=amount)


@pytest.mark.parametrize("amount", [100, 2500, 100_000_000])
def test_the_contracts_amount_bounds_are_inclusive(amount):
    assert _claims(amount_minor=amount)["amount_minor"] == amount


@pytest.mark.parametrize("over", [{"donation_id": "not-a-uuid"}, {"org_id": "bad org!"}, {"org_id": "x" * 65}, {"org_name": "  "},
                                  {"admin_user_id": ""}, {"admin_user_id": "u" * 65}, {"admin_email": ""}, {"jti": "short"}, {"jti": "j" * 65}])
def test_identity_claims_outside_the_contract_are_refused(over):
    with pytest.raises(donation.InvalidDonationClaims):
        _claims(**over)


def test_the_return_url_is_only_ever_https_and_built_by_us():
    assert "return_url" not in _claims(app_url="")
    assert "return_url" not in _claims(app_url="http://app.example.test")  # AEIV would ignore it anyway
    assert _claims(app_url="https://app.example.test/")["return_url"] == "https://app.example.test/app/settings?donation=return"


def test_an_org_name_longer_than_the_contract_allows_is_truncated_not_rejected():
    assert len(_claims(org_name="N" * 500)["org_name"]) == 200


def test_the_donation_token_is_the_same_signed_format_as_every_other_handover_token():
    c = _claims()
    token = signing.mint_handover_token(c, API_KID, API_SECRET)
    version, payload, sig = token.split(".")
    assert version == "v1"
    expected = base64.urlsafe_b64encode(hmac.new(API_SECRET.encode(), f"aeiv-session-v1.{payload}".encode(), hashlib.sha256).digest()).rstrip(b"=").decode()
    assert sig == expected
    decoded = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
    assert decoded["v"] == 1 and decoded["kid"] == API_KID and decoded["purpose"] == "donation"


# ═══ the hand-over route ══════════════════════════════════════════════════════════

async def test_a_member_gets_a_signed_url_to_the_hosted_donation_page_and_the_token_is_audited(bsvc, as_user):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p, amount=2550)
    r = await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["url"].startswith("https://aeivinternational.com/billing/blisswork/donate?session=v1.")
    assert body["origin"] == "https://aeivinternational.com" and body["expiresIn"] == 600
    c, token = claims_of(body["url"])
    assert c["purpose"] == "donation" and c["donation_id"] == did and c["amount_minor"] == 2550 and c["currency"] == "USD"
    assert c["org_id"] == oid and c["admin_user_id"] == p.user_id and c["admin_email"] == "admin@acme.test" and c["kid"] == API_KID
    assert c["exp"] - c["iat"] == 600 and c["return_url"] == "https://app.example.test/app/settings?donation=return"
    assert token == signing.mint_handover_token({k: v for k, v in c.items() if k not in ("v", "kid")}, API_KID, API_SECRET)
    rows = await bsvc.q("SELECT purpose, org_id::text AS o, admin_id::text AS a, donation_id::text AS d, jti FROM billing_handover_tokens")
    assert [(x["purpose"], x["o"], x["a"], x["d"], x["jti"]) for x in rows] == [("donation", oid, p.user_id, did, c["jti"])]


async def test_the_signed_amount_comes_from_billing_svc_never_from_the_browser(bsvc, as_user):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p, amount=500)
    r = await bsvc.client.post("/auth/billing/donations/handover",
                               json={"donationId": did, "amountMinor": 100_000_000, "amount_minor": 999999, "currency": "EUR", "orgId": str(uuid.uuid4())})
    assert r.status_code == 200
    c, _ = claims_of(r.json()["url"])
    assert c["amount_minor"] == 500 and c["currency"] == "USD" and c["org_id"] == oid


async def test_a_fresh_token_for_the_same_donation_is_allowed_and_each_has_its_own_jti(bsvc, as_user):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p)
    jtis = []
    for _ in range(3):
        r = await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})
        assert r.status_code == 200
        jtis.append(claims_of(r.json()["url"])[0]["jti"])
    assert len(set(jtis)) == 3
    assert (await bsvc.q("SELECT count(DISTINCT donation_id) AS n FROM billing_handover_tokens"))[0]["n"] == 1


@pytest.mark.parametrize("case", ["other_user", "other_org", "unknown"])
async def test_someone_elses_or_unknown_donation_is_a_404_and_no_token_is_minted(bsvc, as_user, case):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    rec = record(did, p)
    if case == "other_user":
        rec["userId"] = str(uuid.uuid4())
    elif case == "other_org":
        rec["orgId"] = str(uuid.uuid4())
    if case != "unknown":
        bsvc.bsvc.donations[did] = rec
    r = await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})
    assert r.status_code == 404
    assert (await bsvc.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


@pytest.mark.parametrize("over", [{"status": "completed"}, {"status": "refunded"}, {"status": "disputed"}, {"provider": "razorpay"}])
async def test_only_a_pending_aeiv_donation_can_be_paid(bsvc, as_user, over):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p) | over
    r = await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})
    assert r.status_code == 409 and "DONATION_NOT_PAYABLE" in r.text
    assert (await bsvc.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


async def test_a_suspended_or_removed_user_gets_no_token(bsvc, as_user):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p)
    await bsvc.q("UPDATE users SET status='suspended' WHERE id=:u RETURNING 1", u=p.user_id)
    r = await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})
    assert r.status_code == 403
    assert (await bsvc.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


async def test_a_malformed_donation_id_is_rejected_before_anything_else(bsvc, as_user):
    oid = await bsvc.org()
    as_user(await _principal(bsvc, oid, admin=False))
    r = await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": "1' OR '1'='1"})
    assert r.status_code == 422 and bsvc.bsvc.calls == []


async def test_donations_answer_503_not_configured_without_aeiv_secrets_or_billing_svc(bsvc, as_user, monkeypatch):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p)
    for attr, value in (("aeiv_api_secrets", ""), ("billing_internal_base", "")):
        monkeypatch.setattr(settings, attr, value)
        r = await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})
        assert r.status_code == 503 and "BILLING_NOT_CONFIGURED" in r.text
        monkeypatch.setattr(settings, "aeiv_api_secrets", f"{API_KID}:{API_SECRET}")
        monkeypatch.setattr(settings, "billing_internal_base", "http://billing-svc:8010")
    assert (await bsvc.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


async def test_disabling_new_donations_keeps_webhooks_reconciliation_and_subscriptions_live(bsvc, as_user, monkeypatch):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=True)
    as_user(p)
    monkeypatch.setattr(settings, "donations_enabled", False)

    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p)
    assert (await bsvc.client.get("/auth/billing/donations/availability")).json() == {"available": False}
    assert (await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})).status_code == 503
    assert (await bsvc.client.post("/auth/billing/handover", json={"purpose": "checkout"})).status_code == 200
    assert (await bsvc.q("SELECT count(*) AS n FROM billing_handover_tokens WHERE purpose='donation'"))[0]["n"] == 0

    paid = bsvc.sim.event("donation.paid", dsnap(did, org=oid))
    partial = bsvc.sim.event("donation.partially_refunded",
                             dsnap(did, org=oid, status="partially_refunded", version=2, refunded=500))
    disputed = bsvc.sim.event("donation.disputed",
                              dsnap(did, org=oid, status="disputed", version=3, refunded=500))
    assert (await bsvc.post(paid)).status_code == 200
    bsvc.bsvc.pending = [_pending(str(uuid.uuid4()), oid)]
    pending_id = bsvc.bsvc.pending[0]["id"]
    bsvc.sim.donations[pending_id] = dsnap(pending_id, org=oid)

    assert await billing_sync.run() == 0
    handled = [(a.get("eventType"), a["trigger"]) for a in bsvc.bsvc.applied]
    assert handled == [
        ("donation.paid", "event"),
        ("donation.partially_refunded", "event"),
        ("donation.disputed", "event"),
        (None, "pull"),
    ]
    assert await _status(bsvc, partial["id"]) == "processed"
    assert await _status(bsvc, disputed["id"]) == "processed"


async def test_billing_svc_being_down_is_a_502_not_a_token(bsvc, as_user):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p)
    bsvc.bsvc.down = True
    assert (await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})).status_code == 502
    assert (await bsvc.q("SELECT count(*) AS n FROM billing_handover_tokens"))[0]["n"] == 0


async def test_handover_requests_are_rate_limited_per_user(bsvc, as_user):
    oid = await bsvc.org()
    p = await _principal(bsvc, oid, admin=False)
    as_user(p)
    did = str(uuid.uuid4())
    bsvc.bsvc.donations[did] = record(did, p)
    codes = [(await bsvc.client.post("/auth/billing/donations/handover", json={"donationId": did})).status_code for _ in range(12)]
    assert codes[:10] == [200] * 10 and set(codes[10:]) == {429}


async def test_the_availability_endpoint_reports_whether_donations_are_wired_and_status_is_untouched(bsvc, as_user, monkeypatch):
    oid = await bsvc.org()
    as_user(await _principal(bsvc, oid, admin=False))
    assert (await bsvc.client.get("/auth/billing/donations/availability")).json() == {"available": True}
    assert "donationsAvailable" not in (await bsvc.client.get("/auth/billing/status")).json()
    monkeypatch.setattr(settings, "billing_internal_base", "")
    assert (await bsvc.client.get("/auth/billing/donations/availability")).json() == {"available": False}


async def test_checkout_and_manage_handover_still_carry_no_donation_claims(bsvc, as_user):
    oid = await bsvc.org()
    as_user(await _principal(bsvc, oid, admin=True))
    for purpose in ("checkout", "manage"):
        r = await bsvc.client.post("/auth/billing/handover", json={"purpose": purpose})
        assert r.status_code == 200
        c, _ = claims_of(r.json()["url"])
        assert c["purpose"] == purpose and not {"donation_id", "amount_minor", "currency"} & set(c)
    assert {x["purpose"] for x in await bsvc.q("SELECT purpose FROM billing_handover_tokens")} == {"checkout", "manage"}


async def test_the_database_ties_a_donation_id_to_the_donation_purpose_only(bsvc):
    from sqlalchemy.exc import IntegrityError

    oid = await bsvc.org()
    uid = str(uuid.uuid4())
    async with bsvc.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("INSERT INTO users (id, org_id, username, password_hash) VALUES (:i,:o,:u,'x')"), {"i": uid, "o": oid, "u": f"u-{uid[:8]}"})
    for purpose, did in (("checkout", str(uuid.uuid4())), ("donation", None), ("bogus", None)):
        with pytest.raises(IntegrityError):
            async with bsvc.engine.begin() as c:
                await service.set_bypass_rls(c)
                await c.execute(text("INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose, donation_id) "
                                     "VALUES (:j, :o, :a, :p, CAST(:d AS uuid))"), {"j": uuid.uuid4().hex, "o": oid, "a": uid, "p": purpose, "d": did})


# ═══ the webhook: signed events → inbox → billing-svc ═════════════════════════════

async def _status(e, event_id: str) -> str:
    return (await e.q("SELECT processing_status AS s FROM billing_events WHERE event_id=:i", i=event_id))[0]["s"]


async def test_a_signed_donation_event_is_stored_then_forwarded_unchanged_to_billing_svc(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    data = dsnap(did, org=oid)
    ev = bsvc.sim.event("donation.paid", data)
    r = await bsvc.post(ev)
    assert r.status_code == 200 and r.json() == {"received": True}
    assert await _status(bsvc, ev["id"]) == "processed"
    assert bsvc.bsvc.applied == [{"trigger": "event", "data": data, "eventId": ev["id"], "eventType": "donation.paid"}]
    stored = (await bsvc.q("SELECT event_type, version, organization_ref, signature_status FROM billing_events"))[0]
    assert (stored["event_type"], stored["version"], stored["organization_ref"], stored["signature_status"]) == ("donation.paid", 1, oid, "verified")


async def test_a_duplicate_delivery_is_answered_2xx_and_forwarded_once(bsvc):
    oid = await bsvc.org()
    ev = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev)).status_code == 200
    assert (await bsvc.post(ev)).status_code == 200
    assert await bsvc.n_events() == 1 and len(bsvc.bsvc.applied) == 1


@pytest.mark.parametrize("case", ["bad_sig", "tampered", "wrong_key", "stale_t", "future_t", "unknown_kid"])
async def test_a_donation_event_with_a_bad_signature_or_timestamp_is_401_stores_and_forwards_nothing(bsvc, case):
    oid = await bsvc.org()
    ev = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid), record=False)
    raw, h = bsvc.sim.sign(ev)
    if case == "bad_sig":
        h["X-AEIV-Signature"] = h["X-AEIV-Signature"][:-4] + "0000"
    elif case == "tampered":
        raw = raw.replace(b'"amount_minor":2500', b'"amount_minor":1')
    elif case == "wrong_key":
        raw, h = bsvc.sim.sign(ev, secret="x" * 40)
    elif case == "stale_t":
        raw, h = bsvc.sim.sign(ev, t=int(time.time()) - 301)
    elif case == "future_t":
        raw, h = bsvc.sim.sign(ev, t=int(time.time()) + 301)
    else:
        h["X-AEIV-Key-Id"] = "nope"
    r = await bsvc.client.post(URL, content=raw, headers=h)
    assert r.status_code == 401 and r.json() == {"error": "unauthorized"}
    assert await bsvc.n_events() == 0 and bsvc.bsvc.applied == [] and bsvc.bsvc.calls == []


async def test_a_second_event_key_is_accepted_during_rotation_and_the_signature_may_carry_both(bsvc, monkeypatch):
    oid = await bsvc.org()
    monkeypatch.setattr(settings, "aeiv_event_secrets", f"{EVENT_KID}:{EVENT_SECRET},av2:{'n' * 40}")
    ev = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev, secret="n" * 40, kid="av2")).status_code == 200
    ev2 = bsvc.sim.event("donation.refunded", dsnap(ev["data"]["donation_id"], org=oid, status="refunded", version=2, refunded=2500))
    assert (await bsvc.post(ev2)).status_code == 200
    assert len(bsvc.bsvc.applied) == 2


async def test_with_billing_svc_down_the_event_is_still_stored_and_acknowledged_then_retried_to_completion(bsvc):
    oid = await bsvc.org()
    data = dsnap(str(uuid.uuid4()), org=oid)
    ev = bsvc.sim.event("donation.paid", data)
    bsvc.bsvc.down = True
    r = await bsvc.post(ev)
    assert r.status_code == 200, "AEIV is answered 2xx once the event is durably stored, whatever billing-svc is doing"
    assert await bsvc.n_events() == 1 and await _status(bsvc, ev["id"]) in ("received", "failed")
    assert bsvc.bsvc.applied == []
    bsvc.bsvc.down = False
    await bsvc.q("UPDATE billing_events SET next_retry_at = now() - interval '1 second' WHERE processing_status='failed' RETURNING 1")
    from app.billing import events

    assert await events.process_pending() == 1
    assert await _status(bsvc, ev["id"]) == "processed"
    assert [a["data"] for a in bsvc.bsvc.applied] == [data]
    assert await events.process_pending() == 0, "a processed event is never retried"


@pytest.mark.parametrize("outcome,expected", [("applied", "processed"), ("unchanged", "processed"), ("stale", "stale"),
                                              ("orphaned", "orphaned"), ("mismatch", "conflict"), ("invalid", "conflict")])
async def test_billing_svcs_answer_decides_the_inbox_status(bsvc, outcome, expected):
    oid = await bsvc.org()
    bsvc.bsvc.outcome = outcome
    ev = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev)).status_code == 200
    assert await _status(bsvc, ev["id"]) == expected


async def test_an_unknown_billing_svc_answer_is_retried_not_guessed(bsvc):
    oid = await bsvc.org()
    bsvc.bsvc.outcome = "something-new"
    ev = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid))
    assert (await bsvc.post(ev)).status_code == 200
    assert await _status(bsvc, ev["id"]) == "failed"


@pytest.mark.parametrize("etype", ["donation.failed", "donation.unknown", "donation."])
async def test_only_the_four_contract_event_types_are_applied(bsvc, etype):
    oid = await bsvc.org()
    ev = bsvc.sim.event(etype, dsnap(str(uuid.uuid4()), org=oid, status="failed"))
    assert (await bsvc.post(ev)).status_code == 200
    assert await _status(bsvc, ev["id"]) == "conflict" and bsvc.bsvc.applied == []


async def test_each_of_the_four_event_types_is_forwarded(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    chain = [("donation.paid", dsnap(did, org=oid)),
             ("donation.partially_refunded", dsnap(did, org=oid, status="partially_refunded", version=2, refunded=500)),
             ("donation.disputed", dsnap(did, org=oid, status="disputed", version=3, refunded=500)),
             ("donation.refunded", dsnap(did, org=oid, status="refunded", version=4, refunded=2500))]
    for etype, data in chain:
        assert (await bsvc.post(bsvc.sim.event(etype, data))).status_code == 200
    assert [(a["eventType"], a["data"]["version"]) for a in bsvc.bsvc.applied] == [(t, d["version"]) for t, d in chain]


async def test_a_donation_event_never_touches_subscription_state_or_a_complimentary_grant(bsvc):
    """The RNR-style scenario: an organisation on a live complimentary grant receives donation events."""
    oid = await bsvc.org()
    gid = await _grant_comp(bsvc, oid)
    before = await bsvc.sub(oid)
    grant_before = (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0]
    notes_before = (await bsvc.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='billing.notice'"))[0]["n"]
    transitions_before = (await bsvc.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o", o=oid))[0]["n"]
    for ev in (bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid)),
               bsvc.sim.event("donation.disputed", dsnap(str(uuid.uuid4()), org=oid, status="disputed"))):
        assert (await bsvc.post(ev)).status_code == 200
        assert await _status(bsvc, ev["id"]) == "processed"
    after = await bsvc.sub(oid)
    assert after == before and after["complimentary_grant_id"] is not None
    assert (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0] == grant_before
    assert (await bsvc.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='billing.notice'"))[0]["n"] == notes_before
    assert (await bsvc.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o", o=oid))[0]["n"] == transitions_before


async def test_donation_events_interleaved_with_subscription_events_change_nothing_about_either(bsvc):
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    from datetime import timedelta

    activated = bsvc.sim.event("subscription.activated", bsvc.sim.snapshot(oid, qty=12, start=s0, end=s0 + timedelta(days=30)))
    don = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid))
    renewed = bsvc.sim.event("subscription.renewed", bsvc.sim.snapshot(oid, version=2, qty=12, start=s0, end=s0 + timedelta(days=60)))
    for ev in (activated, don, renewed):
        assert (await bsvc.post(ev)).status_code == 200
    s = await bsvc.sub(oid)
    assert s["subscription_status"] == "ACTIVE" and s["member_limit"] == 12 and s["last_event_version"] == 2
    assert len(bsvc.bsvc.applied) == 1 and bsvc.bsvc.applied[0]["eventType"] == "donation.paid"


async def test_a_donation_event_for_an_organisation_AEIV_names_by_a_non_uuid_is_still_stored_and_forwarded(bsvc):
    """Donation events carry billing-svc's organisation id; the inbox must not depend on it being a live org."""
    ev = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org="org_123"))
    assert (await bsvc.post(ev)).status_code == 200
    assert await _status(bsvc, ev["id"]) == "processed" and len(bsvc.bsvc.applied) == 1


# ═══ the pull client ══════════════════════════════════════════════════════════════

async def test_the_pull_request_is_signed_over_method_path_and_empty_body_and_returns_the_snapshot(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    bsvc.sim.donations[did] = dsnap(did, org=oid)
    snap = await aeiv_client.get_donation(did)
    assert snap["status"] == "paid" and snap["version"] == 1
    assert bsvc.sim.pull_calls == [f"GET /billing/api/integrations/blisswork/donations/{did}"]
    assert bsvc.sim.bad_signature_seen == 0, "the simulator verifies the HMAC over the exact method, path and sha256('')"


async def test_an_unknown_donation_is_none_not_an_error(bsvc):
    assert await aeiv_client.get_donation(str(uuid.uuid4())) is None


@pytest.mark.parametrize("status", [401, 429, 500, 503])
async def test_an_unavailable_or_refusing_api_raises_and_is_never_read_as_a_payment_state(bsvc, status):
    did = str(uuid.uuid4())
    bsvc.sim.donation_errors[did] = status
    with pytest.raises(aeiv_client.AeivError) as exc:
        await aeiv_client.get_donation(did)
    assert exc.value.status == status


async def test_a_bad_donation_id_never_reaches_the_network(bsvc):
    with pytest.raises(aeiv_client.AeivError) as exc:
        await aeiv_client.get_donation("../subscriptions/x")
    assert exc.value.status == 400 and bsvc.sim.pull_calls == []


async def test_a_response_that_is_not_a_donation_snapshot_is_an_error(bsvc, monkeypatch):
    async def fake_call(*a, **k):
        return {"object": "subscription", "donation": None}

    monkeypatch.setattr(aeiv_client, "_call", fake_call)
    with pytest.raises(aeiv_client.AeivError) as exc:
        await aeiv_client.get_donation(str(uuid.uuid4()))
    assert exc.value.status == 502


# ═══ reconciliation (billing-sync) ═════════════════════════════════════════════════

def _pending(did: str, org: str = "o") -> dict:
    return {"id": did, "orgId": org, "createdAt": "2027-01-15T07:00:00+00:00"}


async def test_billing_sync_asks_aeiv_about_pending_donations_and_applies_the_snapshot_as_a_pull(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    bsvc.sim.donations[did] = dsnap(did, org=oid)
    bsvc.bsvc.pending = [_pending(did, oid)]
    assert await billing_sync.run() == 0
    assert [a["trigger"] for a in bsvc.bsvc.applied] == ["pull"] and bsvc.bsvc.applied[0]["data"]["donation_id"] == did
    stats = (await bsvc.q("SELECT stats, status FROM billing_sync_runs"))[0]
    assert stats["status"] == "ok" and stats["stats"]["donations"]["checked"] == 1 and stats["stats"]["donations"]["applied"] == 1
    assert "GET /billing/api/integrations/blisswork/donations/" + did in bsvc.sim.pull_calls[-1]


async def test_a_donation_aeiv_has_not_seen_or_that_is_still_unpaid_is_left_pending_and_never_applied(bsvc):
    oid = await bsvc.org()
    unseen, unpaid = str(uuid.uuid4()), str(uuid.uuid4())
    bsvc.sim.donations[unpaid] = dsnap(unpaid, org=oid, status="pending", version=0, ref=None, paid_at=None)
    bsvc.bsvc.pending = [_pending(unseen, oid), _pending(unpaid, oid)]
    assert await billing_sync.run() == 0
    assert bsvc.bsvc.applied == []
    d = (await bsvc.q("SELECT stats FROM billing_sync_runs"))[0]["stats"]["donations"]
    assert (d["not_started"], d["still_pending"], d["applied"], d["errors"]) == (1, 1, 0, 0)


@pytest.mark.parametrize("status", [401, 429, 503])
async def test_an_aeiv_outage_ends_the_donation_pass_without_marking_anything_paid_and_turns_the_run_red(bsvc, status):
    oid = await bsvc.org()
    ids = [str(uuid.uuid4()) for _ in range(3)]
    for i in ids:
        bsvc.sim.donations[i] = dsnap(i, org=oid)
    bsvc.sim.donation_errors["*"] = status
    bsvc.bsvc.pending = [_pending(i, oid) for i in ids]
    assert await billing_sync.run() == 1
    donation_calls = [c for c in bsvc.sim.pull_calls if "/donations/" in c]
    assert bsvc.bsvc.applied == [] and len(donation_calls) == 1, "it stops at the first failure instead of hammering AEIV"
    run = (await bsvc.q("SELECT status, stats FROM billing_sync_runs"))[0]
    assert run["status"] == "degraded" and run["stats"]["donations"]["stopped"] == "aeiv"


async def test_one_bad_donation_does_not_block_the_others_or_the_lifecycle_tick(bsvc):
    oid = await bsvc.org()
    bad, good = str(uuid.uuid4()), str(uuid.uuid4())
    bsvc.sim.donation_errors[bad] = 400
    bsvc.sim.donations[good] = dsnap(good, org=oid)
    bsvc.bsvc.pending = [_pending(bad, oid), _pending(good, oid)]
    assert await billing_sync.run() == 1  # the 400 is a failure worth looking at
    assert [a["data"]["donation_id"] for a in bsvc.bsvc.applied] == [good]
    run = (await bsvc.q("SELECT status, stats FROM billing_sync_runs"))[0]
    assert run["stats"]["donations"]["errors"] == 1 and "inspected" in run["stats"], "the lifecycle tick still ran"


async def test_a_mismatched_snapshot_is_reported_and_left_for_a_person(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    bsvc.sim.donations[did] = dsnap(did, org=oid)
    bsvc.bsvc.pending = [_pending(did, oid)]
    bsvc.bsvc.outcome = "mismatch"
    assert await billing_sync.run() == 1
    assert (await bsvc.q("SELECT stats FROM billing_sync_runs"))[0]["stats"]["donations"]["unapplied"] == 1


async def test_billing_svc_down_during_reconciliation_does_not_stop_the_subscription_tick(bsvc):
    bsvc.bsvc.down = True
    assert await billing_sync.run() == 1
    run = (await bsvc.q("SELECT status, stats FROM billing_sync_runs"))[0]
    assert run["status"] == "degraded" and run["stats"]["donations"]["stopped"] == "billing_svc" and "inspected" in run["stats"]


async def test_without_billing_svc_configured_donations_are_reported_not_failed(bsvc, monkeypatch):
    monkeypatch.setattr(settings, "billing_internal_base", "")
    assert await billing_sync.run() == 0
    assert (await bsvc.q("SELECT stats FROM billing_sync_runs"))[0]["stats"]["donations"] == "billing_svc_not_configured"


async def test_the_run_reports_donation_events_that_need_a_person(bsvc):
    oid = await bsvc.org()
    bsvc.bsvc.outcome = "mismatch"
    await bsvc.post(bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid)))
    bsvc.bsvc.outcome = "applied"
    assert await billing_sync.run() == 0
    assert (await bsvc.q("SELECT stats FROM billing_sync_runs"))[0]["stats"]["donation_events_attention"] == 1


async def test_a_missed_donation_event_is_recovered_from_the_shared_events_feed(bsvc):
    oid = await bsvc.org()
    did = str(uuid.uuid4())
    paid = bsvc.sim.event("donation.paid", dsnap(did, org=oid))                       # delivered
    refund = bsvc.sim.event("donation.refunded", dsnap(did, org=oid, status="refunded", version=2, refunded=2500))  # missed
    assert (await bsvc.post(paid)).status_code == 200
    assert await billing_sync.run() == 0
    assert [(a["eventType"], a["data"]["version"], a["trigger"]) for a in bsvc.bsvc.applied] == \
        [("donation.paid", 1, "event"), ("donation.refunded", 2, "event")]
    assert await _status(bsvc, refund["id"]) == "processed"
    applied = len(bsvc.bsvc.applied)
    assert await billing_sync.run() == 0 and len(bsvc.bsvc.applied) == applied, "replaying the feed is idempotent"


async def test_the_events_cursor_is_never_a_synthetic_snapshot_id(bsvc):
    """pull_snapshot stores `snap_*` rows, which sort after every `evt_*`. If one became the cursor, AEIV would
    not know it and a later event could never be replayed."""
    oid = await bsvc.org()
    s0 = datetime.now(timezone.utc)
    from datetime import timedelta

    bsvc.sim.snapshot(oid, start=s0, end=s0 + timedelta(days=30))
    snap = bsvc.sim.snapshot(oid, version=1, start=s0, end=s0 + timedelta(days=30))
    bsvc.sim.subs[oid] = snap
    await reconcile.pull_snapshot(oid)  # stores snap_sub_A_1
    assert (await bsvc.q("SELECT count(*) AS n FROM billing_events WHERE event_id LIKE 'snap\\_%'"))[0]["n"] == 1
    late = bsvc.sim.event("donation.paid", dsnap(str(uuid.uuid4()), org=oid))        # never delivered by webhook
    assert await reconcile.pull_events() >= 1
    assert await _status(bsvc, late["id"]) == "processed", "the missed event was found despite the snapshot row"


async def test_the_complimentary_grant_survives_a_full_donation_reconciliation_pass_unchanged(bsvc):
    oid = await bsvc.org()
    gid = await _grant_comp(bsvc, oid)
    before = (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0]
    sub_before = await bsvc.sub(oid)
    did = str(uuid.uuid4())
    bsvc.sim.donations[did] = dsnap(did, org=oid)
    bsvc.bsvc.pending = [_pending(did, oid)]
    assert await billing_sync.run() == 0
    assert (await bsvc.q("SELECT * FROM complimentary_grants WHERE id=CAST(:g AS uuid)", g=gid))[0] == before
    after = await bsvc.sub(oid)
    assert (after["complimentary_grant_id"], after["member_limit"], after["subscription_status"]) == \
        (sub_before["complimentary_grant_id"], sub_before["member_limit"], sub_before["subscription_status"])
