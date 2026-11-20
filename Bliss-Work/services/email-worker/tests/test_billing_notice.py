"""Subscription notices: one `billing.notice` event per recipient, emailed once.

Drives the REAL ``EmailWorker._handle_message`` / ``_send_billing_notice`` and the
real templates; only the I/O edges are stand-ins (same boundary as
test_org_delete_notice.py)."""
from __future__ import annotations

import json

import pytest

from app.mailer import PermanentSMTPError
from app.worker import _Claim
from test_org_delete_notice import EVENT_ID, OUTBOX_ID, _worker

ADMIN_ID = "018f0000-0000-7000-8000-0000000000d4"
ORG_KINDS = ["TRIAL_STARTED", "TRIAL_FINAL_DAY", "TRIAL_EXPIRED", "PAYMENT_SUCCEEDED", "RENEWAL_REMINDER",
             "RENEWAL_DUE", "PAYMENT_FAILED", "SUSPENDED", "DELETION_WARNING", "REACTIVATED",
             "CANCELLATION_SCHEDULED", "REFUNDED", "OVER_LIMIT"]


def _full(kind="TRIAL_STARTED", **over):
    ev = {"type": "billing.notice", "eventId": EVENT_ID, "orgId": "org-1", "kind": kind, "orgName": "Acme",
          "recipientUserId": ADMIN_ID, "recipientEmail": "admin@example.com",
          "periodEnd": "2026-12-01T00:00:00.000Z", "trialEndsAt": "2026-11-19T09:00:00.000Z",
          "suspendAt": "2026-12-03T00:00:00.000Z", "deleteAt": "2026-12-08T00:00:00.000Z", "memberLimit": 9,
          "expiresAt": "2026-12-01T00:00:00.000Z"}
    ev.update(over)
    return ev


def _slim(**over):
    """What arrives on Kafka: no address, only the outbox pointer."""
    ev = {k: v for k, v in _full(**over).items() if k != "recipientEmail"}
    ev["outboxId"] = OUTBOX_ID
    return json.dumps(ev).encode()


@pytest.mark.asyncio
@pytest.mark.parametrize("kind", ORG_KINDS)
async def test_every_kind_is_emailed_to_the_recipient_once_and_keyed_on_them(kind):
    w, marks, _ = _worker(_full(kind))
    assert await w._handle_message(_slim(kind=kind)) is True
    [m] = w._mailer.sent
    assert m["to"] == "admin@example.com" and m["subject"] and "Acme" in m["text_body"]
    assert ("claim", EVENT_ID, ADMIN_ID) in marks and ("sent", EVENT_ID, ADMIN_ID) in marks


@pytest.mark.asyncio
async def test_trial_started_says_seven_days_and_the_end_date():
    w, _, _ = _worker(_full("TRIAL_STARTED"))
    await w._handle_message(_slim(kind="TRIAL_STARTED"))
    body = w._mailer.sent[0]["text_body"]
    assert "7 days" in body and "19 November 2026" in body and "9 members" in body


@pytest.mark.asyncio
async def test_suspension_and_deletion_texts_carry_the_dates():
    w, _, _ = _worker(_full("SUSPENDED"))
    await w._handle_message(_slim(kind="SUSPENDED"))
    assert "8 December 2026" in w._mailer.sent[0]["text_body"]
    w, _, _ = _worker(_full("DELETION_WARNING"))
    await w._handle_message(_slim(kind="DELETION_WARNING"))
    assert "8 December 2026" in w._mailer.sent[0]["text_body"] and "24 hours" in w._mailer.sent[0]["text_body"]


@pytest.mark.asyncio
async def test_no_email_ever_states_a_price():
    for kind in ORG_KINDS:
        w, _, _ = _worker(_full(kind))
        await w._handle_message(_slim(kind=kind))
        text = w._mailer.sent[0]["text_body"] + w._mailer.sent[0]["subject"]
        assert not any(s in text for s in ("$", "USD", "INR", "₹", "per month", "per seat")), kind


@pytest.mark.asyncio
async def test_platform_alert_goes_to_the_platform_owner_without_a_workspace_recipient():
    ev = _full("PLATFORM_CONFLICT", recipientEmail="owner@platform.test", storedSubscription="sub_A",
               incomingSubscription="sub_B")
    ev.pop("recipientUserId")
    w, marks, _ = _worker(ev)
    slim = {k: v for k, v in ev.items() if k != "recipientEmail"} | {"outboxId": OUTBOX_ID}
    assert await w._handle_message(json.dumps(slim).encode()) is True
    [m] = w._mailer.sent
    assert m["to"] == "owner@platform.test" and "sub_A" in m["text_body"] and "sub_B" in m["text_body"]
    assert ("claim", EVENT_ID, EVENT_ID) in marks  # no recipient id: keyed on the event itself


@pytest.mark.asyncio
async def test_an_event_without_a_usable_address_is_settled_not_retried():
    for over in ({"recipientEmail": None}, {"recipientEmail": "not-an-address"}):
        payload = {k: v for k, v in _full(**over).items() if v is not None}
        w, marks, dlq = _worker(payload)
        assert await w._handle_message(_slim()) is True
        assert w._mailer.sent == [] and dlq == [] and any(m[0] == "sent" for m in marks)


@pytest.mark.asyncio
async def test_a_duplicate_sends_nothing_and_a_transient_failure_is_retried():
    w, _, _ = _worker(_full(), claim=_Claim.DUPLICATE)
    assert await w._handle_message(_slim()) is True and w._mailer.sent == []
    from test_org_delete_notice import _Mailer
    w, marks, _ = _worker(_full(), mailer=_Mailer(fail=RuntimeError("smtp timeout")))
    assert await w._handle_message(_slim()) is False          # offset not committed: redelivered
    assert not any(m[0] == "sent" for m in marks)


@pytest.mark.asyncio
async def test_the_recipient_address_never_reaches_the_dlq_envelope():
    """Drives the REAL _to_dlq (only the Kafka producer is a stand-in)."""
    from tests.test_dlq_scrub_allowlist import _consumer_with_producer

    c, producer = _consumer_with_producer()
    await c._to_dlq(_full(), "smtp rejected")  # the FETCHED payload, address included
    [record] = producer.sent
    assert "admin@example.com" not in json.dumps(record) and "recipientEmail" not in record["event"]
