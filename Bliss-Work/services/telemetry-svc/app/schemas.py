"""Request/response models. Mirrors the zod DTOs in packages/shared."""
from __future__ import annotations

from typing import Literal

from pydantic import BaseModel, Field, field_validator, model_validator
from pydantic_core import PydanticCustomError

PresenceState = Literal["online", "idle", "offline"]
Source = Literal["server", "web", "desktop", "extension", "mobile"]

# Bounds on a client beacon's free-form `detail`. Real clients send a handful of
# short keys (a filename capped at 255 chars, a couple of ids, a route), so these
# leave several times that much headroom while still making "park arbitrary data
# in the telemetry store" cost a request per 32 KiB instead of 1 MiB (the request
# body cap) at the 120 requests/minute the endpoint allows. Exceeding any of them
# rejects the batch (422), like every other field bound on this schema.
DETAIL_MAX_KEYS = 16
DETAIL_MAX_KEY_CHARS = 64
DETAIL_MAX_VALUE_CHARS = 1024
DETAIL_MAX_EVENT_BYTES = 4096  # UTF-8 size of all keys + values of ONE event
DETAIL_MAX_BATCH_BYTES = 32 * 1024  # ... summed over one beacon's events


def _too_large(what: str, limit: int) -> PydanticCustomError:
    # PydanticCustomError, not ValueError: a ValueError lands in the error's
    # `ctx` as the exception object, which the 422 handler (errors.py) cannot
    # serialise — the client would get a 500 instead of the validation error.
    return PydanticCustomError("detail_too_large", "detail {what} exceeds {limit}", {"what": what, "limit": limit})


def _detail_bytes(detail: dict[str, str] | None) -> int:
    if not detail:
        return 0
    return sum(len(k.encode("utf-8")) + len(v.encode("utf-8")) for k, v in detail.items())


# ── Ingest ────────────────────────────────────────────────────────────────────
class BeaconEvent(BaseModel):
    """One client-reported activity event.

    Every field a client can set is bounded here. This endpoint is the only
    unauthenticated-by-content write path in the product — the JWT proves WHO is
    writing, but not that what they write is true — so nothing arrives unbounded
    and nothing arrives un-clamped.
    """

    action: str = Field(min_length=1, max_length=64)
    category: str = Field(default="navigation", max_length=32)
    occurredAt: str | None = Field(default=None, max_length=40)
    surface: str | None = Field(default=None, max_length=32)
    targetKind: str | None = Field(default=None, max_length=32)
    targetId: str | None = Field(default=None, max_length=128)
    durationMs: int | None = Field(default=None, ge=0, le=86_400_000)
    # Encrypted at rest. Bounded hard: this is the one free-form field, and an
    # unbounded one would let a client turn the telemetry store into free
    # storage — or into a place to park data that outlives its own retention.
    detail: dict[str, str] | None = None
    # Generated once by the client when the event is first queued, preserved
    # across a re-queue-and-retry, so a retried beacon collapses this row into
    # a no-op (migration 0006) instead of a duplicate. Optional: absent from
    # an older client.
    clientEventId: str | None = Field(default=None, min_length=1, max_length=64)

    @field_validator("detail")
    @classmethod
    def _bound_detail(cls, detail: dict[str, str] | None) -> dict[str, str] | None:
        if detail is None:
            return detail
        if len(detail) > DETAIL_MAX_KEYS:
            raise _too_large("key count", DETAIL_MAX_KEYS)
        for key, value in detail.items():
            if len(key) > DETAIL_MAX_KEY_CHARS:
                raise _too_large("key length (characters)", DETAIL_MAX_KEY_CHARS)
            if len(value) > DETAIL_MAX_VALUE_CHARS:
                raise _too_large("value length (characters)", DETAIL_MAX_VALUE_CHARS)
        if _detail_bytes(detail) > DETAIL_MAX_EVENT_BYTES:
            raise _too_large("size per event (bytes)", DETAIL_MAX_EVENT_BYTES)
        return detail


