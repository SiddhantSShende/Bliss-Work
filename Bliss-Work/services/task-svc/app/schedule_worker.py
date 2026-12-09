from __future__ import annotations

import asyncio
import calendar
import time
import uuid
from datetime import datetime, timedelta, timezone
from typing import Any

import uuid6
from fastapi import HTTPException
from sqlalchemy import text

from .db import set_bypass_rls, session
from .logging_setup import log
from .auth import _authz_guard
from .deadlines import resolve_deadline, rule_from_row
from .routes.tasks_write import (
    ChannelOrigin,
    _insert_task_assignees,
    _insert_task_channels,
    _resolve_channel_members,
)
from .projects import sync_assignees_to_project_channel
from .routes.helpers import resolve_username
from crypto import cryptor


POLL_SECONDS = 1.0
BATCH_SIZE = 50

# A schedule that cannot run RIGHT NOW (its channel members cannot be fetched, it
# has nobody left to assign, or materializing it raised) is parked for this long
# and skipped by the claim query. Without that, it stays the oldest due row, is
# claimed first on every poll and ends the batch — so one stuck schedule starves
# every schedule behind it. Parking changes nothing persistent: the schedule stays
# ACTIVE (still listed, still cancellable) and is simply retried after the delay.
# In memory on purpose: a restart or another replica retries sooner, which is
# harmless.
PARK_SECONDS = 60.0
RECURRENCE_GRACE = timedelta(hours=1)
_parked_until: dict[str, float] = {}
_PARKED = object()  # _claim_due_schedule's "this one was parked; carry on" result


def _park(schedule_id: object) -> None:
    _parked_until[str(schedule_id)] = time.monotonic() + PARK_SECONDS


def _parked_ids() -> list[str]:
    now = time.monotonic()
    for schedule_id in [i for i, until in _parked_until.items() if until <= now]:
        del _parked_until[schedule_id]
    return list(_parked_until)


def _month_add(value: datetime, months: int) -> tuple[int, int]:
    month_index = value.year * 12 + value.month - 1 + months
    return month_index // 12, month_index % 12 + 1


def _monthly_day(value: datetime, day: int, months: int) -> datetime | None:
    year, month = _month_add(value, months)
    if day > calendar.monthrange(year, month)[1]:
        return None
    return value.replace(year=year, month=month, day=day)


def _monthly_weekday(value: datetime, ordinal: int, weekday: int, months: int) -> datetime | None:
    year, month = _month_add(value, months)
    first = value.replace(year=year, month=month, day=1)
    delta = (weekday - first.weekday()) % 7
    day = 1 + delta + (ordinal - 1) * 7
    if day > calendar.monthrange(year, month)[1]:
        return None
    return first.replace(day=day)


