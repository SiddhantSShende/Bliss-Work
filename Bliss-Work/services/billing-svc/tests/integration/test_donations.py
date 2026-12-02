"""BlissWork-owned donations: creating the pending record (provider razorpay_usd), history, isolation, the guards,
the config the UI reads, and that the earlier rows (direct-Razorpay 'razorpay', AEIV-hosted 'aeiv') are untouched.

Creating a donation only writes a `pending` row; it never calls Razorpay. Payment lifecycle is in
test_donation_payments.py, provider events in test_donation_provider_events.py, the retired AEIV-hosted
snapshot ingestion in test_donation_events.py. Postgres is real.
"""
from __future__ import annotations

import asyncio
import hashlib
import hmac
import json
import uuid

import httpx
import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
OTHER_ORG = "22222222-2222-2222-2222-222222222222"
MEMBER = "33333333-3333-3333-3333-333333333333"
OTHER_MEMBER = "44444444-4444-4444-4444-444444444444"


@pytest.fixture(autouse=True)
def _donations_configured(monkeypatch):
    """Test-mode Razorpay API credentials (never real, never a webhook secret: that belongs to AEIV)."""
    from app.config import settings

    monkeypatch.setattr(settings, "razorpay_enabled", True)
    monkeypatch.setattr(settings, "razorpay_key_id", "rzp_test_unit")
    monkeypatch.setattr(settings, "razorpay_key_secret", "unit-key-secret")
    monkeypatch.setattr(settings, "donations_enabled", True)


def _as(user_id: str = MEMBER, org_id: str = ORG, roles: list[str] | None = None) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(
        user_id=user_id, org_id=org_id, roles=roles or ["member"], username="member",
    )
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


async def _scalar(sql: str, **params):
    from app.db import get_engine

    async with get_engine().connect() as conn:
        return (await conn.execute(text(sql), params)).scalar_one()


async def _sql_exec(sql: str, **params):
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(text(sql), params)


async def _donate(client, amount="5.00", key="k1", **extra):
    return await client.post("/api/v1/billing/donations", json={"amountUsd": amount, **extra}, headers={"Idempotency-Key": key})


@pytest.mark.asyncio
@pytest.mark.parametrize("amount", [0, -1, 0.99, 1.001, 1_000_000.01, "abc", None])
async def test_invalid_amounts_are_rejected_before_anything_is_stored(db_app, amount):
    async with _as() as client:
        response = await client.post("/api/v1/billing/donations", json={"amountUsd": amount})
    assert response.status_code == 422
    assert await _scalar("SELECT count(*) FROM support_donations") == 0


@pytest.mark.asyncio
async def test_an_amount_above_the_configured_limit_is_a_clear_422_naming_the_limit_not_a_gateway_error(db_app, monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "donation_max_usd", 5000)
    async with _as() as client:
        over = await _donate(client, "5000.01", key="over")
        exact = await _donate(client, "5000.00", key="exact")
        limits = await client.get("/api/v1/billing/donations/limits")
    assert over.status_code == 422 and "5000" in over.json()["error"]["message"]
    assert "provider" not in over.json()["error"]["message"].lower() and "unavailable" not in over.json()["error"]["message"].lower()
    assert exact.status_code == 201
    assert limits.json() == {"currency": "USD", "minUsd": 1, "maxUsd": 5000}
    assert await _scalar("SELECT count(*) FROM support_donations") == 1


@pytest.mark.asyncio
async def test_a_member_can_create_a_pending_usd_donation_in_integer_cents(db_app):
    async with _as() as client:
        response = await _donate(client, "25.50")
    assert response.status_code == 201
    body = response.json()
    assert body["status"] == "pending" and body["currency"] == "USD" and body["provider"] == "razorpay_usd"
    assert body["amountMinor"] == 2550 and body["amountUsd"] == "25.50" and body["amountRefundedMinor"] == 0
    # Nothing that belongs to a payment gateway is ever returned or stored for a donation.
    assert not {"gatewayOrderId", "razorpayKeyId", "gatewayEnabled", "donorEmail", "donorName"} & set(body)
    row = await _scalar("SELECT row_to_json(d) FROM support_donations d")
    assert row["payment_provider"] == "razorpay_usd" and row["amount_minor"] == 2550
    assert row["gateway_order_id"] is None and row["aeiv_order_id"] is None  # no order until checkout
    assert str(row["org_id"]) == ORG and str(row["user_id"]) == MEMBER


