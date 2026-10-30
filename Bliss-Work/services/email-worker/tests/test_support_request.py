"""EmailWorker._send_support_request: fixed recipient, Reply-To handling,
and safe skip on an incomplete event. Pure-logic: no Kafka, no SMTP, no DB —
`_mailer.send` and `_mark_sent` are stubbed.
"""
from __future__ import annotations

import types

import pytest

from app.worker import EmailWorker, SUPPORT_REQUEST_RECIPIENT

EVENT_ID = "33333333-3333-3333-3333-333333333333"
USER_ID = "44444444-4444-4444-4444-444444444444"


def _settings() -> types.SimpleNamespace:
    return types.SimpleNamespace(
        smtp_host="mailpit", smtp_port=1025, smtp_from="no-reply@test.local",
        smtp_username="", smtp_password="", smtp_starttls=False,
    )


def _worker() -> tuple[EmailWorker, list[dict]]:
    worker = EmailWorker(_settings())
    sent: list[dict] = []

    async def fake_send(**kwargs):
        sent.append(kwargs)

    async def fake_mark_sent(event_id, recipient_key):
        pass

    worker._mailer.send = fake_send  # type: ignore[method-assign]
    worker._mark_sent = fake_mark_sent  # type: ignore[method-assign]
    return worker, sent


@pytest.mark.asyncio
async def test_sends_to_event_recipient_with_reply_to():
    worker, sent = _worker()
    await worker._send_support_request({
        "eventId": EVENT_ID, "userId": USER_ID,
        "recipient": "siddhant.shende@consultrnr.com",
        "message": "it's broken", "username": "alice", "orgId": "org1",
        "replyTo": "alice@example.com",
    })
    assert len(sent) == 1
    assert sent[0]["to"] == "siddhant.shende@consultrnr.com"
    assert sent[0]["reply_to"] == "alice@example.com"
    assert "it's broken" in sent[0]["text_body"]


@pytest.mark.asyncio
async def test_falls_back_to_fixed_recipient_when_event_omits_it():
    worker, sent = _worker()
    await worker._send_support_request({
        "eventId": EVENT_ID, "userId": USER_ID, "message": "hello",
    })
    assert sent[0]["to"] == SUPPORT_REQUEST_RECIPIENT
    assert sent[0]["reply_to"] == ""


@pytest.mark.asyncio
async def test_invalid_reply_to_is_dropped_not_fatal():
    worker, sent = _worker()
    await worker._send_support_request({
        "eventId": EVENT_ID, "userId": USER_ID, "message": "hello",
        "replyTo": "not-an-email",
    })
    assert sent[0]["reply_to"] == ""


@pytest.mark.asyncio
async def test_empty_message_skips_send_and_marks_handled():
    worker, sent = _worker()
    marked: list[tuple[str, str]] = []

    async def fake_mark_sent(event_id, recipient_key):
        marked.append((event_id, recipient_key))

    worker._mark_sent = fake_mark_sent  # type: ignore[method-assign]
    await worker._send_support_request({"eventId": EVENT_ID, "userId": USER_ID, "message": ""})
    assert sent == []
    assert marked == [(EVENT_ID, USER_ID)]
