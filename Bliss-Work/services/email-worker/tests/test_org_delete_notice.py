"""D3: the Owner's deletion notices (requested / cancelled / expiring).

Drives the REAL ``EmailWorker._handle_message`` / ``_on_failure`` /
``_send_org_delete_notice`` and the real templates. Only the I/O edges are
stand-ins (SMTP, the auth-svc fetch, the dedup table, the DLQ producer), which
is the same boundary the rest of this directory draws.
"""
from __future__ import annotations

import json
import types
from contextlib import asynccontextmanager

import pytest

from app.mailer import PermanentSMTPError
from app.worker import EmailWorker, _Claim

EVENT_ID = "018f0000-0000-7000-8000-0000000000a1"
OWNER_ID = "018f0000-0000-7000-8000-0000000000b2"
OUTBOX_ID = "018f0000-0000-7000-8000-0000000000c3"


def _settings():
    return types.SimpleNamespace(
        smtp_host="mailpit", smtp_port=1025, smtp_from="no-reply@test.local", smtp_username="", smtp_password="",
        smtp_starttls=False, redis_url="redis://localhost:6379/0", poison_max_failures=3,
        auth_internal_base="http://auth-svc:8001", auth_internal_token="t", dlq_topic="email-worker-dlq",
        web_origin="https://app.example.test",
        support_contact_email="support@test.local",
    )


class _Mailer:
    def __init__(self, fail=None):
        self.sent, self.fail = [], fail

    async def send(self, **kw):
        if self.fail:
            raise self.fail
        self.sent.append(kw)


class _Conn:
    def __init__(self, log):
        self.log = log

    async def execute(self, sql, *args):
        self.log.append((" ".join(sql.split()), args))

    async def fetchrow(self, *a, **k):
        return None


class _Db:
    def __init__(self):
        self.log = []

    @asynccontextmanager
    async def acquire(self):
        yield _Conn(self.log)


def _worker(payload=None, *, claim=_Claim.CLAIMED, mailer=None, fetched="payload"):
    w = EmailWorker(_settings())
    w._db = _Db()
    w._mailer = mailer or _Mailer()
    marks, dlq = [], []

    async def _claim(event_id, recipient_id):
        marks.append(("claim", event_id, recipient_id))
        return claim

    async def _mark_sent(event_id, recipient_key=None):
        marks.append(("sent", event_id, recipient_key))
        return True

    async def _fetch(outbox_id):
        return payload if fetched == "payload" else None

    async def _to_dlq(event, error):
        dlq.append(event)

    w._claim, w._mark_sent, w._fetch_outbox_event, w._to_dlq = _claim, _mark_sent, _fetch, _to_dlq
    return w, marks, dlq


def _full(kind="org.delete_requested", **over):
    ev = {
        "type": kind, "eventId": EVENT_ID, "orgId": "org-1", "ownerUserId": OWNER_ID, "ownerEmail": "owner@example.com",
        "orgName": "Acme", "purgeAfter": "2026-12-12T05:00:00.000Z", "expiresAt": "2026-12-01T00:00:00.000Z",
    }
    ev.update(over)
    return ev


def _slim(kind="org.delete_requested"):
    """What actually arrives on Kafka: no address, only the outbox pointer."""
    ev = {k: v for k, v in _full(kind).items() if k != "ownerEmail"}
    ev["outboxId"] = OUTBOX_ID
    return json.dumps(ev).encode()


@pytest.mark.asyncio
async def test_requested_notice_goes_to_the_owner_with_the_date_and_how_to_cancel():
    w, marks, _ = _worker(_full())
    assert await w._handle_message(_slim()) is True
    [m] = w._mailer.sent
    assert m["to"] == "owner@example.com"
    assert "scheduled for deletion" in m["subject"]
    assert "Acme" in m["text_body"] and "12 December 2026 at 05:00 UTC" in m["text_body"] and "cancel" in m["text_body"].lower()
    assert ("claim", EVENT_ID, OWNER_ID) in marks and ("sent", EVENT_ID, OWNER_ID) in marks  # keyed on the Owner


@pytest.mark.asyncio
async def test_cancelled_and_expiring_notices_say_what_they_mean():
    for kind, subject_part, body_part in (
        ("org.delete_cancelled", "will not be deleted", "Nothing will be deleted"),
        ("org.delete_expiring", "will be deleted soon", "less than 48 hours"),
    ):
        w, _, _ = _worker(_full(kind))
        assert await w._handle_message(_slim(kind)) is True
        [m] = w._mailer.sent
        assert subject_part in m["subject"] and body_part in m["text_body"], kind


@pytest.mark.asyncio
async def test_an_event_without_a_usable_address_is_settled_not_retried():
    for over in ({"ownerEmail": None}, {"ownerEmail": "not-an-address"}, {"ownerUserId": None, "ownerEmail": None}):
        payload = _full(**over)
        payload = {k: v for k, v in payload.items() if v is not None}
        w, marks, dlq = _worker(payload)
        assert await w._handle_message(_slim()) is True
        assert w._mailer.sent == [] and dlq == []
        assert any(m[0] == "sent" for m in marks)  # permanent: marked handled


@pytest.mark.asyncio
async def test_a_duplicate_event_sends_nothing():
    w, _, _ = _worker(_full(), claim=_Claim.DUPLICATE)
    assert await w._handle_message(_slim()) is True
    assert w._mailer.sent == []


@pytest.mark.asyncio
async def test_a_claim_error_is_retried_not_dropped():
    w, _, _ = _worker(_full(), claim=_Claim.ERROR)
    assert await w._handle_message(_slim()) is False
    assert w._mailer.sent == []


@pytest.mark.asyncio
async def test_a_gone_outbox_row_is_settled():
    w, marks, _ = _worker(fetched="gone")
    assert await w._handle_message(_slim()) is True
    assert w._mailer.sent == [] and any(m[0] == "sent" for m in marks)


@pytest.mark.asyncio
async def test_transient_smtp_failures_retry_then_dead_letter_with_status_and_no_address():
    mailer = _Mailer(fail=RuntimeError("smtp down for owner@example.com"))
    w, _, dlq = _worker(_full(), mailer=mailer)
    results = [await w._handle_message(_slim()) for _ in range(3)]
    assert results == [False, False, True]
    assert len(dlq) == 1
    statuses = [a for sql, a in w._db.log if "INSERT INTO email_consumed" in sql]
    assert [s[2] for s in statuses] == ["pending", "pending", "failed"]  # delivery status recorded per attempt
    assert all("owner@example.com" not in str(s[3]) for s in statuses)  # the address is scrubbed from last_error


@pytest.mark.asyncio
async def test_a_permanent_smtp_rejection_dead_letters_at_once():
    w, _, dlq = _worker(_full(), mailer=_Mailer(fail=PermanentSMTPError("550 no such user")))
    assert await w._handle_message(_slim()) is True
    assert len(dlq) == 1


@pytest.mark.asyncio
async def test_the_dlq_envelope_never_carries_the_owners_address():
    w = EmailWorker(_settings())
    sent = []

    class _P:
        async def send_and_wait(self, topic, value, headers=None):
            sent.append(value)

    w._producer = _P()
    await w._to_dlq(_full(), "boom")
    assert b"owner@example.com" not in sent[0]