@pytest.mark.asyncio
async def test_the_client_cannot_claim_a_status_or_extra_fields(db_app):
    """There is no field a caller can send to mark a donation paid or to carry donor details: unknown
    fields are ignored and the status can only come from Razorpay's own answer."""
    async with _as() as client:
        donation = (await _donate(client, "5", status="completed", aeivVersion=9, donorEmail="x@y.z",
                                  amountRefundedMinor=500, paymentProvider="razorpay")).json()
    assert donation["status"] == "pending" and donation["amountRefundedMinor"] == 0 and donation["provider"] == "razorpay_usd"
    assert await _scalar("SELECT aeiv_version FROM support_donations") == 0


@pytest.mark.asyncio
async def test_there_is_no_confirm_route_a_browser_callback_cannot_settle_a_donation(db_app):
    async with _as() as client:
        donation = (await _donate(client, "5")).json()
        response = await client.post(f"/api/v1/billing/donations/{donation['id']}/confirm",
                                     json={"razorpayOrderId": "o", "razorpayPaymentId": "p", "razorpaySignature": "s"})
        fetched = (await client.get(f"/api/v1/billing/donations/{donation['id']}")).json()
    assert response.status_code in (404, 405)
    assert fetched["status"] == "pending"


@pytest.mark.asyncio
async def test_the_same_idempotency_key_returns_the_same_donation(db_app):
    async with _as() as client:
        first = (await _donate(client, "5", key="same")).json()
        again = (await _donate(client, "5", key="same")).json()
    assert first["id"] == again["id"]
    assert await _scalar("SELECT count(*) FROM support_donations") == 1


@pytest.mark.asyncio
async def test_disabling_new_donations_preserves_existing_history_and_settlement(db_app, monkeypatch):
    from app.config import settings

    async with _as() as client:
        existing = (await _donate(client, "5", key="existing")).json()
        monkeypatch.setattr(settings, "donations_enabled", False)
        refused = await _donate(client, "7", key="new")
        retry = await _donate(client, "5", key="existing")

    assert refused.status_code == 503
    assert retry.status_code == 201 and retry.json()["id"] == existing["id"]
    assert await _scalar("SELECT count(*) FROM support_donations") == 1
    async with _as() as client:
        history = await client.get("/api/v1/billing/donations")
        cfg = (await client.get("/api/v1/billing/donations/config")).json()
    assert history.status_code == 200 and history.json()[0]["id"] == existing["id"]
    assert cfg["enabled"] is False and cfg["reason"] == "disabled" and cfg["razorpayKeyId"] is None


@pytest.mark.asyncio
async def test_reusing_a_key_for_a_different_amount_is_a_409_not_a_silent_reuse(db_app):
    async with _as() as client:
        await _donate(client, "5", key="same")
        response = await _donate(client, "6", key="same")
    assert response.status_code == 409
    assert await _scalar("SELECT amount_usd FROM support_donations") == 5


@pytest.mark.asyncio
async def test_concurrent_requests_with_one_key_create_one_donation(db_app):
    async with _as() as client:
        responses = await asyncio.gather(*[_donate(client, "5", key="race") for _ in range(8)])
    assert {r.status_code for r in responses} == {201}
    assert len({r.json()["id"] for r in responses}) == 1
    assert await _scalar("SELECT count(*) FROM support_donations") == 1


