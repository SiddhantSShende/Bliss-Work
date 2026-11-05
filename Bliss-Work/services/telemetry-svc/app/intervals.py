"""Storing activity intervals: the cursor engine's own, and the ones this service
derives from the legacy beacon.

Two writers, one table, one rule: WRITING never decides who is right. Everything
valid is stored with its source and confidence; reconcile.py decides, at read
time, which observation counts for each instant. That keeps the precedence rules
in exactly one place, keeps history intact (a rule change reinterprets the same
rows rather than rewriting them), and means a legacy interval is never discarded
just because a better one exists today.

What this module DOES decide is whether an interval is believable enough to
store at all — see `validate`. The wall clock is the anchor: nothing may end in
the future, nothing may be older than the offline-recovery window, nothing may
be longer than an hour, and a sender whose clock disagrees with ours by more
than network latency is corrected, with the correction recorded on the row.
"""
from __future__ import annotations

import json
import uuid
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from zoneinfo import ZoneInfo

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from .activity_model import (
    MAX_AGE_MS,
    MAX_DURATION_MS,
    MAX_FUTURE_SKEW_MS,
    SKEW_CORRECTION_THRESHOLD_MS,
    IntervalAck,
    IntervalBatch,
    Rejection,
    TrackingSettings,
    WireInterval,
)
from .config import settings
from .logging_setup import log
from .task_check import allowed_tasks

# Fixed forever: changing it would change every derived id and break idempotency.
_NS = uuid.UUID("0b8f2c6e-7d5a-4c3e-9a41-5f2e8a1d7c90")

DEFAULT_SETTINGS = TrackingSettings(enabled=True, idleThresholdSeconds=300)


def interval_uuid(org_id: str, user_id: str, device_id: str | None, source: str, client_id: str) -> str:
    """Deterministic id: the same client interval always maps to the same row, and
    two tenants can never collide on a client-chosen id."""
    return str(uuid.uuid5(_NS, f"{org_id}:{user_id}:{device_id or '-'}:{source}:{client_id}"))


# ── Org settings ──────────────────────────────────────────────────────────────
async def get_settings(db: AsyncSession, org_id: str) -> TrackingSettings:
    row = (
        await db.execute(
            text(
                "SELECT interval_tracking_enabled, idle_threshold_seconds "
                "FROM org_tracking_settings WHERE org_id = :org"
            ),
            {"org": org_id},
        )
    ).first()
    if row is None:
        return DEFAULT_SETTINGS
    return TrackingSettings(enabled=bool(row[0]), idleThresholdSeconds=int(row[1]))


async def put_settings(db: AsyncSession, org_id: str, user_id: str, new: TrackingSettings) -> TrackingSettings:
    await db.execute(
        text(
            "INSERT INTO org_tracking_settings "
            "(org_id, interval_tracking_enabled, idle_threshold_seconds, updated_by, updated_at) "
            "VALUES (:org, :en, :idle, :by, now()) "
            "ON CONFLICT (org_id) DO UPDATE SET "
            "interval_tracking_enabled = EXCLUDED.interval_tracking_enabled, "
            "idle_threshold_seconds = EXCLUDED.idle_threshold_seconds, "
            "updated_by = EXCLUDED.updated_by, updated_at = now()"
        ),
        {"org": org_id, "en": new.enabled, "idle": new.idleThresholdSeconds, "by": user_id},
    )
    # A change to what is being recorded about people belongs in the operational
    # log with who made it, whatever else records it.
    log.warning(
        "tracking_settings_changed",
        org_id=org_id, by=user_id, enabled=new.enabled, idle_threshold_s=new.idleThresholdSeconds,
    )
    return new


def setting_changes(previous: TrackingSettings, new: TrackingSettings, actor_id: str, meta: dict) -> list[dict]:
    """One audit event per field that actually changed, in the shape auth-svc's
    /internal/audit/org-setting-events takes. eventId makes redelivery idempotent there."""
    out: list[dict] = []
    for setting, before, after in (
        ("activity.tracking_enabled", previous.enabled, new.enabled),
        ("activity.idle_threshold_seconds", previous.idleThresholdSeconds, new.idleThresholdSeconds),
    ):
        if before != after:
            out.append({"eventId": str(uuid.uuid4()), "actorId": actor_id, "setting": setting,
                        "previous": before, "new": after, **{k: v for k, v in meta.items() if v}})
    return out


# ── Validation ────────────────────────────────────────────────────────────────
def _ms(dt: datetime) -> int:
    return int(dt.timestamp() * 1000)


def clock_offset_ms(now: datetime, client_now: datetime) -> int:
    """How far the sender's clock is behind ours, or 0 if it's within latency."""
    off = _ms(now) - _ms(client_now)
    return 0 if abs(off) <= SKEW_CORRECTION_THRESHOLD_MS else off


