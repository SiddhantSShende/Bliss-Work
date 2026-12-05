"""Subscription notices to organization owners and administrators.

One `billing.notice` event per recipient on the existing auth.events stream:
email-worker sends the email, notification-svc writes the in-app (bell) notice.
Both already own dedup/retry/dead-lettering for that stream.

Exactly-once: a row in `billing_notifications` keyed (org, kind, dedup_key) is
inserted in the SAME transaction as the outbox events. A retried webhook, a
repeated scheduler tick or a replayed reconciliation hits the unique key and
sends nothing.

The recipient's email is PII: it travels on the outbox row only, is stripped
before Kafka and redacted after `expiresAt` (events/poller.py,
jobs/redact_expired_secrets.py); email-worker fetches it over the authenticated
internal endpoint.
"""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .. import service
from ..config import settings
from ..dates import iso_z
from ..events.outbox import TOPIC_AUTH, build_event, enqueue_event
from ..logging_config import log

NOTICE_TTL = timedelta(days=7)
NIL_ORG = "00000000-0000-0000-0000-000000000000"

# Everything an owner/admin can be told. `PLATFORM_*` go to the platform owner only.
TRIAL_STARTED = "TRIAL_STARTED"
TRIAL_FINAL_DAY = "TRIAL_FINAL_DAY"
TRIAL_EXPIRED = "TRIAL_EXPIRED"
PAYMENT_SUCCEEDED = "PAYMENT_SUCCEEDED"      # activated / renewed (facts.renewal)
RENEWAL_REMINDER = "RENEWAL_REMINDER"        # 3 days before period end (BILLING_RENEWAL_REMINDER_DAYS)
RENEWAL_DUE = "RENEWAL_DUE"                  # period ended, no renewal yet
PAYMENT_FAILED = "PAYMENT_FAILED"
SUSPENDED = "SUSPENDED"
DELETION_WARNING = "DELETION_WARNING"        # 24 h before permanent deletion
REACTIVATED = "REACTIVATED"
CANCELLATION_SCHEDULED = "CANCELLATION_SCHEDULED"
REFUNDED = "REFUNDED"
OVER_LIMIT = "OVER_LIMIT"
PLATFORM_REFUND = "PLATFORM_REFUND"
PLATFORM_CONFLICT = "PLATFORM_CONFLICT"
PLATFORM_ORPHAN = "PLATFORM_ORPHAN"

ORG_KINDS = frozenset({TRIAL_STARTED, TRIAL_FINAL_DAY, TRIAL_EXPIRED, PAYMENT_SUCCEEDED, RENEWAL_REMINDER,
                       RENEWAL_DUE, PAYMENT_FAILED, SUSPENDED, DELETION_WARNING, REACTIVATED,
                       CANCELLATION_SCHEDULED, REFUNDED, OVER_LIMIT})
PLATFORM_KINDS = frozenset({PLATFORM_REFUND, PLATFORM_CONFLICT, PLATFORM_ORPHAN})


def _iso(v) -> str | None:
    return iso_z(v) if isinstance(v, datetime) else (str(v) if v else None)


async def _recipients(conn: AsyncConnection, org_id: str) -> list[tuple[str, str | None]]:
    """(user_id, email|None) for the org's CURRENT active owner/admins. Needs an
    org-scoped or bypass transaction."""
    from ..routes import members_service  # late: avoids a package import cycle

    out: list[tuple[str, str | None]] = []
    for uid in sorted(await members_service._active_admin_ids(conn, org_id)):
        email = None
        try:
            async with conn.begin_nested():  # a decrypt problem must never abort the transition
                dto = await service.user_dto(conn, uid)
            email = dto.email if dto is not None and dto.email else None
        except Exception as exc:  # noqa: BLE001
            log.warning("billing_notice_recipient_email_unavailable", org_id=org_id, error=type(exc).__name__)
        out.append((uid, email))
    return out


async def _claim(conn: AsyncConnection, org_id: str, kind: str, dedup_key: str) -> bool:
    r = await conn.execute(
        text("INSERT INTO billing_notifications (org_id, kind, dedup_key) VALUES (:o, :k, :d) "
             "ON CONFLICT DO NOTHING"), {"o": org_id, "k": kind, "d": str(dedup_key)[:200]})
    return r.rowcount == 1


async def notify(conn: AsyncConnection, org_id: str, kind: str, dedup_key: str, **facts) -> bool:
    """Tell the org's owners and admins. True iff this call sent it (first time).
    Call inside the transaction that caused the notice."""
    if kind not in ORG_KINDS:
        raise ValueError(f"unknown billing notice kind: {kind}")
    recipients = await _recipients(conn, org_id)
    if not recipients:
        log.warning("billing_notice_no_recipients", org_id=org_id, kind=kind)
        return False  # no ledger row: whoever becomes an admin later is not owed history
    if not await _claim(conn, org_id, kind, dedup_key):
        return False
    org_name = (await conn.execute(text("SELECT name FROM orgs WHERE id=:o"), {"o": org_id})).scalar()
    payload = {"kind": kind, "orgName": org_name, **{k: _iso(v) if isinstance(v, datetime) else v
                                                    for k, v in facts.items() if v is not None}}
    expires = iso_z(datetime.now(timezone.utc) + NOTICE_TTL)
    for uid, email in recipients:
        extra = {"recipientEmail": email} if email else {}
        await enqueue_event(conn, topic=TOPIC_AUTH, kafka_key=org_id, event=build_event(
            "billing.notice", org_id, recipientUserId=uid, expiresAt=expires, **payload, **extra))
    log.info("billing_notice_queued", org_id=org_id, kind=kind, recipients=len(recipients))
    return True


async def notify_platform(conn: AsyncConnection, kind: str, dedup_key: str, org_id: str | None = None, **facts) -> bool:
    """Alert the platform owner (super-admin email). Email only — not a workspace
    user, so there is no bell notice. Always logged at error level as well."""
    if kind not in PLATFORM_KINDS:
        raise ValueError(f"unknown platform alert kind: {kind}")
    log.error("billing_platform_alert", kind=kind, org_id=org_id, dedup=str(dedup_key)[:80])
    to = settings.super_admin_email
    if not to:
        return False
    if org_id and not await _claim(conn, org_id, kind, dedup_key):
        return False
    oid = org_id or NIL_ORG
    name = None
    if org_id:
        name = (await conn.execute(text("SELECT name FROM orgs WHERE id=:o"), {"o": org_id})).scalar()
    await enqueue_event(conn, topic=TOPIC_AUTH, kafka_key=oid, event=build_event(
        "billing.notice", oid, kind=kind, orgName=name, recipientEmail=to,
        expiresAt=iso_z(datetime.now(timezone.utc) + NOTICE_TTL),
        **{k: v for k, v in facts.items() if v is not None}))
    return True