@pytest.mark.asyncio
async def test_history_lists_only_the_callers_own_donations_newest_first_and_pages(db_app):
    ids = []
    async with _as() as client:
        for n in (1, 2, 3, 4, 5):
            ids.append((await _donate(client, str(n), key=f"h{n}")).json()["id"])
            await _sql_exec("UPDATE support_donations SET status = 'completed' WHERE id = CAST(:i AS uuid)", i=ids[-1])  # one open donation at a time
    async with _as(OTHER_MEMBER) as client:
        await _donate(client, "9", key="theirs")
    async with _as(MEMBER, OTHER_ORG) as client:
        await _donate(client, "8", key="other-org")

    async with _as() as client:
        everything = (await client.get("/api/v1/billing/donations")).json()
        assert [d["id"] for d in everything] == ids[::-1]
        first = (await client.get("/api/v1/billing/donations?limit=2")).json()
        second = (await client.get(f"/api/v1/billing/donations?limit=2&before={first[-1]['id']}")).json()
        third = (await client.get(f"/api/v1/billing/donations?limit=2&before={second[-1]['id']}")).json()
        assert [d["id"] for d in first + second + third] == ids[::-1]
        assert (await client.get(f"/api/v1/billing/donations?before={third[-1]['id']}")).json() == []

        # Someone else's id as a cursor reveals nothing and yields nothing.
        theirs = await _scalar("SELECT id FROM support_donations WHERE idempotency_key = 'theirs'")
        assert (await client.get(f"/api/v1/billing/donations?before={theirs}")).json() == []
        assert (await client.get("/api/v1/billing/donations?limit=0")).status_code == 422
        assert (await client.get("/api/v1/billing/donations?limit=51")).status_code == 422
        assert (await client.get("/api/v1/billing/donations?before=not-a-uuid")).status_code == 404


@pytest.mark.asyncio
async def test_history_is_empty_for_a_user_with_no_donations(db_app):
    async with _as() as client:
        response = await client.get("/api/v1/billing/donations")
    assert response.status_code == 200 and response.json() == []


@pytest.mark.asyncio
async def test_history_requires_authentication(db_app):
    from app.main import app

    app.dependency_overrides.clear()
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
        assert (await client.get("/api/v1/billing/donations")).status_code == 401
        assert (await client.post("/api/v1/billing/donations", json={"amountUsd": 5})).status_code == 401


@pytest.mark.asyncio
async def test_a_donation_is_invisible_to_other_users_and_other_organizations(db_app):
    async with _as() as client:
        donation_id = (await _donate(client, "5")).json()["id"]
    for user, org in ((OTHER_MEMBER, ORG), (MEMBER, OTHER_ORG)):
        async with _as(user, org) as client:
            assert (await client.get(f"/api/v1/billing/donations/{donation_id}")).status_code == 404


@pytest.mark.asyncio
async def test_a_malformed_donation_id_is_a_404_not_a_server_error(db_app):
    async with _as() as client:
        assert (await client.get("/api/v1/billing/donations/not-a-uuid")).status_code == 404
        assert (await client.get("/api/v1/billing/donations/1' OR '1'='1")).status_code == 404


async def _razorpay_capture(order_id: str, amount: int, currency: str) -> httpx.Response:
    """A genuinely signed Razorpay `payment.captured` webhook, posted to billing-svc's own endpoint."""
    from app.main import app

    body = json.dumps({"event": "payment.captured", "payload": {"payment": {"entity": {
        "id": "pay_WEBHOOK1", "order_id": order_id, "amount": amount, "currency": currency,
    }}}}).encode()
    signature = hmac.new(b"test-webhook-secret", body, hashlib.sha256).hexdigest()
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        return await c.post("/webhooks/razorpay", content=body,
                            headers={"x-razorpay-signature": signature, "content-type": "application/json"})


@pytest.mark.asyncio
async def test_a_direct_razorpay_webhook_cannot_settle_a_blisswork_usd_donation(db_app, monkeypatch):
    """Donations are settled only by sync_donation (Razorpay's own answer): even a correctly signed direct
    capture that names the order stored on a razorpay_usd donation changes nothing."""
    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "test-webhook-secret")
    monkeypatch.setattr("app.config.settings.razorpay_direct_webhook_enabled", True)
    async with _as() as client:
        donation = (await _donate(client, "5")).json()
    await _sql_exec("UPDATE support_donations SET gateway_order_id = 'order_AEIVOWNED' WHERE id = CAST(:i AS uuid)", i=donation["id"])
    response = await _razorpay_capture("order_AEIVOWNED", 500, "USD")
    assert response.status_code == 200 and response.json()["status"] == "ignored"
    status = await _scalar("SELECT status FROM support_donations WHERE id = CAST(:i AS uuid)", i=donation["id"])
    assert status == "pending"


