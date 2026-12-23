"""Account-deletion confirmation (`account.deleted`, MSA-10): goes to the address the account HAD, which arrives only via the
outbox fetch (never on Kafka), and never ends up in a log line or the DLQ envelope.

Drives the real ``EmailWorker._handle_message`` / ``_send_account_deleted`` and the real template; only the I/O edges are
stand-ins, the same boundary test_org_delete_notice.py draws."""
from __future__ import annotations

import json
import types

import pytest

from app.worker import EmailWorker, _Claim

EVENT_ID = "018f0000-0000-7000-8000-0000000000a1"
USER_ID = "018f0000-0000-7000-8000-0000000000b2"
OUTBOX_ID = "018f0000-0000-7000-8000-0000000000c3"
OLD_ADDRESS = "former.member@example.com"


def _settings():
    return types.SimpleNamespace(
        smtp_host="mailpit", smtp_port=1025, smtp_from="no-reply@test.local", smtp_username="", smtp_password="",
        smtp_starttls=False, redis_url="redis://localhost:6379/0", poison_max_failures=3,
        auth_internal_base="http://auth-svc:8001", auth_internal_token="t", dlq_topic="email-worker-dlq",
        web_origin="https://app.example.test", support_contact_email="support@test.local",
    )


class _Mailer:
    def __init__(self):
        self.sent = []

    async def send(self, **kw):
        self.sent.append(kw)


def _worker(payload):
    w = EmailWorker(_settings())
    w._mailer = _Mailer()
    marks = []

    async def _claim(event_id, recipient_id):
        marks.append(("claim", event_id, recipient_id))
        return _Claim.CLAIMED

    async def _mark_sent(event_id, recipient_key=None):
        marks.append(("sent", event_id, recipient_key))
        return True

    async def _fetch(outbox_id):
        return payload

    w._claim, w._mark_sent, w._fetch_outbox_event = _claim, _mark_sent, _fetch
    return w, marks


def _full(**over):
    ev = {
        "type": "account.deleted", "eventId": EVENT_ID, "orgId": "org-1", "userId": USER_ID,
        "recipientEmail": OLD_ADDRESS, "expiresAt": "2026-12-25T00:00:00.000Z",
    }
    ev.update(over)
    return {k: v for k, v in ev.items() if v is not None}


def _slim() -> bytes:
    """What actually arrives on Kafka: the poller stripped the address; only the outbox pointer remains."""
    ev = {k: v for k, v in _full().items() if k != "recipientEmail"}
    ev["outboxId"] = OUTBOX_ID
    return json.dumps(ev).encode()


@pytest.mark.asyncio
async def test_the_confirmation_goes_to_the_old_address_and_says_what_was_erased():
    w, marks = _worker(_full())
    assert await w._handle_message(_slim()) is True
    [m] = w._mailer.sent
    assert m["to"] == OLD_ADDRESS
    assert m["subject"] == "Your BlissWork account has been deleted"
    assert "Deleted user" in m["text_body"] and "support@test.local" in m["text_body"]
    assert ("claim", EVENT_ID, USER_ID) in marks and ("sent", EVENT_ID, USER_ID) in marks


@pytest.mark.asyncio
async def test_the_address_is_not_on_the_kafka_event_the_worker_receives():
    assert OLD_ADDRESS.encode() not in _slim()


@pytest.mark.asyncio
async def test_an_event_without_a_usable_address_is_settled_not_retried():
    for over in ({"recipientEmail": None}, {"recipientEmail": "not-an-address"}):
        w, marks = _worker(_full(**over))
        assert await w._handle_message(_slim()) is True
        assert w._mailer.sent == []
        assert any(m[0] == "sent" for m in marks)


@pytest.mark.asyncio
async def test_the_dlq_envelope_never_carries_the_old_address():
    w = EmailWorker(_settings())
    sent = []

    class _P:
        async def send_and_wait(self, topic, value, headers=None):
            sent.append(value)

    w._producer = _P()
    await w._to_dlq(_full(), "boom")
    assert OLD_ADDRESS.encode() not in sent[0]
