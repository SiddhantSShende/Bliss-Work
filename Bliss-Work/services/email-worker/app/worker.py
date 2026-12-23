"""email-worker: consume auth.events, send transactional emails via SMTP.

Kafka consumer (no web server, no port) backed by email-worker's OWN database
(emaildb) for durable, exactly-once-ish dedup. Handles invite.created,
password.reset.requested and email.verification.requested and emails the user.
Dedup is the same DB-backed ``email_consumed`` table the relay consumer uses — a
'sent' row keyed by (eventId, recipientKey) survives restarts, so a redelivered
event after a crash is NOT re-sent.

Offsets are committed manually (enable_auto_commit=False) only AFTER a
successful send + dedup-row write, so the offset can never advance past an
event we failed to deliver.
"""
from __future__ import annotations

import asyncio
import enum
import json

import asyncpg
import httpx
from aiokafka import AIOKafkaConsumer, AIOKafkaProducer
from aiokafka.errors import KafkaConnectionError, KafkaError
from opentelemetry import trace
from opentelemetry.trace import SpanKind
from kafka_security import kafka_security_kwargs

from .config import Settings
from .healthcheck import record_heartbeat
from .logging_setup import get_logger
from .internal_ids import uuid_path_segment
from .log_safety import recipient_ref, redact_email_addresses
from .mailer import Mailer, PermanentSMTPError, is_valid_email
from .templates_account import render_account_deleted_email
from .templates_billing import render_billing_notice_email
from .templates import (
    render_email_verification_email,
    render_org_delete_notice_email,
    render_invite_email,
    render_password_reset_email,
    render_support_request_email,
)
from tracing import extract_context, inject_headers

INVITE_CREATED = "invite.created"
PASSWORD_RESET_REQUESTED = "password.reset.requested"
EMAIL_VERIFICATION_REQUESTED = "email.verification.requested"
SUPPORT_REQUESTED = "support.requested"
# Tells the Owner their organization was scheduled for deletion / the deletion was
# cancelled / the grace period is about to end (auth-svc app/org_delete_notices.py).
# The Owner's address is not on the Kafka event: it is fetched like the secrets.
ORG_DELETE_REQUESTED = "org.delete_requested"
ORG_DELETE_CANCELLED = "org.delete_cancelled"
ORG_DELETE_EXPIRING = "org.delete_expiring"
_ORG_NOTICE_TYPES = frozenset({ORG_DELETE_REQUESTED, ORG_DELETE_CANCELLED, ORG_DELETE_EXPIRING})
# Subscription notices for owners/admins (and the platform owner), one event per
# recipient (auth-svc app/billing/notify.py). The recipient's address is fetched
# like the secrets; it is never on the Kafka event.
BILLING_NOTICE = "billing.notice"
# Confirmation to the address a self-deleted account HAD (auth-svc account_deletion_service.py). The address is on the outbox
# row only, fetched like the secrets, and redacted by auth-svc 24 h after the deletion.
ACCOUNT_DELETED = "account.deleted"
_HANDLED_TYPES = frozenset(
    {INVITE_CREATED, PASSWORD_RESET_REQUESTED, EMAIL_VERIFICATION_REQUESTED, SUPPORT_REQUESTED, BILLING_NOTICE, ACCOUNT_DELETED}
) | _ORG_NOTICE_TYPES
# Fallback only — auth-svc always sets `recipient` on the event itself; this
# exists so a malformed/old event can't silently lose the destination.
SUPPORT_REQUEST_RECIPIENT = "siddhant.shende@consultrnr.com"
# Raw single-use secrets that must never reach Kafka in any form — not the
# normal event payload (see _fetch_outbox_event), and not a DLQ envelope
# either (see _to_dlq).
_SECRET_URL_FIELDS = ("resetUrl", "verifyUrl", "inviteUrl", "ownerEmail", "recipientEmail")

_tracer = trace.get_tracer(__name__)

_KAFKA_RECONNECT_BASE = 1.0
_KAFKA_RECONNECT_MAX = 30.0

# Bound how long a hung broker can block shutdown.
_STOP_TIMEOUT = 30.0


# Pause before a failed batch is re-read, so a dead SMTP relay or database is
# not hammered. Failures are counted per event and routed to the DLQ past
# poison_max_failures, so this only ever bounds a transient outage.
_RETRY_BACKOFF = 2.0


