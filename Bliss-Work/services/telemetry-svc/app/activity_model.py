"""The vocabulary and wire contract of the cursor-primary activity record.

Mirrors packages/shared/src/activity/{types,wire}.ts — the two must accept the
same values, and this side is the stricter one: it refuses what it does not
recognise (`extra="forbid"`), because the privacy promise of this record is
"timing and state tokens, nothing else", and the cheapest way to keep a client
from smuggling a coordinate or a window title into it is to have nowhere to put
one.
"""
from __future__ import annotations

from datetime import datetime, timezone
from typing import Literal
from uuid import UUID

from pydantic import BaseModel, ConfigDict, Field, field_validator, model_validator
from pydantic_core import PydanticCustomError

STATES = ("ACTIVE", "IDLE", "AWAY", "MEETING", "FOCUS", "DISCONNECTED", "UNKNOWN")
CLIENT_STATES = ("ACTIVE", "IDLE", "AWAY", "MEETING", "FOCUS")
# Most to least authoritative. The reconciler resolves conflicts in this order,
# per device; see reconcile.py.
SOURCES = ("cursor_primary", "legacy_os", "legacy_renderer", "server_derived")
EVIDENCE = ("pointer", "click", "scroll", "key", "os_idle", "meeting", "lock", "suspend", "break", "quit")
AWAY_REASONS = ("lock", "suspend", "break", "quit")
PLATFORMS = ("windows", "macos", "linux", "web")

MAX_BATCH = 200
MAX_DURATION_MS = 60 * 60_000
MAX_FUTURE_SKEW_MS = 5 * 60_000
MAX_AGE_MS = 7 * 24 * 60 * 60_000
# A difference between the sender's clock and ours smaller than this is network
# latency, not skew, and is left alone. Larger is corrected for (and recorded).
SKEW_CORRECTION_THRESHOLD_MS = 120_000


def _bad(code: str, message: str) -> PydanticCustomError:
    # PydanticCustomError, not ValueError: a ValueError lands in the error's `ctx`
    # as the exception object, which the 422 handler (errors.py) cannot serialise —
    # the client would get a 500 instead of the validation error. (Same reason
    # schemas._too_large exists.)
    return PydanticCustomError(code, message)


def _aware(value: datetime) -> datetime:
    if value.tzinfo is None:
        raise _bad("timestamp_offset", "timestamp must carry a UTC offset")
    return value.astimezone(timezone.utc)


class WireInterval(BaseModel):
    model_config = ConfigDict(extra="forbid")

    id: UUID
    state: Literal["ACTIVE", "IDLE", "AWAY", "MEETING", "FOCUS"]
    # A client may only ever claim to be the cursor engine. Legacy and
    # server-derived intervals are written by this service, from data it already
    # trusts to the degree it trusts any beacon.
    source: Literal["cursor_primary"]
    startedAt: datetime
    endedAt: datetime
    confidence: int = Field(ge=0, le=100)
    evidence: list[Literal[EVIDENCE]] = Field(default_factory=list, max_length=len(EVIDENCE))  # type: ignore[valid-type]
    taskId: UUID | None = None
    reason: Literal["lock", "suspend", "break", "quit"] | None = None

    _tz_start = field_validator("startedAt")(_aware)
    _tz_end = field_validator("endedAt")(_aware)

    @model_validator(mode="after")
    def _coherent(self) -> "WireInterval":
        if (self.state == "AWAY") != (self.reason is not None):
            raise _bad("away_reason", "reason is required for AWAY and forbidden otherwise")
        if self.state == "FOCUS" and self.taskId is None:
            raise _bad("focus_task", "FOCUS requires a taskId")
        if self.state not in ("FOCUS", "ACTIVE") and self.taskId is not None:
            raise _bad("task_state", "taskId is only meaningful on ACTIVE/FOCUS")
        return self


class IntervalBatch(BaseModel):
    model_config = ConfigDict(extra="forbid")

    deviceId: UUID
    batchId: UUID
    clientNow: datetime
    platform: Literal["windows", "macos", "linux", "web"]
    intervals: list[WireInterval] = Field(min_length=1, max_length=MAX_BATCH)

    _tz_now = field_validator("clientNow")(_aware)


class Rejection(BaseModel):
    id: str
    reason: str


class IntervalAck(BaseModel):
    accepted: int
    duplicates: int
    # Intervals that were stored as plain ACTIVE time because the person may not attribute time to the task
    # they named (not their organisation's, not assigned to them, or unverifiable).
    unattributed: list[str] = Field(default_factory=list)
    rejected: list[Rejection] = Field(default_factory=list)
    serverNow: str


class TrackingSettings(BaseModel):
    model_config = ConfigDict(extra="forbid")

    enabled: bool
    idleThresholdSeconds: int = Field(ge=60, le=3600)
