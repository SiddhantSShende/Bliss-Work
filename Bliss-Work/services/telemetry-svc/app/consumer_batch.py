"""Low-level helpers for classifying and claiming Kafka-sourced events.

Split out of `consumer.py`: these are the pieces that reason about Postgres
error codes and dedup-claims, independent of the consume loop itself.
"""
from __future__ import annotations

import json

from sqlalchemy import text
from sqlalchemy.exc import DBAPIError

from .ingest import _is_missing_partition
from .logging_setup import log


def _is_permanent_db_error(exc: BaseException) -> bool:
    """True when Postgres rejected the event's VALUES, so no retry can succeed.

    SQLAlchemy's `DataError` class is not usable for this: with the asyncpg
    driver a bad uuid (client-side encode error, SQLSTATE 22000), an `invalid
    input syntax` (22P02) or an embedded NUL (22021) all surface as a bare
    `DBAPIError`, so the SQLSTATE class is read instead — 22 = data exception,
    23 = integrity constraint violation. Everything else (08 connection, 40
    deadlock, 53 resources, 57 statement timeout) is transient and keeps being
    retried. "no partition of relation" is a 23514 too, but it is a missing
    partition (infrastructure), not a bad event, so it stays transient.
    """
    if not isinstance(exc, DBAPIError) or _is_missing_partition(exc):
        return False
    state = getattr(exc.orig, "sqlstate", None) or getattr(exc.orig, "pgcode", None)
    return isinstance(state, str) and state[:2] in ("22", "23")


def _sqlstate(exc: BaseException) -> str | None:
    orig = getattr(exc, "orig", None)
    return getattr(orig, "sqlstate", None) or getattr(orig, "pgcode", None)


def _deserialize_event(value: bytes) -> dict | list | None:
    """Keep malformed Kafka records skippable instead of failing fetch."""
    try:
        return json.loads(value.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        log.warning("malformed_kafka_event_skipped")
        return None


async def _claim_many(db, event_ids: list[str]) -> set[str]:
    """Claim many events in ONE statement; return the ids this process won.

    Replaces a per-event INSERT that caught IntegrityError and called
    `db.rollback()` on a duplicate. That rollback is precisely why the old
    helper could not just be called in a loop inside one transaction: a single
    duplicate anywhere in the batch would have discarded the whole batch's work,
    including the transaction-local RLS GUC the caller sets first.
    `ON CONFLICT DO NOTHING` has no such side effect, and RETURNING says exactly
    which ids were new.

    DISTINCT because one fetch can legitimately carry the same event twice (a
    producer retry). Without it the value appears twice in the INSERT, is
    returned once, and the RETURNING set — which is what decides whether the row
    gets written — would be ambiguous about the second copy.
    """
    if not event_ids:
        return set()
    result = await db.execute(
        text(
            "INSERT INTO consumed_events (event_id) "
            "SELECT DISTINCT unnest(CAST(:eids AS uuid[])) "
            "ON CONFLICT DO NOTHING "
            "RETURNING event_id::text"
        ),
        {"eids": event_ids},
    )
    return {str(row[0]) for row in result}