class Beacon(BaseModel):
    """A batch flushed by one client instance.

    Batched rather than per-event because a beacon fires on every route change
    and every 60s heartbeat; one request per event would multiply request volume
    by an order of magnitude for no extra information.
    """

    sessionId: str | None = Field(default=None, max_length=36)
    source: Literal["web", "desktop"] = "web"
    activeMs: int = Field(default=0, ge=0, le=86_400_000)
    idleMs: int = Field(default=0, ge=0, le=86_400_000)
    # Set on the last flush of a session (pagehide / explicit sign-out) so the
    # session closes precisely instead of waiting for the sweeper.
    ended: bool = False
    events: list[BeaconEvent] = Field(default_factory=list, max_length=100)
    # Identifies THIS BATCH's activeMs/idleMs delta — distinct from each
    # event's own clientEventId above. Generated once per flush attempt and
    # reused verbatim if that exact attempt is retried (see
    # telemetryQueue.ts's pendingRetry), never regenerated for a retry and
    # never reused across two different batches. See migrations/
    # 0009_beacon_batch_idempotency.sql: without this, activeMs/idleMs has no
    # way to tell "the same 30s resent because the ack was lost" apart from
    # "a genuinely new 30s", and a retry silently double-counted it. Optional:
    # absent from an older client, which is simply never deduped here.
    clientEventId: str | None = Field(default=None, min_length=1, max_length=64)
    # The install / browser profile sending this beacon (the same id the cursor
    # engine puts on /telemetry/intervals). It lets the server resolve this
    # beacon's legacy-derived intervals against cursor intervals from the SAME
    # device. Optional: absent from an older client, whose intervals are then
    # resolved per session instead.
    deviceId: str | None = Field(default=None, max_length=36)

    @field_validator("deviceId")
    @classmethod
    def _canonical_device_id(cls, value: str | None) -> str | None:
        if value is None:
            return value
        import uuid

        try:
            return str(uuid.UUID(value))
        except ValueError:
            # PydanticCustomError for the reason given on _too_large.
            raise PydanticCustomError("device_id", "deviceId must be a UUID") from None

    @field_validator("sessionId")
    @classmethod
    def _canonical_session_id(cls, value: str | None) -> str | None:
        if value is None:
            return value
        import uuid

        try:
            return str(uuid.UUID(value))
        except ValueError as exc:
            raise ValueError("sessionId must be a UUID") from exc

    @model_validator(mode="after")
    def _bound_batch_detail(self) -> "Beacon":
        if sum(_detail_bytes(e.detail) for e in self.events) > DETAIL_MAX_BATCH_BYTES:
            raise _too_large("size per beacon (bytes)", DETAIL_MAX_BATCH_BYTES)
        return self


class BeaconAck(BaseModel):
    sessionId: str
    accepted: int


# ── Read models ───────────────────────────────────────────────────────────────
class MemberActivityDTO(BaseModel):
    """One row of the admin roster: is this person here, and how much today."""

    userId: str
    state: PresenceState
    lastSeenAt: str | None = None
    lastLoginAt: str | None = None
    lastLogoutAt: str | None = None
    todayActiveMs: int = 0
    last7dActiveMs: int = 0
    sessionsToday: int = 0


class TimelineEntry(BaseModel):
    id: str
    occurredAt: str
    source: Source
    category: str
    action: str
    surface: str | None = None
    targetKind: str | None = None
    targetId: str | None = None
    durationMs: int | None = None
    detail: dict[str, str] | None = None


class TimelinePage(BaseModel):
    entries: list[TimelineEntry]
    nextCursor: str | None = None


class SessionDTO(BaseModel):
    id: str
    source: str
    deviceLabel: str
    startedAt: str
    lastSeenAt: str
    endedAt: str | None = None
    endReason: str | None = None
    activeMs: int = 0
    idleMs: int = 0
    ipPrefix: str | None = None


class SessionPage(BaseModel):
    sessions: list[SessionDTO]
    nextCursor: str | None = None


class DayBucket(BaseModel):
    day: str
    activeMs: int = 0
    idleMs: int = 0
    onlineMs: int = 0
    sessions: int = 0
    events: int = 0
    # ── Reconciled days only (additive; 0 / "legacy" otherwise) ────────────────
    # Time at the machine's lock screen, asleep, or on a declared break.
    awayMs: int = 0
    # Time in a meeting, whether or not the person was also interacting.
    meetingMs: int = 0
    # The part of activeMs that was spent on a declared task. The remainder is
    # simply "active, not attributed" — never presented as unproductive.
    taskActiveMs: int = 0
    # Time a client was connected but nothing observed what the person was doing.
    unknownMs: int = 0
    # "reconciled": every figure on this day is the deduplicated cursor-primary
    # result (see app/reconcile.py). "legacy": the pre-reconciliation counters,
    # exactly as they were recorded.
    measurement: str = "legacy"


