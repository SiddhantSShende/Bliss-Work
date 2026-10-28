"""Pure Kafka-event-to-activity-row mapping.

Split out of `consumer.py` so the mapping table can be tested without a broker
or a database — nothing here touches the network or Postgres.
"""
from __future__ import annotations

import uuid
from datetime import datetime

from prometheus_client import Counter

from .event_map import MAPPINGS, detail_value_of, preview_of
from .ingest import ActivityRow, clamp_occurred_at
from .logging_setup import log

_MAX_ID_LEN = 128

# Events dropped because they can never be written, by reason. Unmapped event
# types are NOT counted: they are the majority of the traffic, not a fault.
SKIPPED = Counter(
    "telemetry_events_skipped_total",
    "Kafka events dropped as permanently unprocessable, by reason.",
    ["reason"],
)


def to_activity_row(event: object) -> ActivityRow | None:
    """Translate one domain event, or None when it is not mapped.

    Pure — no DB, no clock beyond the skew clamp — so the whole mapping table can
    be tested without a broker or a database.
    """
    if not isinstance(event, dict):
        return None
    mapping = MAPPINGS.get(str(event.get("type") or ""))
    if mapping is None:
        return None
    raw_org = _bounded(event.get("orgId"))
    raw_user = _bounded(event.get(mapping.actor_field))
    if not raw_org or not raw_user:
        return None
    # activity_events.org_id / user_id are `uuid` columns. Length-bounding is
    # not validation: a non-UUID id used to raise a DataError at insert time,
    # failing the whole batch on every redelivery. Skip the event instead.
    org_id = _uuid_or_none(raw_org)
    user_id = _uuid_or_none(raw_user)
    if org_id is None or user_id is None:
        _skip_invalid("orgId" if org_id is None else mapping.actor_field,
                      raw_org if org_id is None else raw_user, event)
        return None

    detail: dict[str, object] = {}
    if mapping.preview_field:
        preview = preview_of(event.get(mapping.preview_field))
        if preview:
            detail["preview"] = preview
    for detail_key, event_key in mapping.detail_fields:
        value = detail_value_of(event.get(event_key))
        if value is not None:
            detail[detail_key] = value

    return ActivityRow(
        org_id=org_id,
        user_id=user_id,
        occurred_at=clamp_occurred_at(_parse_ts(event.get("occurredAt")), source="server"),
        source="server",
        category=mapping.category,
        action=mapping.action,
        surface=mapping.surface,
        target_kind=mapping.target_kind,
        target_id=_bounded(event.get(mapping.target_field)) if mapping.target_field else None,
        detail=detail,
    )


def _uuid_or_none(value: object) -> str | None:
    """The canonical form of a UUID string, or None if it is not one."""
    try:
        return str(uuid.UUID(str(value)))
    except (AttributeError, TypeError, ValueError):
        return None


def _skip_invalid(field: str, value: object, event: dict) -> None:
    SKIPPED.labels(reason="id_not_a_uuid").inc()
    log.warning("event_id_not_a_uuid", field=field, value=str(value)[:_MAX_ID_LEN],
                event_id=str(event.get("eventId"))[:_MAX_ID_LEN])


def _bounded(value: object) -> str | None:
    """Ids arrive from other services, so they are trusted-ish — but never
    unbounded. A hostile or buggy producer must not be able to write a megabyte
    into an indexed column."""
    if not isinstance(value, str) or not value:
        return None
    return value[:_MAX_ID_LEN]


def _parse_ts(value: object) -> datetime | None:
    if not isinstance(value, str) or not value:
        return None
    try:
        return datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        return None


def _to_claimable(event: dict) -> tuple[ActivityRow, str] | None:
    """Map one event to (row, event_id), or None to skip it.

    Skipping covers three different things, all of them normal:

      * No eventId — it cannot be dedup-claimed, so it cannot be written safely.
      * An eventId that is not a UUID. `consumed_events.event_id` is a `uuid`
        column, so a malformed id used to raise a DataError that the loop
        counted as a handler failure and never committed: a poison message that
        blocked its own partition indefinitely. It is skipped now.
      * An event type this service does not record. The five subscribed topics
        carry far more than the timeline maps, so this is the MAJORITY of the
        traffic rather than an error.
    """
    event_id = event.get("eventId")
    if not event_id:
        return None
    try:
        uuid.UUID(str(event_id))
    except (AttributeError, TypeError, ValueError):
        SKIPPED.labels(reason="id_not_a_uuid").inc()
        log.warning("event_id_not_a_uuid", event_id=str(event_id)[:_MAX_ID_LEN])
        return None
    row = to_activity_row(event)
    if row is None:
        return None
    return row, str(event_id)