def next_occurrence(
    current: datetime,
    *,
    start_at: datetime,
    frequency: str,
    interval: int,
    weekdays: list[int],
    monthly_rule: str | None,
    monthly_day: int | None,
    monthly_ordinal: int | None,
    monthly_weekday: int | None,
) -> datetime | None:
    if frequency == "DAILY":
        return current + timedelta(days=interval)
    if frequency == "MONTHLY":
        months = interval
        while months <= interval * 1200:
            candidate = (
                _monthly_day(current, monthly_day, months)
                if monthly_rule == "DAY_OF_MONTH" and monthly_day is not None
                else _monthly_weekday(current, monthly_ordinal, monthly_weekday, months)
                if monthly_rule == "WEEKDAY_PATTERN" and monthly_ordinal is not None and monthly_weekday is not None
                else None
            )
            if candidate is not None and candidate > current:
                return candidate
            months += interval
        return None

    # Weekly rules are anchored to the week containing the original start.
    anchor_monday = (start_at - timedelta(days=start_at.weekday())).date()
    for day_offset in range(1, 7 * (interval * 1200 + 1)):
        candidate = current + timedelta(days=day_offset)
        week_delta = ((candidate.date() - anchor_monday).days // 7)
        if week_delta >= 0 and week_delta % interval == 0 and candidate.weekday() in weekdays:
            return candidate
    return None


def first_occurrence(
    start_at: datetime,
    *,
    frequency: str,
    weekdays: list[int],
    monthly_rule: str | None,
    monthly_day: int | None,
    monthly_ordinal: int | None,
    monthly_weekday: int | None,
) -> datetime | None:
    if frequency == "WEEKLY":
        for offset in range(7):
            candidate = start_at + timedelta(days=offset)
            if candidate.weekday() in weekdays:
                return candidate
        return None
    if frequency == "MONTHLY":
        if monthly_rule == "DAY_OF_MONTH" and monthly_day == start_at.day:
            return start_at
        if monthly_rule == "WEEKDAY_PATTERN":
            month_candidate = _monthly_weekday(start_at, int(monthly_ordinal), int(monthly_weekday), 0)
            if month_candidate is not None and month_candidate >= start_at:
                return month_candidate
        # A month may not contain the requested day (the 31st; a 5th Monday). Search
        # forward like next_occurrence does instead of giving up: returning None here
        # left the schedule at the head of the claim queue forever (see _materialize).
        for months_ahead in range(1, 49):
            month_candidate = (
                _monthly_day(start_at, int(monthly_day), months_ahead)
                if monthly_rule == "DAY_OF_MONTH" and monthly_day is not None
                else _monthly_weekday(start_at, int(monthly_ordinal), int(monthly_weekday), months_ahead)
                if monthly_rule == "WEEKDAY_PATTERN" and monthly_ordinal is not None and monthly_weekday is not None
                else None
            )
            if month_candidate is not None:
                return month_candidate
            if not (
                (monthly_rule == "DAY_OF_MONTH" and monthly_day is not None)
                or (monthly_rule == "WEEKDAY_PATTERN" and monthly_ordinal is not None and monthly_weekday is not None)
            ):
                break  # no usable rule: another month will not help
        return None
    return start_at


def _latest_due_occurrence(
    current: datetime,
    *,
    now: datetime,
    start_at: datetime,
    frequency: str,
    interval: int,
    weekdays: list[int],
    monthly_rule: str | None,
    monthly_day: int | None,
    monthly_ordinal: int | None,
    monthly_weekday: int | None,
) -> tuple[datetime, datetime | None]:
    """Return the latest due occurrence and its successor, skipping backlog."""
    latest = current
    following = next_occurrence(
        latest,
        start_at=start_at,
        frequency=frequency,
        interval=interval,
        weekdays=weekdays,
        monthly_rule=monthly_rule,
        monthly_day=monthly_day,
        monthly_ordinal=monthly_ordinal,
        monthly_weekday=monthly_weekday,
    )
    while following is not None and following <= now:
        latest = following
        following = next_occurrence(
            latest,
            start_at=start_at,
            frequency=frequency,
            interval=interval,
            weekdays=weekdays,
            monthly_rule=monthly_rule,
            monthly_day=monthly_day,
            monthly_ordinal=monthly_ordinal,
            monthly_weekday=monthly_weekday,
        )
    return latest, following


async def _resolve_targets(row: Any) -> tuple[list[str], list[str], ChannelOrigin]:
    """Who this occurrence goes to, and which of its channels still exist.

    The named people plus the CURRENT members of every channel that can still be
    resolved, each person once. A channel messaging-svc answers 404 for — deleted,
    or the sender is no longer in it — is skipped and logged: it contributes no
    members and is not attached to the occurrence, but stays on the schedule, so
    a later occurrence picks it up again if it becomes resolvable. Any other
    failure (messaging-svc down) is raised, never skipped: dropping recipients
    because of an outage would be silent data loss, so the schedule is parked and
    retried whole instead.

    A schedule written before 012 has only the legacy single channel_id.

    Also returns a channel-origin map (see tasks_write.ChannelOrigin), same
    named-intent-wins / first-channel-wins rules as _resolve_recipients, so the
    materialized occurrence's task.assigned events can carry the same
    channel attribution a freshly-created task's would.
    """
    org_id, sender_id = str(row.org_id), str(row.sender_id)
    declared = [str(value) for value in (row.channel_ids or [])] or (
        [str(row.channel_id)] if row.channel_id is not None else []
    )
    recipients = [str(value) for value in (row.assignee_ids or [])]
    # row.assignee_ids elements come back from asyncpg as its own UUID type
    # (not str) for a native uuid[] column — str() them first, same as
    # `recipients` above, before handing them to uuid.UUID().
    named_canonical = {str(uuid.UUID(r)) for r in recipients}
    live: list[str] = []
    channel_origin: ChannelOrigin = {}
    for channel_id in declared:
        try:
            members, channel_name = await _resolve_channel_members(channel_id, org_id, sender_id)
        except HTTPException as exc:
            if exc.status_code != 404:
                raise
            log.warning(
                "task_schedule_channel_unresolvable",
                schedule_id=str(row.id),
                channel_id=channel_id,
            )
            continue
        live.append(channel_id)
        for member_id in members:
            canonical = str(uuid.UUID(member_id))
            if canonical not in named_canonical and canonical not in channel_origin:
                channel_origin[canonical] = (channel_id, channel_name)
        recipients.extend(members)
    # Canonical UUIDs: the two sources spell them differently, and task_assignees
    # is keyed (task_id, assignee_id) — see tasks_write._resolve_recipients.
    deduped = list(dict.fromkeys(str(uuid.UUID(r)) for r in recipients))
    return deduped, live, channel_origin


async def _claim_due_schedule() -> object | None:
    # Suspended organizations (AEIV subscription lapsed) get no new scheduled tasks; the
    # schedules stay due and resume on renewal. Excluded IN the query so their backlog
    # cannot crowd healthy organizations out of the batch.
    suspended = await _authz_guard.suspended_orgs()
    async with session() as db:
        await set_bypass_rls(db)
        row = (
            await db.execute(
                text(
                    "SELECT s.id, s.org_id, s.sender_id, s.title_enc, s.description_enc, "
                    "s.channel_id, s.channel_ids, s.assignee_ids, s.project_id, "
                    "p.channel_id AS project_channel_id, s.kind, s.scheduled_for, s.start_at, "
                    "s.frequency, s.frequency_interval, s.weekdays, s.monthly_rule, "
                    "s.monthly_day, s.monthly_ordinal, s.monthly_weekday, s.end_condition, "
                    "s.end_at, s.occurrence_limit, s.occurrence_count, s.next_run_at, "
                    "s.deadline_at, s.deadline_kind, s.deadline_amount, s.deadline_unit, "
                    "s.deadline_time, s.deadline_tz "
                    "FROM task_schedules s "
                    "LEFT JOIN projects p ON p.id = s.project_id AND p.org_id = s.org_id "
                    "WHERE s.status = 'ACTIVE' AND s.next_run_at <= now() "
                    "AND s.id <> ALL(CAST(:parked AS uuid[])) "
                    "AND s.org_id <> ALL(CAST(:suspended AS uuid[])) "
                    "ORDER BY s.next_run_at, s.id LIMIT 1 FOR UPDATE OF s SKIP LOCKED"
                ),
                {"parked": _parked_ids(), "suspended": suspended},
            )
        ).first()
        if row is None:
            await db.rollback()
            return None
        try:
            return await _materialize(db, row)
        except Exception:
            # Nothing of this occurrence is persisted (one transaction), and the
            # schedule must not block the ones behind it.
            await db.rollback()
            _park(row.id)
            log.exception("task_schedule_materialization_failed", schedule_id=str(row.id))
            return _PARKED


async def _materialize(db: Any, row: Any) -> object | None:
    """Turn one claimed, due schedule into a task occurrence (the transaction is
    the caller's). Returns the schedule id once materialized, None when the run
    only moved a recurring schedule to its real first occurrence, or _PARKED."""
    run_at = row.next_run_at
    next_run: datetime | None = None
    if row.kind == "RECURRING" and row.occurrence_count == 0:
        run_at = first_occurrence(
            row.start_at,
            frequency=row.frequency,
            weekdays=[int(day) for day in (row.weekdays or [])],
            monthly_rule=row.monthly_rule,
            monthly_day=row.monthly_day,
            monthly_ordinal=row.monthly_ordinal,
            monthly_weekday=row.monthly_weekday,
        )
        if run_at is None:
            # No occurrence can be computed (unusable recurrence rule). Leaving the row
            # as it was would make it the oldest due row, claimed first on every poll,
            # and run_due_schedules_once would stop on it: park it like any other
            # schedule that cannot run now, so the ones behind it still fire.
            await db.rollback()
            _park(row.id)
            log.error("task_schedule_no_first_occurrence", schedule_id=str(row.id))
            return _PARKED
        if run_at > row.next_run_at:
            await db.execute(
                text("UPDATE task_schedules SET next_run_at = :next_run, updated_at = now() WHERE id = :id"),
                {"next_run": run_at, "id": row.id},
            )
            await db.commit()
            return None

    if row.kind == "RECURRING":
        now = datetime.now(timezone.utc)
        run_at, next_run = _latest_due_occurrence(
            run_at,
            now=now,
            start_at=row.start_at,
            frequency=row.frequency,
            interval=int(row.frequency_interval),
            weekdays=[int(day) for day in (row.weekdays or [])],
            monthly_rule=row.monthly_rule,
            monthly_day=row.monthly_day,
            monthly_ordinal=row.monthly_ordinal,
            monthly_weekday=row.monthly_weekday,
        )
        if run_at < now - RECURRENCE_GRACE:
            should_end = (
                next_run is None
                or row.end_condition == "ON_DATE" and next_run > row.end_at
            )
            await db.execute(
                text(
                    "UPDATE task_schedules SET next_run_at = :next_run, "
                    "status = CASE WHEN :ended THEN 'COMPLETED' ELSE 'ACTIVE' END, "
                    "updated_at = now() WHERE id = :id"
                ),
                {
                    "next_run": next_run or row.next_run_at,
                    "ended": should_end,
                    "id": row.id,
                },
            )
            await db.commit()
            log.info(
                "task_schedule_missed_occurrences_skipped",
                schedule_id=str(row.id),
                next_run_at=next_run,
            )
            return None

    # Resolve targets only for an occurrence that will actually be created.
    assignee_ids, channel_ids, channel_origin = await _resolve_targets(row)
    if not assignee_ids:
        # Nobody left to assign (every channel unresolvable or empty, and no named
        # people). The schedule is left exactly as it was — ACTIVE, listed, and
        # cancellable by its sender — and retried after PARK_SECONDS in case a
        # channel or its members come back. It is just no longer allowed to hold
        # up the queue while it waits.
        await db.rollback()
        log.warning("task_schedule_unassignable", schedule_id=str(row.id))
        _park(row.id)
        return _PARKED
    project_channel_id = None
    if row.project_id is not None:
        if row.project_channel_id is None:
            raise RuntimeError(f"project {row.project_id} has no channel")
        project_channel_id = str(row.project_channel_id)

    # The concrete deadline of THIS occurrence, resolved against the moment it was
    # due (`run_at`), not the moment a busy or restarted worker got to it. A
    # one-off schedule carries it as an absolute instant; a series as a rule.
    rule = rule_from_row(row)
    deadline_at = resolve_deadline(rule, run_at) if rule is not None else row.deadline_at

    title = await cryptor().decrypt(db, str(row.org_id), row.title_enc) or ""
    description = await cryptor().decrypt(db, str(row.org_id), row.description_enc) or ""
    sender_username = await resolve_username(db, str(row.org_id), str(row.sender_id)) or ""
    occurrence_number = int(row.occurrence_count) + 1
    task_id = str(uuid6.uuid7())
    await db.execute(
        text(
            "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc, channel_id, schedule_id, "
            "occurrence_number, deadline_at, project_id) "
            "VALUES (:id, :org, :sender, :title, :description, :channel, :schedule, :occurrence, :deadline, "
            ":project)"
        ),
        {
            "deadline": deadline_at,
            "id": task_id,
            "org": row.org_id,
            "sender": row.sender_id,
            "title": row.title_enc,
            "description": row.description_enc,
            # Legacy single-channel column (see 012): the first channel.
            # Only assignment channels go into task_channels / this legacy
            # mirror. The project channel is linked through project_id.
            "channel": channel_ids[0] if channel_ids else None,
            "schedule": row.id,
            "occurrence": occurrence_number,
            "project": row.project_id,
        },
    )
    await _insert_task_channels(db, org_id=str(row.org_id), task_id=task_id, channel_ids=channel_ids)
    await _insert_task_assignees(
        db,
        org_id=str(row.org_id),
        task_id=task_id,
        assignee_ids=assignee_ids,
        sender_id=str(row.sender_id),
        sender_username=sender_username,
        title=title,
        description=description,
        channel_origin=channel_origin,
    )

    # Keep the schedule due until project-channel membership is confirmed.
    # If messaging-svc is unavailable, the caller rolls back this occurrence
    # and parks the schedule for retry; a successful sync is idempotent if the
    # database commit subsequently needs to be retried.
    if project_channel_id is not None:
        await sync_assignees_to_project_channel(
            str(row.org_id), project_channel_id, str(row.sender_id), assignee_ids
        )

    if row.kind == "SCHEDULED":
        await db.execute(
            text("UPDATE task_schedules SET occurrence_count = :count, status = 'COMPLETED', updated_at = now() WHERE id = :id"),
            {"count": occurrence_number, "id": row.id},
        )
    else:
        if next_run is None:
            next_run = next_occurrence(
                run_at,
                start_at=row.start_at,
                frequency=row.frequency,
                interval=int(row.frequency_interval),
                weekdays=[int(day) for day in (row.weekdays or [])],
                monthly_rule=row.monthly_rule,
                monthly_day=row.monthly_day,
                monthly_ordinal=row.monthly_ordinal,
                monthly_weekday=row.monthly_weekday,
            )
        should_end = (
            next_run is None
            or row.end_condition == "AFTER_OCCURRENCES" and occurrence_number >= int(row.occurrence_limit)
            or row.end_condition == "ON_DATE" and next_run > row.end_at
        )
        await db.execute(
            text(
                "UPDATE task_schedules SET occurrence_count = :count, next_run_at = :next_run, "
                "status = CASE WHEN :ended THEN 'COMPLETED' ELSE 'ACTIVE' END, updated_at = now() WHERE id = :id"
            ),
            {
                "count": occurrence_number,
                "next_run": next_run or row.next_run_at,
                "ended": should_end,
                "id": row.id,
            },
        )
    await db.commit()
    return row.id


async def run_due_schedules_once() -> int:
    processed = 0
    for _ in range(BATCH_SIZE):
        try:
            schedule_id = await _claim_due_schedule()
        except Exception:
            log.exception("task_schedule_materialization_failed")
            break
        if schedule_id is None:
            break
        if schedule_id is _PARKED:
            continue  # it cannot run now; the ones behind it still can
        processed += 1
        log.info("task_schedule_materialized", schedule_id=str(schedule_id))
    return processed


class ScheduleWorker:
    def __init__(self) -> None:
        self._stop = asyncio.Event()
        self._task: asyncio.Task[None] | None = None

    async def start(self) -> None:
        self._stop.clear()
        self._task = asyncio.create_task(self._run(), name="task-schedule-worker")

    async def stop(self) -> None:
        self._stop.set()
        if self._task is not None:
            await self._task
            self._task = None

    async def _run(self) -> None:
        while not self._stop.is_set():
            await run_due_schedules_once()
            try:
                await asyncio.wait_for(self._stop.wait(), timeout=POLL_SECONDS)
            except asyncio.TimeoutError:
                pass


worker = ScheduleWorker()