def validate(iv: WireInterval, now: datetime, offset_ms: int) -> tuple[datetime, datetime] | str:
    """The corrected (start, end) if the interval is believable, else the reason it isn't."""
    # Meeting time is the SERVER's record (messaging-svc's call roster, meeting_sync.py).
    # A client has no authority over it: refused per interval, with a reason, so an older
    # client that still reports MEETING loses only those intervals and not the ACTIVE ones
    # that travelled in the same batch.
    if iv.state == "MEETING":
        return "meeting_server_authoritative"
    start = _ms(iv.startedAt) + offset_ms
    end = _ms(iv.endedAt) + offset_ms
    if end <= start:
        return "non_positive_duration"
    if end - start > MAX_DURATION_MS:
        return "duration_too_long"
    now_ms = _ms(now)
    if end > now_ms + MAX_FUTURE_SKEW_MS:
        return "ends_in_future"
    if start < now_ms - MAX_AGE_MS:
        return "too_old"
    return (
        datetime.fromtimestamp(start / 1000, tz=timezone.utc),
        datetime.fromtimestamp(end / 1000, tz=timezone.utc),
    )


_INSERT_INTERVAL = text(
    """
    INSERT INTO activity_intervals (
        id, org_id, user_id, device_id, session_id, source, state,
        started_at, ended_at, confidence, evidence, reason, task_id, platform, clock_offset_ms)
    VALUES (
        :id, :org, :uid, CAST(:dev AS uuid), CAST(:sid AS uuid), :source, :state,
        :s, :e, :conf, CAST(:ev AS text[]), :reason, CAST(:task AS uuid), :platform, :off)
    ON CONFLICT (id) DO NOTHING
    RETURNING id
    """
)

_COUNT_RECENT = text(
    "SELECT count(*) FROM activity_intervals "
    "WHERE org_id = :org AND user_id = :uid AND source = 'cursor_primary' AND received_at >= :since"
)

# A whole client batch in ONE statement. Row-by-row cost a round trip per interval
# (~0.9 ms each, so 180 ms for the 200-interval maximum, held inside the request);
# set-based it is one. Idempotency is unchanged: ids are deterministic and
# ON CONFLICT DO NOTHING reports only what actually landed.
_INSERT_BATCH = text(
    """
    INSERT INTO activity_intervals (
        id, org_id, user_id, device_id, session_id, source, state,
        started_at, ended_at, confidence, evidence, reason, task_id, platform, clock_offset_ms, auth_session_id)
    SELECT (r->>'id')::uuid, :org, :uid, CAST(:dev AS uuid), NULL, r->>'source', r->>'state',
           (r->>'s')::timestamptz, (r->>'e')::timestamptz, (r->>'conf')::int,
           ARRAY(SELECT jsonb_array_elements_text(r->'ev')), r->>'reason',
           (r->>'task')::uuid, :platform, :off, CAST(:asid AS uuid)
      FROM jsonb_array_elements(CAST(:rows AS jsonb)) AS r
    ON CONFLICT (id) DO NOTHING
    RETURNING id
    """
)