@pytest.mark.asyncio
async def test_a_donation_from_the_earlier_direct_flow_is_still_settled_by_its_webhook(db_app, monkeypatch):
    """Rows created before migration 0011 (payment_provider 'razorpay') keep their behaviour."""
    from app.db import get_engine

    monkeypatch.setattr("app.config.settings.razorpay_webhook_secret", "test-webhook-secret")
    monkeypatch.setattr("app.config.settings.razorpay_direct_webhook_enabled", True)
    legacy_id = str(uuid.uuid4())
    async with get_engine().begin() as conn:
        await conn.execute(text(
            "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, "
            "gateway_order_id, idempotency_key, receipt) VALUES (CAST(:id AS uuid), CAST(:org AS uuid), "
            "CAST(:user AS uuid), 5, 45000, 90, 'pending', 'order_LEGACY1', 'legacy-key', 'rcpt-legacy-1')"
        ), {"id": legacy_id, "org": ORG, "user": MEMBER})
    response = await _razorpay_capture("order_LEGACY1", 45000, "INR")
    assert response.status_code == 200 and response.json()["status"] == "completed"
    assert await _scalar("SELECT status FROM support_donations WHERE id = CAST(:i AS uuid)", i=legacy_id) == "completed"


# --- abuse guards -------------------------------------------------------------------------------

@pytest.mark.asyncio
async def test_an_open_unpaid_donation_is_reused_or_superseded_never_duplicated(db_app):
    from app.donation_metrics import IN_PROGRESS_REFUSED

    before = IN_PROGRESS_REFUSED._value.get()
    async with _as() as client:
        first = await _donate(client, "5", key="a")
        assert first.status_code == 201
        # Same amount, new key, nothing was ever sent to Razorpay: the donor simply continues with the first.
        same = await _donate(client, "5", key="b")
        assert same.status_code == 201 and same.json()["id"] == first.json()["id"]
        # A different amount supersedes the never-paid one (cancelled, audited) and creates exactly one new donation.
        other = await _donate(client, "7", key="c")
        assert other.status_code == 201 and other.json()["id"] != first.json()["id"]
        statuses = {d["id"]: d["status"] for d in (await client.get("/api/v1/billing/donations")).json()}
        assert statuses[first.json()["id"]] == "cancelled" and statuses[other.json()["id"]] == "pending"
        assert await _scalar("SELECT count(*) FROM support_donation_transitions WHERE to_status = 'cancelled' AND note LIKE 'superseded%'") == 1
        # Retrying the SAME request is not "another donation": it returns the same one.
        again = await _donate(client, "7", key="c")
        assert again.status_code == 201 and again.json()["id"] == other.json()["id"]
        # Once a Razorpay order exists the donor must finish (or cancel) that donation first.
        await _sql_exec("UPDATE support_donations SET gateway_order_id = 'order_OPEN0001', status = 'processing' WHERE id = CAST(:i AS uuid)",
                        i=other.json()["id"])
        blocked = await _donate(client, "9", key="d")
        assert blocked.status_code == 409 and blocked.json()["error"]["code"] == "DONATION_IN_PROGRESS"
    assert IN_PROGRESS_REFUSED._value.get() == before + 1


@pytest.mark.asyncio
async def test_the_direct_razorpay_webhook_is_off_by_default(db_app):
    """AEIV owns the single registered Razorpay webhook: this receiver answers 404 unless deliberately enabled."""
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.post("/webhooks/razorpay", content=b"{}", headers={"x-razorpay-signature": "x"})
    assert r.status_code == 404


@pytest.mark.asyncio
async def test_config_reports_exactly_what_the_ui_may_offer(db_app, monkeypatch):
    from app.config import settings

    async with _as() as client:
        ok = (await client.get("/api/v1/billing/donations/config")).json()
        assert ok == {"enabled": True, "reason": None, "currency": "USD", "minUsd": 1, "maxUsd": settings.donation_max_usd,
                      "presetsUsd": [1, 5, 10, 25], "razorpayKeyId": "rzp_test_unit", "mode": "test", "paypalEnabled": False}
        assert "unit-key-secret" not in json.dumps(ok)
        monkeypatch.setattr(settings, "razorpay_key_secret", "")
        assert (await client.get("/api/v1/billing/donations/config")).json()["reason"] == "not_configured"
        monkeypatch.setattr(settings, "razorpay_key_secret", "s")
        monkeypatch.setattr(settings, "razorpay_key_id", "rzp_live_abc")
        live = (await client.get("/api/v1/billing/donations/config")).json()
        assert live["enabled"] is False and live["reason"] == "live_not_authorised" and live["razorpayKeyId"] is None
        monkeypatch.setattr(settings, "donations_allow_live", True)
        assert (await client.get("/api/v1/billing/donations/config")).json()["enabled"] is True
        # PayPal is never advertised unless explicitly switched on after Razorpay confirms it.
        assert (await client.get("/api/v1/billing/donations/config")).json()["paypalEnabled"] is False
        # Creating a donation while not configured is refused with a machine-readable code.
        monkeypatch.setattr(settings, "razorpay_enabled", False)
        refused = await _donate(client, "5", key="x")
        assert refused.status_code == 503 and refused.json()["error"]["code"] == "DONATIONS_NOT_CONFIGURED"


