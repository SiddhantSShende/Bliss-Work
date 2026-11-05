"""What the Owner is told about their organization's scheduled deletion.

Three events on the existing auth.events stream, consumed by notification-svc
(in-app) and email-worker (email), both of which already own dedup, retry and
dead-lettering for this stream:

  org.delete_requested   the Owner scheduled it            (routes/org_lifecycle.py)
  org.delete_cancelled   the Owner cancelled it            (routes/org_lifecycle.py)
  org.delete_expiring    the grace period ends within 48 h (warn_expiring, below)

The events carry `ownerUserId` and `ownerEmail`. The email address is PII, so it
is stripped before Kafka and redacted from the stored outbox row after
`expiresAt` (events/poller.py, jobs/redact_expired_secrets.py); email-worker
fetches it over the authenticated internal endpoint. Consumers only READ these
events: nothing downstream can change ownership, the grace period or whether a
deletion proceeds.
"""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

from sqlalchemy import text

from . import service
from .dates import iso_z
from .db import engine
from .events.outbox import TOPIC_AUTH, build_event, enqueue_event
from .logging_config import log

NOTICE_TTL = timedelta(days=7)  # how long the Owner's email stays in the outbox row
WARN_WINDOW_SECONDS = 48 * 3600


async def owner_notice_fields(conn, org_id: str, owner_id: str | None) -> dict:
    """The recipient fields every deletion notice carries. `conn` must be scoped
    to the org (or hold the bypass), as the user row is read through RLS."""
    name = (await conn.execute(text("SELECT name FROM orgs WHERE id = :o"), {"o": org_id})).scalar()
    fields: dict = {
        "ownerUserId": owner_id,
        "orgName": name,
        "expiresAt": iso_z(datetime.now(timezone.utc) + NOTICE_TTL),
    }
    if owner_id:
        dto = await service.user_dto(conn, owner_id)
        if dto is not None and dto.email:
            fields["ownerEmail"] = dto.email
    return fields


async def warn_expiring(*, dry_run: bool = False) -> int:
    """Emit one org.delete_expiring per scheduled deletion that ends within 48 h.

    Stamping `delete_warned_at` and enqueuing the event are one transaction, so
    a deletion is warned about exactly once (cancel clears the stamp). An org
    with no Owner on record still gets the event with `ownerUserId` null; the
    consumers then fall back to informing its admins. Returns how many orgs.
    """
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rows = (
            await conn.execute(
                text(
                    "SELECT id, owner_user_id, purge_after FROM orgs "
                    "WHERE deleted_at IS NULL AND purge_after IS NOT NULL "
                    "  AND purge_after > now() "
                    "  AND purge_after <= now() + make_interval(secs => :w) "
                    "  AND delete_warned_at IS NULL "
                    "ORDER BY purge_after FOR UPDATE SKIP LOCKED"
                ),
                {"w": WARN_WINDOW_SECONDS},
            )
        ).all()
        if dry_run:
            return len(rows)
        for r in rows:
            org_id = str(r.id)
            await conn.execute(
                text("UPDATE orgs SET delete_warned_at = now() WHERE id = :o"), {"o": org_id}
            )
            owner = str(r.owner_user_id) if r.owner_user_id else None
            await enqueue_event(
                conn,
                topic=TOPIC_AUTH,
                kafka_key=org_id,
                event=build_event(
                    "org.delete_expiring",
                    org_id,
                    purgeAfter=iso_z(r.purge_after),
                    **await owner_notice_fields(conn, org_id, owner),
                ),
            )
            log.warning("org_delete_expiring_notice", org_id=org_id, purge_after=iso_z(r.purge_after))
    return len(rows)