async def _ingest(
    db: AsyncSession, *, org_id: str, user_id: str, batch: IntervalBatch, now: datetime, auth_session_id: str | None
) -> IntervalAck:
    """Validate and store one batch from the cursor engine.

    Idempotent: a resent batch (the ack was lost) lands on the same deterministic
    ids and reports them as duplicates, so the client can delete its copy either way.
    Org switched off: everything is refused as a permanent rejection so the client
    drops its buffer instead of retrying forever.
    """
    ack_now = now.isoformat()
    cfg = await get_settings(db, org_id)
    if not cfg.enabled:
        return IntervalAck(
            accepted=0, duplicates=0, serverNow=ack_now,
            rejected=[Rejection(id=str(i.id), reason="tracking_disabled") for i in batch.intervals],
        )

    offset = clock_offset_ms(now, batch.clientNow)
    if abs(_ms(now) - _ms(batch.clientNow)) > MAX_AGE_MS:
        # A clock this far out can't be corrected into anything trustworthy.
        return IntervalAck(
            accepted=0, duplicates=0, serverNow=ack_now,
            rejected=[Rejection(id=str(i.id), reason="clock_unusable") for i in batch.intervals],
        )

    rejected: list[Rejection] = []
    device = str(batch.deviceId)
    rows: list[dict] = []
    ids: list[str] = []
    for iv in batch.intervals:
        verdict = validate(iv, now, offset)
        if isinstance(verdict, str):
            rejected.append(Rejection(id=str(iv.id), reason=verdict))
            continue
        start, end = verdict
        ids.append(str(iv.id))
        rows.append(
            {
                "id": str(interval_uuid(org_id, user_id, device, iv.source, str(iv.id))),
                "source": iv.source, "state": iv.state, "s": start.isoformat(), "e": end.isoformat(),
                "conf": iv.confidence, "ev": sorted(set(iv.evidence) - {"meeting"}), "reason": iv.reason,
                "task": str(iv.taskId) if iv.taskId else None,
            }
        )
    if rows:
        # Storage quota. Counted on received_at, not on the interval's own times: the
        # point is to bound what one token can make us STORE, and a client controls
        # the latter. Anything over is refused for good (the client drops it).
        used = int(await db.scalar(_COUNT_RECENT, {"org": org_id, "uid": user_id, "since": now - timedelta(days=1)}) or 0)
        room = max(0, settings.max_intervals_per_user_day - used)
        if len(rows) > room:
            rejected += [Rejection(id=i, reason="daily_quota") for i in ids[room:]]
            log.warning("interval_daily_quota_hit", used=used, offered=len(rows))
            rows = rows[:room]
    # A task id is a claim: ask the service that owns tasks. Not allowed → keep the time, drop the attribution.
    unattributed: list[str] = []
    named = {r["task"] for r in rows if r["task"]}
    if named:
        ok = await allowed_tasks(org_id, user_id, named)   # raises TaskCheckUnavailable → transient 503
        for r, iv_id in zip(rows, ids):
            if r["task"] and r["task"] not in ok:
                r["task"] = None
                if r["state"] == "FOCUS":
                    r["state"] = "ACTIVE"   # FOCUS means "on a task"; without one it is ordinary active time
                unattributed.append(iv_id)
    accepted = 0
    if rows:
        landed = await db.execute(
            _INSERT_BATCH,
            {"org": org_id, "uid": user_id, "dev": device, "platform": batch.platform,
             "off": offset, "rows": json.dumps(rows), "asid": auth_session_id},
        )
        accepted = len(landed.all())
    duplicates = len(rows) - accepted
    if offset:
        log.info("interval_clock_skew_corrected", offset_ms=offset, device_id=device)
    return IntervalAck(accepted=accepted, duplicates=duplicates, rejected=rejected, unattributed=unattributed, serverNow=ack_now)


_DEVICE_KNOWN = text("SELECT 1 FROM activity_devices WHERE org_id = :org AND user_id = :uid AND device_id = CAST(:dev AS uuid)")
_DEVICE_COUNT = text(
    "SELECT count(*) FROM activity_devices WHERE org_id = :org AND user_id = :uid AND last_seen_at > :since"
)
_DEVICE_UPSERT = text(
    """
    INSERT INTO activity_devices (org_id, user_id, device_id, platform)
    VALUES (:org, :uid, CAST(:dev AS uuid), :platform)
    ON CONFLICT (org_id, user_id, device_id) DO UPDATE SET last_seen_at = now(), platform = EXCLUDED.platform
    """
)
_COUNTERS_UPSERT = text(
    """
    INSERT INTO activity_ingest_counters (org_id, user_id, day, accepted, rejected, quota_hits)
    VALUES (:org, :uid, :day, :a, :r, :q)
    ON CONFLICT (org_id, user_id, day) DO UPDATE SET
        accepted = activity_ingest_counters.accepted + EXCLUDED.accepted,
        rejected = activity_ingest_counters.rejected + EXCLUDED.rejected,
        quota_hits = activity_ingest_counters.quota_hits + EXCLUDED.quota_hits
    """
)


async def _register_device(db: AsyncSession, org_id: str, user_id: str, batch: IntervalBatch, now: datetime) -> str | None:
    """Bind the device id to this person, and refuse a new one past the per-person cap.

    A device id is random and chosen by the client, so it proves nothing about a machine; what the
    server can do is bound how many one person may mint (otherwise ids are free and each is a fresh
    voice in the cross-device union) and remember which people use which id."""
    params = {"org": org_id, "uid": user_id, "dev": str(batch.deviceId), "platform": batch.platform}
    known = (await db.execute(_DEVICE_KNOWN, params)).first() is not None
    if not known:
        recent = int(await db.scalar(_DEVICE_COUNT, {"org": org_id, "uid": user_id, "since": now - timedelta(days=30)}) or 0)
        if recent >= settings.max_devices_per_user:
            return "device_limit"
    await db.execute(_DEVICE_UPSERT, params)
    return None