@pytest.mark.asyncio
async def test_once_the_first_donation_is_settled_or_abandoned_a_new_one_is_allowed(db_app):
    async with _as() as client:
        first = (await _donate(client, "5", key="a")).json()
        await _sql_exec("UPDATE support_donations SET status = 'completed' WHERE id = CAST(:i AS uuid)", i=first["id"])
        assert (await _donate(client, "5", key="b")).status_code == 201
        # An open donation older than DONATION_OPEN_MINUTES no longer blocks (the donor walked away).
        await _sql_exec("UPDATE support_donations SET created_at = now() - interval '2 hours'")
        assert (await _donate(client, "6", key="c")).status_code == 201


@pytest.mark.asyncio
async def test_a_legacy_pending_donation_does_not_block_a_new_one(db_app):
    """The two pre-existing pending rows in production are direct-Razorpay ones that can no longer be paid
    from here; they must never lock a donor out."""
    async with _as() as client:
        await _sql_exec(
            "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, "
            "gateway_order_id, idempotency_key, receipt) VALUES (CAST(:id AS uuid), CAST(:org AS uuid), CAST(:user AS uuid), "
            "5, 45000, 90, 'pending', 'order_L', 'legacy', 'rcpt-l')", id=str(uuid.uuid4()), org=ORG, user=MEMBER)
        assert (await _donate(client, "5", key="new")).status_code == 201
        listed = (await client.get("/api/v1/billing/donations")).json()
    legacy = [d for d in listed if d["provider"] == "razorpay"][0]
    assert legacy["status"] == "pending" and legacy["amountMinor"] == 500 and legacy["currency"] == "USD"


@pytest.mark.asyncio
async def test_the_open_donation_guard_is_per_user_and_per_organization(db_app):
    async with _as() as client:
        assert (await _donate(client, "5", key="a")).status_code == 201
    async with _as(OTHER_MEMBER) as client:
        assert (await _donate(client, "5", key="a")).status_code == 201
    async with _as(MEMBER, OTHER_ORG) as client:
        assert (await _donate(client, "5", key="a")).status_code == 201


@pytest.mark.asyncio
async def test_creating_donations_is_rate_limited_per_user_with_retry_after(db_app, monkeypatch):
    from app.config import settings
    from app.donation_metrics import RATE_LIMITED

    monkeypatch.setattr(settings, "donation_max_per_hour", 3)
    before = RATE_LIMITED._value.get()
    async with _as() as client:
        for n in range(3):
            assert (await _donate(client, "5", key=f"k{n}")).status_code == 201
            await _sql_exec("UPDATE support_donations SET status = 'completed'")  # not the open-donation guard
        blocked = await _donate(client, "5", key="k3")
        assert blocked.status_code == 429
        assert 3500 <= int(blocked.headers["retry-after"]) <= 3600
        assert await _scalar("SELECT count(*) FROM support_donations") == 3
        # A retry of one that already exists still answers: limits apply to NEW donations only.
        assert (await _donate(client, "5", key="k1")).status_code == 201
    async with _as(OTHER_MEMBER) as client:
        assert (await _donate(client, "5", key="k0")).status_code == 201, "another user is unaffected"
    assert RATE_LIMITED._value.get() == before + 1
    await _sql_exec("UPDATE support_donations SET created_at = now() - interval '61 minutes' WHERE user_id = CAST(:u AS uuid)", u=MEMBER)
    async with _as() as client:
        assert (await _donate(client, "5", key="k9")).status_code == 201