class NamedCount(BaseModel):
    key: str
    label: str = ""
    valueMs: int = 0
    count: int = 0


class SourceShare(BaseModel):
    """How much of the reconciled time each source is responsible for. A
    transparency aid for reading the numbers, not a quality score."""

    source: str  # cursor_primary | legacy_os | legacy_renderer | server_derived | legacy_unreconciled
    activeMs: int = 0
    idleMs: int = 0
    awayMs: int = 0
    # Sitting in a meeting without interacting (not the same as DayBucket.meetingMs).
    meetingRestMs: int = 0
    unknownMs: int = 0


class AnomalyIndicator(BaseModel):
    """A pattern in the reported data that deserves a human look. A flag about the DATA, never a
    finding about a person, and never a claim that anyone was or was not present: see app/anomaly.py."""

    code: str
    level: str  # 'info' | 'review'
    days: int  # how many days in the range showed it
    value: int  # the largest value seen (milliseconds for time-based codes, otherwise a count)


class DaySlots(BaseModel):
    """One stored day's ACTIVE time in real 30-minute slots (member summary only).

    Slot i covers the instants [startsAt + i*30min, startsAt + (i+1)*30min). A viewer converts those
    instants to its own zone; nothing here is local to anyone.
    """

    date: str  # the stored day (YYYY-MM-DD in SummaryDTO.timeZone)
    startsAt: str  # UTC instant (ISO-8601, Z) at which slot 0 begins
    # Active ms per slot (48 on an ordinary UTC day). None = NOT MEASURED: a legacy day, or a reconciled
    # day written before slot support. Never a copy of an hourly value.
    activeSlots: list[int] | None = None
    measurement: str = "legacy"  # "reconciled" | "legacy"


class SummaryDTO(BaseModel):
    userId: str
    from_: str = Field(alias="from")
    to: str
    timeZone: str = "UTC"
    totalActiveMs: int = 0
    totalIdleMs: int = 0
    totalOnlineMs: int = 0
    sessions: int = 0
    events: int = 0
    totalAwayMs: int = 0
    totalMeetingMs: int = 0
    totalTaskActiveMs: int = 0
    # Active time with no task attached, over reconciled days only.
    totalUnattributedActiveMs: int = 0
    totalUnknownMs: int = 0
    # "reconciled" | "mixed" | "legacy": whether the days in this range are all
    # reconciled, some, or none. Active time is application activity — evidence
    # that someone was interacting — not a measure of productivity.
    measurement: str = "legacy"
    sourceBreakdown: list[SourceShare] = Field(default_factory=list)
    anomalies: list[AnomalyIndicator] = Field(default_factory=list)
    # Active ms per task id (an id only: titles are encrypted in task-svc).
    byTask: list[NamedCount] = Field(default_factory=list)
    days: list[DayBucket] = Field(default_factory=list)
    bySurface: list[NamedCount] = Field(default_factory=list)
    byAction: list[NamedCount] = Field(default_factory=list)
    # Desktop foreground applications, most used first (member summary only).
    topApps: list[NamedCount] = Field(default_factory=list)
    # 7 x 24 grid of active ms, Monday-first, in the rollup timezone (UTC in production — NOT viewer-local;
    # kept for existing consumers). A viewer that shows clock hours uses dailySlots.
    hourly: list[list[int]] = Field(default_factory=list)
    bucketSizeMinutes: int = 30
    bucketBasis: str = "UTC"
    # Real 30-minute slots per stored day (member summary only; empty for the org-wide summary).
    dailySlots: list[DaySlots] = Field(default_factory=list)

    model_config = {"populate_by_name": True}


class OrgSummaryDTO(BaseModel):
    from_: str = Field(alias="from")
    to: str
    members: list[SummaryDTO] = Field(default_factory=list)
    days: list[DayBucket] = Field(default_factory=list)

    model_config = {"populate_by_name": True}


class ExportRow(BaseModel):
    """One flat row for the .xlsx export. Names are resolved client-side from the
    directory — this service holds no names."""

    userId: str
    day: str
    activeMs: int = 0
    idleMs: int = 0
    onlineMs: int = 0
    sessions: int = 0
    events: int = 0
    firstSeenAt: str | None = None
    lastSeenAt: str | None = None
    topSurface: str | None = None
    awayMs: int = 0
    meetingMs: int = 0
    taskActiveMs: int = 0
    measurement: str = "legacy"