class _Claim(enum.Enum):
    """Outcome of EmailWorker._claim. Three states, not a bool: "already sent"
    (skip, commit) and "could not tell because the DB failed" (retry, do NOT
    commit) must never share a value, or a transient blip silently drops the
    email."""

    CLAIMED = "claimed"      # safe to send now
    DUPLICATE = "duplicate"  # a 'sent' row exists — genuinely already handled
    ERROR = "error"          # DB error — outcome unknown, retry later


class EmailWorker:
    def __init__(self, settings: Settings) -> None:
        self._settings = settings
        self._log = get_logger("worker")
        self._mailer = Mailer(
            host=settings.smtp_host,
            port=settings.smtp_port,
            sender=settings.smtp_from,
            username=settings.smtp_username,
            password=settings.smtp_password,
            starttls=settings.smtp_starttls,
        )
        self._db: asyncpg.Pool | None = None
        self._producer: AIOKafkaProducer | None = None
        self._http: httpx.AsyncClient | None = None
        # Consecutive failure count per event_id; poison messages (>= N) are
        # routed to the DLQ so they can't loop forever.
        self._failures: dict[str, int] = {}
        self._stop = asyncio.Event()

    def request_stop(self) -> None:
        self._stop.set()

    async def run(self) -> None:
        self._log.info(
            "starting",
            kafka_brokers=self._settings.kafka_brokers,
            topic=self._settings.auth_topic,
            group=self._settings.consumer_group,
            smtp=f"{self._settings.smtp_host}:{self._settings.smtp_port}",
        )
        self._http = httpx.AsyncClient(timeout=5.0)
        await self._connect_db()
        attempt = 0
        while not self._stop.is_set():
            consumer = AIOKafkaConsumer(
                self._settings.auth_topic,
                bootstrap_servers=self._settings.kafka_brokers,
                # TLS/SASL when KAFKA_SECURITY_PROTOCOL asks for it; empty otherwise.
                **kafka_security_kwargs(),
                group_id=self._settings.consumer_group,
                # Manual commit: the offset only advances AFTER a successful
                # send + dedup-row write (see _consume_loop).
                enable_auto_commit=False,
                auto_offset_reset="earliest",
                value_deserializer=lambda b: b,  # raw bytes; we json.loads ourselves
            )
            producer = AIOKafkaProducer(
                bootstrap_servers=self._settings.kafka_brokers,
                # TLS/SASL when KAFKA_SECURITY_PROTOCOL asks for it; empty otherwise.
                **kafka_security_kwargs(),
            )
            try:
                await consumer.start()
                await producer.start()
            except (KafkaConnectionError, KafkaError, OSError) as exc:
                attempt += 1
                delay = min(
                    _KAFKA_RECONNECT_BASE * (2 ** (attempt - 1)),
                    _KAFKA_RECONNECT_MAX,
                )
                self._log.warning(
                    "kafka_connect_retry",
                    attempt=attempt,
                    next_delay_s=delay,
                    error=str(exc),
                )
                await self._stop_quietly(consumer)
                await self._stop_quietly(producer)
                await self._sleep_or_stop(delay)
                continue

            attempt = 0
            self._producer = producer
            self._log.info("ready", topic=self._settings.auth_topic)
            try:
                await self._consume_loop(consumer)
            except (KafkaConnectionError, KafkaError, OSError) as exc:
                self._log.warning("consume_loop_error_reconnecting", error=str(exc))
            finally:
                self._producer = None
                await self._stop_quietly(consumer)
                await self._stop_quietly(producer)

        if self._db:
            await self._db.close()
        if self._http:
            await self._http.aclose()
        self._log.info("stopped")

    async def _consume_loop(self, consumer: AIOKafkaConsumer) -> None:
        while not self._stop.is_set():
            batch = await consumer.getmany(timeout_ms=1000, max_records=100)
            handled = False
            ok = True
            for _tp, messages in batch.items():
                for msg in messages:
                    handled = True
                    # CONSUMER span continuing the producer's trace via the
                    # traceparent header. No-op when tracing is disabled.
                    ctx = extract_context(msg.headers)
                    with _tracer.start_as_current_span(
                        f"{msg.topic} process", context=ctx, kind=SpanKind.CONSUMER
                    ):
                        ok_one = await self._handle_message(msg.value)
                    if not ok_one:
                        # A transient failure below the poison threshold — do
                        # NOT advance the offset so Kafka redelivers and retries.
                        ok = False
            # Commit only AFTER the batch's sends + dedup-row writes succeeded.
            if handled and ok:
                await consumer.commit()
            elif handled:
                # Not committing is not enough: the fetch position has already
                # moved past this batch, so the next getmany() returns what comes
                # AFTER it, and when that succeeds its commit carries the offset
                # past the message that failed — an invite or password-reset email
                # lost for good, not retried. Seek back to make the retry real.
                # Messages that did succeed are 'sent' and skipped as duplicates.
                for tp, messages in batch.items():
                    consumer.seek(tp, messages[0].offset)
                await self._sleep_or_stop(_RETRY_BACKOFF)
            if self._stop.is_set():
                break
            record_heartbeat("invite")

    async def _handle_message(self, raw: bytes) -> bool:
        """Process one event. Return True if the offset may advance, False if a
        transient failure means the batch must NOT be committed."""
        try:
            event = json.loads(raw)
        except (ValueError, TypeError) as exc:
            self._log.warning("bad_json_skipped", error=str(exc))
            return True

        if not isinstance(event, dict):
            return True

        event_type = event.get("type")
        if event_type not in _HANDLED_TYPES:
            return True

        event_id = event.get("eventId")
        if not event_id:
            self._log.warning("missing_event_id_skipped", type=event_type)
            return True

        # inviteId for invites, userId for reset/verify — read from the
        # (possibly still-slim) event before it's replaced by the fetched
        # payload below, so a permanently-gone outbox row can still be
        # marked sent under the right recipient key. Also the CLAIM key
        # right below: any event lacking both falls back to event_id itself,
        # matching _mark_sent's own fallback.
        recipient_key = (event.get("inviteId") or event.get("userId") or event.get("ownerUserId")
                         or event.get("recipientUserId"))
        claim_recipient_id = recipient_key or str(event_id)

        # Atomic claim BEFORE anything externally visible: a plain "already
        # sent?" check-then-act let two consumer instances (a rebalance
        # mid-send, or a redelivery landing while a previous attempt was
        # still retrying) both pass and both send the same invite/reset/
        # verify email. _claim only refuses when a 'sent' row already
        # exists — see its docstring for why a still-'pending' row is
        # reclaimed and retried rather than deferred forever.
        claim = await self._claim(str(event_id), claim_recipient_id)
        if claim is _Claim.ERROR:
            # The DB could not tell us whether this was already sent. That is
            # NOT a duplicate: returning True here would commit the offset and
            # lose an invite/reset/verify email for good over a transient blip.
            # Not counted toward poison_max_failures either — nothing is wrong
            # with the message, and DLQ-ing it would lose it the same way.
            # False leaves the offset uncommitted; the consume loop seeks back
            # and retries after _RETRY_BACKOFF.
            return False
        if claim is _Claim.DUPLICATE:
            self._log.info("duplicate_skipped", event_id=event_id)
            return True

        try:
            outbox_id = event.get("outboxId")
            if outbox_id:
                # The raw secret (reset/verify/invite URL) never travels over
                # Kafka — this is the only place it reaches this process. See
                # docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 3.
                fetched = await self._fetch_outbox_event(str(outbox_id))
                if fetched is None:
                    # Permanent: the row is gone or already redacted past its
                    # own expiry. Nothing useful to retry — mark handled.
                    self._log.warning(
                        "outbox_event_gone_skipped", event_id=event_id, type=event_type
                    )
                    await self._mark_sent(str(event_id), recipient_key)
                    return True
                event = fetched
            if event_type == INVITE_CREATED:
                await self._send_invite(event)
            elif event_type == PASSWORD_RESET_REQUESTED:
                await self._send_password_reset(event)
            elif event_type == SUPPORT_REQUESTED:
                await self._send_support_request(event)
            elif event_type in _ORG_NOTICE_TYPES:
                await self._send_org_delete_notice(event, str(event_type))
            elif event_type == BILLING_NOTICE:
                await self._send_billing_notice(event)
            elif event_type == ACCOUNT_DELETED:
                await self._send_account_deleted(event)
            else:  # EMAIL_VERIFICATION_REQUESTED
                await self._send_email_verification(event)
        except Exception as exc:  # noqa: BLE001 - poison-message handling below
            return await self._on_failure(
                str(event_id),
                event,
                str(exc),
                max_failures=1 if isinstance(exc, PermanentSMTPError) else None,
            )

        self._failures.pop(str(event_id), None)
        return True

    async def _fetch_outbox_event(self, outbox_id: str) -> dict | None:
        """Pull the still-full payload for one outbox row from auth-svc.

        Returns None for a PERMANENT outcome (row not found, wrong type, or
        already redacted past its own expiry) — nothing useful to retry, so
        the caller marks the event handled rather than looping. Raises for a
        TRANSIENT failure (connection error, timeout, 5xx); the caller must
        NOT commit the Kafka offset in that case so redelivery retries.
        """
        assert self._http is not None
        safe_outbox_id = uuid_path_segment(outbox_id, "outbox_id")
        url = (
            f"{self._settings.auth_internal_base}/internal/outbox-events/"
            f"{safe_outbox_id}"
        )
        headers = {"X-Internal-Token": self._settings.auth_internal_token}
        resp = await self._http.get(url, headers=headers)
        if resp.status_code == 404:
            return None
        resp.raise_for_status()
        return resp.json()

    async def _send_invite(self, event: dict) -> None:
        """Send the invite and write the durable dedup row.

        Returns normally if the event is fully handled (sent or deliberately
        skipped). Raises to signal a transient failure that must NOT commit.
        """
        email = event.get("email")
        org_name = event.get("orgName", "your team")
        invite_url = event.get("inviteUrl", "")
        invited_by = event.get("invitedByUsername", "A teammate")
        expires_at = event.get("expiresAt", "")
        event_id = event.get("eventId")
        invite_id = event.get("inviteId")

        if not email or not invite_url:
            self._log.warning(
                "incomplete_invite_skipped",
                event_id=event_id,
                has_email=bool(email),
                has_url=bool(invite_url),
            )
            # Nothing actionable — record as handled so we don't loop.
            await self._mark_sent(str(event_id), invite_id)
            return

        # Invalid recipients are rejected by SMTP and would retry forever;
        # log + mark sent (skip) instead.
        if not is_valid_email(str(email)):
            self._log.warning(
                "invite_invalid_email_skipped",
                event_id=event_id,
                recipient_ref=recipient_ref(str(email)),
            )
            await self._mark_sent(str(event_id), invite_id)
            return

        subject = f"You're invited to {org_name} on BlissWork"
        text_body, html_body = render_invite_email(
            org_name=org_name,
            invited_by=invited_by,
            invite_url=invite_url,
            expires_at=expires_at,
        )

        await self._mailer.send(
            to=email,
            subject=subject,
            text_body=text_body,
            html_body=html_body,
            from_name="BlissWork",
            reply_to=self._settings.support_contact_email,
        )

        # Durable dedup-row write happens only after a successful send.
        await self._mark_sent(str(event_id), invite_id)

        self._log.info(
            "invite_email_sent",
            event_id=event_id,
            invite_id=invite_id,
            recipient_ref=recipient_ref(str(email)),
            org_name=org_name,
        )

    async def _send_password_reset(self, event: dict) -> None:
        """Send the password-reset email and write the durable dedup row.
        Raises on a transient SMTP failure (must NOT commit the offset)."""
        email = event.get("email")
        reset_url = event.get("resetUrl", "")
        expires_at = event.get("expiresAt", "")
        event_id = event.get("eventId")
        user_id = event.get("userId")

        if not email or not reset_url:
            self._log.warning(
                "incomplete_reset_skipped",
                event_id=event_id,
                has_email=bool(email),
                has_url=bool(reset_url),
            )
            await self._mark_sent(str(event_id), user_id)
            return
        if not is_valid_email(str(email)):
            self._log.warning(
                "reset_invalid_email_skipped",
                event_id=event_id,
                recipient_ref=recipient_ref(str(email)),
            )
            await self._mark_sent(str(event_id), user_id)
            return

        text_body, html_body = render_password_reset_email(
            reset_url=reset_url, expires_at=expires_at
        )
        await self._mailer.send(
            to=email,
            subject="Reset your BlissWork password",
            text_body=text_body,
            html_body=html_body,
            from_name="BlissWork",
            reply_to=self._settings.support_contact_email,
        )
        await self._mark_sent(str(event_id), user_id)
        self._log.info(
            "password_reset_email_sent",
            event_id=event_id,
            recipient_ref=recipient_ref(str(email)),
        )

    async def _send_email_verification(self, event: dict) -> None:
        """Send the email-verification email and write the durable dedup row.
        Raises on a transient SMTP failure (must NOT commit the offset)."""
        email = event.get("email")
        verify_url = event.get("verifyUrl", "")
        expires_at = event.get("expiresAt", "")
        event_id = event.get("eventId")
        user_id = event.get("userId")

        if not email or not verify_url:
            self._log.warning(
                "incomplete_verification_skipped",
                event_id=event_id,
                has_email=bool(email),
                has_url=bool(verify_url),
            )
            await self._mark_sent(str(event_id), user_id)
            return
        if not is_valid_email(str(email)):
            self._log.warning(
                "verification_invalid_email_skipped",
                event_id=event_id,
                recipient_ref=recipient_ref(str(email)),
            )
            await self._mark_sent(str(event_id), user_id)
            return

        text_body, html_body = render_email_verification_email(
            verify_url=verify_url, expires_at=expires_at
        )
        await self._mailer.send(
            to=email,
            subject="Verify your BlissWork email",
            text_body=text_body,
            html_body=html_body,
            from_name="BlissWork",
            reply_to=self._settings.support_contact_email,
        )
        await self._mark_sent(str(event_id), user_id)
        self._log.info(
            "verification_email_sent",
            event_id=event_id,
            recipient_ref=recipient_ref(str(email)),
        )

    async def _send_support_request(self, event: dict) -> None:
        """Send a Support-form submission to the fixed support inbox, Reply-To
        the submitter's own verified address when auth-svc supplied one.
        Raises on a transient SMTP failure (must NOT commit the offset)."""
        recipient = event.get("recipient") or SUPPORT_REQUEST_RECIPIENT
        message = event.get("message", "")
        username = event.get("username", "a BlissWork user")
        org_id = event.get("orgId", "")
        reply_to = event.get("replyTo") or ""
        event_id = event.get("eventId")
        user_id = event.get("userId")

        if not message:
            self._log.warning("incomplete_support_request_skipped", event_id=event_id)
            await self._mark_sent(str(event_id), user_id)
            return
        if reply_to and not is_valid_email(str(reply_to)):
            reply_to = ""

        text_body, html_body = render_support_request_email(
            username=str(username), org_id=str(org_id), message=str(message)
        )
        await self._mailer.send(
            to=recipient,
            subject="BlissWork support request",
            text_body=text_body,
            html_body=html_body,
            reply_to=reply_to,
            from_name="BlissWork",
        )
        await self._mark_sent(str(event_id), user_id)
        self._log.info("support_request_email_sent", event_id=event_id)

    async def _send_org_delete_notice(self, event: dict, event_type: str) -> None:
        """Email the Owner about their organization's scheduled deletion.

        Raises on a transient SMTP failure (offset not committed, redelivered).
        An event with no usable address — an org whose Owner is gone, or an
        address that fails validation — is permanent: nothing to retry, so it is
        marked handled and logged (the in-app notice still reaches the admins).
        """
        email = event.get("ownerEmail")
        event_id = event.get("eventId")
        owner_id = event.get("ownerUserId")
        if not email or not is_valid_email(str(email)):
            self._log.warning(
                "org_notice_no_recipient", event_id=event_id, type=event_type, has_owner=bool(owner_id)
            )
            await self._mark_sent(str(event_id), owner_id)
            return
        text_body, html_body = render_org_delete_notice_email(
            kind=event_type,
            org_name=str(event.get("orgName") or "your organization"),
            purge_after=str(event.get("purgeAfter") or ""),
            web_origin=self._settings.web_origin,
        )
        subject = {
            ORG_DELETE_REQUESTED: "Your BlissWork organization is scheduled for deletion",
            ORG_DELETE_CANCELLED: "Your BlissWork organization will not be deleted",
            ORG_DELETE_EXPIRING: "Your BlissWork organization will be deleted soon",
        }[event_type]
        await self._mailer.send(
            to=email, subject=subject, text_body=text_body, html_body=html_body,
            from_name="BlissWork",
            reply_to=self._settings.support_contact_email,
        )
        await self._mark_sent(str(event_id), owner_id)
        self._log.info(
            "org_notice_email_sent", event_id=event_id, type=event_type, recipient_ref=recipient_ref(str(email))
        )

    async def _send_billing_notice(self, event: dict) -> None:
        """Email one owner/admin (or the platform owner) a subscription notice.

        Same posture as the deletion notices: a transient SMTP failure raises
        (redelivered); an event with no usable address is permanent and is marked
        handled (the in-app notice still reaches the admin)."""
        email = event.get("recipientEmail")
        event_id = event.get("eventId")
        recipient_id = event.get("recipientUserId")
        if not email or not is_valid_email(str(email)):
            self._log.warning("billing_notice_no_recipient", event_id=event_id, kind=event.get("kind"))
            await self._mark_sent(str(event_id), recipient_id)
            return
        subject, text_body, html_body = render_billing_notice_email(
            kind=str(event.get("kind") or ""), org_name=str(event.get("orgName") or ""),
            facts=event, web_origin=self._settings.web_origin)
        await self._mailer.send(
            to=email, subject=subject, text_body=text_body, html_body=html_body,
            from_name="BlissWork", reply_to=self._settings.support_contact_email,
        )
        await self._mark_sent(str(event_id), recipient_id)
        self._log.info("billing_notice_email_sent", event_id=event_id, kind=event.get("kind"),
                       recipient_ref=recipient_ref(str(email)))

    async def _send_account_deleted(self, event: dict) -> None:
        """Confirm a self-service account deletion to the address the account had. Same posture as the other notices: a
        transient SMTP failure raises (redelivered); no usable address is permanent and is marked handled. The address is
        never logged (recipient_ref only) and never reaches the DLQ envelope (_SECRET_URL_FIELDS)."""
        email = event.get("recipientEmail")
        event_id = event.get("eventId")
        user_id = event.get("userId")
        if not email or not is_valid_email(str(email)):
            self._log.warning("account_deleted_no_recipient", event_id=event_id)
            await self._mark_sent(str(event_id), user_id)
            return
        text_body, html_body = render_account_deleted_email(
            web_origin=self._settings.web_origin, support_email=self._settings.support_contact_email
        )
        await self._mailer.send(
            to=email, subject="Your BlissWork account has been deleted", text_body=text_body, html_body=html_body,
            from_name="BlissWork", reply_to=self._settings.support_contact_email,
        )
        await self._mark_sent(str(event_id), user_id)
        self._log.info("account_deleted_email_sent", event_id=event_id, recipient_ref=recipient_ref(str(email)))

    async def _record_notice_outcome(self, event: dict, error: str | None, *, failed: bool) -> None:
        """Delivery status for deletion notices: count the attempt, remember the
        error class, and mark the row 'failed' once it is dead-lettered. Best
        effort — bookkeeping must never mask the failure it describes."""
        if event.get("type") not in _ORG_NOTICE_TYPES or self._db is None:
            return
        event_id = event.get("eventId")
        recipient = event.get("ownerUserId") or event_id
        scrubbed = redact_email_addresses(error)[:200] if error else None
        try:
            async with self._db.acquire() as conn:
                await conn.execute(
                    """
                    INSERT INTO email_consumed (event_id, recipient_id, state, owner, attempts, last_error)
                    VALUES ($1, $2, $3, 'email_worker', 1, $4)
                    ON CONFLICT (event_id, recipient_id) DO UPDATE
                        SET attempts = email_consumed.attempts + 1,
                            last_error = EXCLUDED.last_error,
                            state = CASE WHEN EXCLUDED.state = 'failed' THEN 'failed' ELSE email_consumed.state END
                        WHERE email_consumed.state <> 'sent'
                    """,
                    event_id, recipient, "failed" if failed else "pending", scrubbed,
                )
        except Exception as exc:  # noqa: BLE001
            self._log.error("notice_status_write_failed", event_id=event_id, error=type(exc).__name__)

    async def _on_failure(
        self,
        event_id: str,
        event: dict,
        error: str,
        max_failures: int | None = None,
    ) -> bool:
        """Count consecutive failures; route poison messages to the DLQ.

        Returns False below the threshold so the caller leaves the offset
        uncommitted and Kafka redelivers (retry). At/after the threshold we
        publish to the DLQ and return True so the offset commits and the poison
        message stops looping.
        """
        n = self._failures.get(event_id, 0) + 1
        self._failures[event_id] = n
        self._log.error(
            "invite_email_failed",
            event_id=event_id,
            attempt=n,
            error=redact_email_addresses(error),
        )
        dead = n >= (max_failures or self._settings.poison_max_failures)
        await self._record_notice_outcome(event, error, failed=dead)
        if dead:
            if event.get("type") in _ORG_NOTICE_TYPES:
                self._log.error("org_notice_dead_lettered", event_id=event_id, type=event.get("type"))
            await self._to_dlq(event, error)
            self._failures.pop(event_id, None)
            return True
        # Don't commit — Kafka redelivers this event and we retry.
        return False

    async def _to_dlq(self, event: dict, error: str) -> None:
        if self._producer is None:
            self._log.error("dlq_producer_unavailable", event_id=event.get("eventId"))
            return
        # `event` may be the FETCHED payload (see _fetch_outbox_event) if a
        # failure after the fetch — e.g. SMTP down — pushed this event past
        # the poison threshold. Strip the raw secret fields before this ever
        # reaches Kafka: the DLQ topic has the same no-ACL exposure as every
        # other topic, and this is exactly the leak Phase 3 removed from the
        # normal path. See docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 3.
        safe_event = {k: v for k, v in event.items() if k not in _SECRET_URL_FIELDS}
        envelope = {"reason": error, "source": "invite", "event": safe_event}
        try:
            # PRODUCER span: inject traceparent so the DLQ message stays linked
            # to this trace. No-op when tracing is disabled.
            with _tracer.start_as_current_span(
                f"{self._settings.dlq_topic} send", kind=SpanKind.PRODUCER
            ):
                await self._producer.send_and_wait(
                    self._settings.dlq_topic,
                    json.dumps(envelope).encode("utf-8"),
                    headers=inject_headers(),
                )
            self._log.warning(
                "invite_routed_to_dlq",
                event_id=event.get("eventId"),
                topic=self._settings.dlq_topic,
            )
        except Exception as exc:  # noqa: BLE001 - DLQ best-effort
            self._log.error("dlq_publish_failed", event_id=event.get("eventId"), error=str(exc))

    # ── durable dedup (reuses email_consumed; recipient_id = inviteId) ───────

    async def _claim(self, event_id: str, recipient_id: str) -> _Claim:
        """Atomically claim (event_id, recipient_id) before sending anything.

        CLAIMED means it is safe to proceed and send now — either a fresh claim
        (no row existed) or a RECLAIM of a row still 'pending'. DUPLICATE means
        a 'sent' row already exists: a genuine duplicate, do not send, safe to
        commit. ERROR means the database failed so nothing is known: do not
        send AND do not commit — the caller must retry (see _handle_message).

        Reclaiming rather than refusing a still-'pending' row is deliberate:
        this consumer processes one message at a time with no internal
        concurrency, so by far the most common reason a claim conflicts is
        this exact process's own earlier attempt for this event, which
        failed (or the process crashed) and is now being legitimately
        retried via Kafka redelivery — refusing THAT would turn one bad SMTP
        attempt into an invite/reset link that can never be sent, which is
        worse than the rare duplicate this whole fix exists to narrow. A
        reclaim does not confirm the other side (if any) is actually done —
        same tradeoff RelayConsumer's own claim makes today — so a second
        instance genuinely still mid-retry during an active rebalance can
        still race this and send twice. That is a real but narrow residual
        window (a rebalance/crash timing coincidence), not "every message
        goes through a plain check-then-act" the way this looked before.
        `state='pending'` in the UPDATE's WHERE is what stops a 'sent' row
        from ever being reopened, and is why this returns DUPLICATE for those.

        owner='email_worker' (matching this table's CHECK constraint) is
        what keeps RelayConsumer's reaper — which otherwise flips any
        pending row older than 30s to 'sent' WITHOUT sending it, an
        acceptable tradeoff for relay's own notifications but not for a
        link with no in-app fallback — from ever touching this row. See
        migrations/0004_email_consumed_owner.sql.
        """
        assert self._db is not None
        # acquire() is inside the try too: a pool that cannot hand out a
        # connection (DB down) is the same "outcome unknown" as a failed query.
        try:
            async with self._db.acquire() as conn:
                row = await conn.fetchrow(
                    """
                    INSERT INTO email_consumed (event_id, recipient_id, state, owner)
                    VALUES ($1, $2, 'pending', 'email_worker')
                    ON CONFLICT (event_id, recipient_id) DO UPDATE
                        SET consumed_at = now(), state = 'pending'
                        WHERE email_consumed.state IN ('pending', 'failed')
                    RETURNING 1
                    """,
                    event_id, recipient_id,
                )
            # A row comes back for a fresh insert AND for a reclaimed
            # still-'pending' row. Nothing comes back when the ON
            # CONFLICT ... WHERE didn't match — the only way that
            # happens is the existing row is already 'sent'.
            return _Claim.CLAIMED if row is not None else _Claim.DUPLICATE
        except Exception as exc:  # noqa: BLE001 - a DB hiccup must cost
            # this event (reported as ERROR, so the caller does not send
            # and leaves the offset uncommitted for retry), not the whole
            # process.
            self._log.error("claim_failed", event_id=event_id, error=str(exc))
            return _Claim.ERROR

    async def _mark_sent(self, event_id: str, recipient_key=None) -> bool:
        """Write the durable dedup row. Returns False (logged) on a DB error
        rather than raising, and retries a few times first — see
        RelayConsumer._mark_sent for why a short retry is worth it even though
        the crash-window this can't close is architecturally unavoidable.
        """
        assert self._db is not None
        # email_consumed.recipient_id is uuid NOT NULL. These events carry no
        # dedicated recipient uuid, so key the row on a per-event uuid — inviteId
        # for invites, userId for reset/verify — falling back to eventId (also a
        # uuid), matching the same fallback _claim's caller applies above so the
        # two stay keyed on the same (event_id, recipient_id) pair.
        recipient_id = recipient_key or event_id
        for attempt in range(3):
            try:
                async with self._db.acquire() as conn:
                    await conn.execute(
                        """
                        INSERT INTO email_consumed (event_id, recipient_id, state, sent_at)
                        VALUES ($1, $2, 'sent', now())
                        ON CONFLICT (event_id, recipient_id)
                        DO UPDATE SET state = 'sent', sent_at = now()
                        """,
                        event_id, recipient_id,
                    )
                return True
            except Exception as exc:  # noqa: BLE001
                if attempt == 2:
                    self._log.error("mark_sent_failed", event_id=event_id, error=str(exc))
                    return False
                await asyncio.sleep(0.5 * (2**attempt))
        return False  # unreachable, satisfies type checkers

    async def _connect_db(self) -> None:
        # Retry briefly while Postgres warms up alongside the rest of the
        # stack on docker-compose first-up.
        for attempt in range(30):
            try:
                self._db = await asyncpg.create_pool(
                    dsn=self._settings.email_db_dsn,
                    ssl=self._settings.email_db_ssl_context,
                    min_size=1,
                    max_size=4,
                )
                async with self._db.acquire() as conn:
                    await conn.execute("SELECT 1")
                return
            except Exception as exc:  # noqa: BLE001
                self._log.warning("db_connect_retry", attempt=attempt + 1, error=str(exc))
                await asyncio.sleep(2.0)
        raise RuntimeError("could not connect to emaildb")

    async def _stop_quietly(self, client) -> None:
        # A hung broker must not block shutdown forever.
        try:
            await asyncio.wait_for(client.stop(), timeout=_STOP_TIMEOUT)
        except asyncio.TimeoutError:
            self._log.warning("stop_timeout", client=type(client).__name__)
        except Exception as exc:  # noqa: BLE001
            self._log.warning("stop_error", error=str(exc))

    async def _sleep_or_stop(self, delay: float) -> None:
        try:
            await asyncio.wait_for(self._stop.wait(), timeout=delay)
        except asyncio.TimeoutError:
            pass