async def ingest_batch(
    db: AsyncSession, *, org_id: str, user_id: str, batch: IntervalBatch, now: datetime, auth_session_id: str | None = None
) -> IntervalAck:
    """Validate and store one batch, after binding its device and before counting the outcome.

    `auth_session_id` is the verified token's `sid`: the server-checked sign-in behind the claim.
    It is stored with each interval so a claim can be traced to a session the member can see."""
    if auth_session_id is not None:
        try:
            auth_session_id = str(uuid.UUID(auth_session_id))
        except ValueError:
            auth_session_id = None
    if not (await get_settings(db, org_id)).enabled:
        return await _ingest(db, org_id=org_id, user_id=user_id, batch=batch, now=now, auth_session_id=auth_session_id)

    refusal = await _register_device(db, org_id, user_id, batch, now)
    if refusal:
        ack = IntervalAck(
            accepted=0, duplicates=0, serverNow=now.isoformat(),
            rejected=[Rejection(id=str(i.id), reason=refusal) for i in batch.intervals],
        )
    else:
        ack = await _ingest(db, org_id=org_id, user_id=user_id, batch=batch, now=now, auth_session_id=auth_session_id)

    # What was accepted and refused, per person per day: a client that sends mostly garbage, or keeps
    # reaching the daily quota, shows up in the indicators even though none of it was stored.
    day = now.astimezone(ZoneInfo(settings.rollup_timezone)).date()
    await db.execute(
        _COUNTERS_UPSERT,
        {"org": org_id, "uid": user_id, "day": day, "a": ack.accepted + ack.duplicates, "r": len(ack.rejected),
         "q": sum(1 for r in ack.rejected if r.reason == "daily_quota") and 1},
    )
    return ack


# ── Legacy-derived intervals ─────────────────────────────────────────────────
@dataclass(frozen=True)
class Derived:
    source: str  # legacy_os | legacy_renderer
    state: str  # ACTIVE | IDLE
    start: datetime
    end: datetime
    confidence: int
    key: str  # stable per source observation: the idempotency seed


def legacy_from_counters(
    prev_seen: datetime | None, now: datetime, active_ms: int, idle_ms: int, key: str
) -> list[Derived]:
    """The legacy renderer's credited counters, laid out as intervals.

    The counters say HOW MUCH of the elapsed time was active and idle, not WHEN,
    so the credited active time is placed first and the idle time after it. That
    ordering is a reconstruction, which is why these carry low confidence and why
    they only ever fill instants the cursor engine did not observe. Totals are
    preserved exactly, and they are the server-credited ones (clamped to the
    elapsed time), never the client's raw claim.
    """
    span = active_ms + idle_ms
    if span <= 0:
        return []
    begin = prev_seen if prev_seen is not None else now - timedelta(milliseconds=span)
    out: list[Derived] = []
    cursor = begin
    if active_ms > 0:
        nxt = cursor + timedelta(milliseconds=active_ms)
        out.append(Derived("legacy_renderer", "ACTIVE", cursor, nxt, 30, f"{key}:a"))
        cursor = nxt
    if idle_ms > 0:
        nxt = cursor + timedelta(milliseconds=idle_ms)
        out.append(Derived("legacy_renderer", "IDLE", cursor, nxt, 30, f"{key}:i"))
    return out


def legacy_from_event(
    client_event_id: str | None, row_id: str, action: str, target_kind: str | None,
    occurred_at: datetime, duration_ms: int | None,
) -> Derived | None:
    """A desktop OS-tracker span (app.focus / os.idle) as an interval.

    These are the Windows tracker's own measurements — real, OS-derived, but
    blind to which window is being used for what — so they rank above the
    renderer's counters and below the cursor engine."""
    if not duration_ms or duration_ms <= 0:
        return None
    if action == "app.focus" and target_kind == "app":
        state, conf = "ACTIVE", 60
    elif action == "os.idle":
        state, conf = "IDLE", 70
    else:
        return None
    dur = min(int(duration_ms), MAX_DURATION_MS)
    return Derived(
        "legacy_os", state, occurred_at, occurred_at + timedelta(milliseconds=dur), conf,
        client_event_id or row_id,
    )


async def write_derived(
    db: AsyncSession, *, org_id: str, user_id: str, device_id: str | None,
    session_id: str | None, platform: str | None, derived: list[Derived],
) -> int:
    """Store legacy-derived intervals. Gated by the caller on the org switch."""
    written = 0
    for d in derived:
        if d.end <= d.start:
            continue
        landed = await db.execute(
            _INSERT_INTERVAL,
            {
                "id": interval_uuid(org_id, user_id, device_id, d.source, d.key),
                "org": org_id, "uid": user_id, "dev": device_id, "sid": session_id,
                "source": d.source, "state": d.state, "s": d.start, "e": d.end,
                "conf": d.confidence,
                "ev": ["os_idle"] if d.source == "legacy_os" else [],
                "reason": None, "task": None, "platform": platform, "off": 0,
            },
        )
        if landed.first() is not None:
            written += 1
    return written
