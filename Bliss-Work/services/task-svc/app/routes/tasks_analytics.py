from __future__ import annotations

import asyncio
import uuid
from datetime import date, datetime, time, timedelta, timezone

from fastapi import APIRouter, HTTPException, Query
from sqlalchemy import text

from ..auth import Principal, PrincipalDep
from crypto import cryptor
from ..db import session, set_org_context
from ..schemas import (
    AssigneeWorkloadDTO,
    ChannelAnalyticsDTO,
    CompletionMetricsDTO,
    DailyActivityPointDTO,
    KpiTrendDTO,
    ProjectAnalyticsDTO,
    ProjectPerformanceDTO,
    ProjectTaskAssigneeDTO,
    ProjectTaskStatus,
    ProjectTaskSummaryDTO,
    StatusBreakdownDTO,
    StatusDayPointDTO,
    TaskAnalyticsAssigneeDTO,
    TaskAnalyticsDTO,
    WorkloadBreakdownDTO,
    WorkspaceKpiTrendsDTO,
    WorkspaceOverviewDTO,
)
from ..lifecycle import PER_TASK_COUNTS_SQL, LifecycleTally, classify, rate as _rate, tally
from .helpers import iso
from .projects_read import _AUTHORIZED_PROJECT
from .tasks_write import _resolve_channel_members

router = APIRouter()

_DEFAULT_TASKS_LIMIT = 20
_MAX_TASKS_LIMIT = 100
_DEFAULT_OVERVIEW_DAYS = 30
_MAX_OVERVIEW_RANGE_DAYS = 400
_OVERVIEW_WORKLOAD_LIMIT = 20

# Task lifecycle accounting (what is "completed", "ignored", "closed") lives in
# ..lifecycle — the single definition shared with the complete-project gate.


def _delta_pct(current: int, previous: int) -> float | None:
    """None (never 0 or Infinity) when there is nothing to compare against —
    a previous period with zero activity doesn't make "the trend" fabricated
    data."""
    return ((current - previous) / previous * 100) if previous else None


def _completion_metrics(
    *, total_assignments: int, completed_assignments: int, lifecycle: LifecycleTally
) -> CompletionMetricsDTO:
    return CompletionMetricsDTO(
        totalAssignments=total_assignments,
        completedAssignments=completed_assignments,
        assignmentCompletionRate=_rate(completed_assignments, total_assignments),
        totalUniqueTasks=lifecycle.total,
        completedUniqueTasks=lifecycle.completed,
        ignoredUniqueTasks=lifecycle.ignored,
        abandonedUniqueTasks=lifecycle.abandoned,
        remainingUniqueTasks=lifecycle.in_progress,
        uniqueTaskCompletionRate=lifecycle.lifecycle_rate,
        workCompletionRate=lifecycle.work_rate,
    )


def _task_aggregates(rows: list) -> tuple[LifecycleTally, int]:
    """The lifecycle tally plus the overdue count, from `per_task_rows`-shaped rows
    (task_id, remaining, remaining_incomplete, left_count, missed_count) — factored
    out so workspace_overview can apply it to both the selected range and the
    immediately preceding one. Overdue is always a subset of in-progress: a MISSED
    row keeps remaining_incomplete > 0 (MISSED is never COMPLETED), so an overdue
    task is neither completed, ignored nor abandoned."""
    return tally(rows), sum(1 for r in rows if r.missed_count > 0)


def _workload_row_fields(r) -> dict[str, int | float]:
    return {
        "assignedCount": r.assigned,
        "completedCount": r.completed,
        "ignoredCount": r.ignored,
        "completionRate": _rate(r.completed, r.assigned),
        "resolutionRate": _rate(r.completed + r.ignored, r.assigned),
    }


@router.get("/tasks/{task_id}/analytics", response_model=TaskAnalyticsDTO)
async def task_analytics(task_id: str, principal: Principal = PrincipalDep) -> TaskAnalyticsDTO:
    """Snapshot analytics for one task: per-assignee timeline, status breakdown,
    and the two completion metrics (see schemas.py) applied to this single task.

    Visible to the task's sender (allocator) or any of its assignees — the same
    two parties /tasks/sent and /tasks/{id}/detail already expose this task to.
    No new visibility rule is introduced.
    """
    org_id, me = principal.org_id, principal.user_id
    async with session() as db:
        # RLS: bind org context before any statement.
        await set_org_context(db, org_id)

        task_row = (
            await db.execute(
                text("SELECT title_enc, sender_id FROM tasks WHERE id = :tid AND org_id = :org"),
                {"tid": task_id, "org": org_id},
            )
        ).first()
        if task_row is None:
            raise HTTPException(status_code=404, detail="task not found")
        sender_id = str(task_row.sender_id)

        rows = (
            await db.execute(
                text(
                    "SELECT ta.assignee_id, ta.status, ta.assigned_at, ta.acknowledged_at, "
                    "       ta.completed_at, ta.ignored_at, ta.left_at, ta.missed_at, "
                    "       COALESCE(up.username, '') AS assignee_username "
                    "FROM task_assignees ta "
                    "LEFT JOIN user_projection up "
                    "       ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id "
                    "WHERE ta.org_id = :org AND ta.task_id = :tid "
                    "ORDER BY ta.assigned_at, ta.assignee_id"
                ),
                {"org": org_id, "tid": task_id},
            )
        ).all()
        if not rows:
            raise HTTPException(status_code=404, detail="task not found")
        if sender_id != me and not any(str(r.assignee_id) == me for r in rows):
            # Don't disclose existence to someone who is neither party.
            raise HTTPException(status_code=404, detail="task not found")

        title = await cryptor().decrypt(db, org_id, task_row.title_enc) or ""

    breakdown = StatusBreakdownDTO()
    assignees: list[TaskAnalyticsAssigneeDTO] = []
    completed_rows = 0
    remaining_rows = 0
    remaining_incomplete = 0
    left_rows = 0
    for r in rows:
        field = r.status.lower()
        setattr(breakdown, field, getattr(breakdown, field) + 1)
        if r.status == "COMPLETED":
            completed_rows += 1
        if r.status == "LEFT":
            left_rows += 1
        if r.status not in ("LEFT", "IGNORED"):
            remaining_rows += 1
            if r.status != "COMPLETED":
                remaining_incomplete += 1

        turnaround = None
        if r.status == "COMPLETED" and r.assigned_at is not None and r.completed_at is not None:
            turnaround = (r.completed_at - r.assigned_at).total_seconds()

        assignees.append(
            TaskAnalyticsAssigneeDTO(
                assigneeId=str(r.assignee_id),
                assigneeUsername=r.assignee_username,
                status=r.status,
                assignedAt=iso(r.assigned_at),
                acknowledgedAt=iso(r.acknowledged_at),
                completedAt=iso(r.completed_at),
                ignoredAt=iso(r.ignored_at),
                leftAt=iso(r.left_at),
                missedAt=iso(r.missed_at),
                turnaroundSeconds=turnaround,
            )
        )

    state = classify(remaining_rows, remaining_incomplete, left_rows)
    completion = _completion_metrics(
        total_assignments=len(rows),
        completed_assignments=completed_rows,
        lifecycle=LifecycleTally(
            total=1,
            completed=int(state == "COMPLETED"),
            ignored=int(state == "IGNORED"),
            abandoned=int(state == "ABANDONED"),
            in_progress=int(state == "IN_PROGRESS"),
        ),
    )

    return TaskAnalyticsDTO(
        taskId=task_id,
        title=title,
        senderId=sender_id,
        assignees=assignees,
        statusBreakdown=breakdown,
        completion=completion,
    )


@router.get("/tasks/channels/{channel_id}/analytics", response_model=ChannelAnalyticsDTO)
async def channel_analytics(channel_id: str, principal: Principal = PrincipalDep) -> ChannelAnalyticsDTO:
    """Snapshot analytics across every task attached to a channel (task_channels),
    joined to each task's assignee rows.

    task-svc has no channel_members table of its own, so authorization reuses
    the exact same messaging-svc membership check task creation already relies
    on (_resolve_channel_members in tasks_write.py) — a non-member, or a
    channel belonging to another org, gets the same 404 that check already
    raises. The call's member list itself is discarded; only its authorization
    side effect is used here.
    """
    org_id, me = principal.org_id, principal.user_id
    await _resolve_channel_members(channel_id, org_id, me)

    async with session() as db:
        # RLS: bind org context before any statement.
        await set_org_context(db, org_id)

        status_rows = (
            await db.execute(
                text(
                    "SELECT ta.status, COUNT(*) AS n "
                    "FROM task_channels tc "
                    "JOIN task_assignees ta ON ta.task_id = tc.task_id AND ta.org_id = tc.org_id "
                    "WHERE tc.org_id = :org AND tc.channel_id = :ch "
                    "GROUP BY ta.status"
                ),
                {"org": org_id, "ch": channel_id},
            )
        ).all()

        # Per-task lifecycle counts, computed in SQL (not row-by-row in Python):
        # for every task attached to this channel, see lifecycle.PER_TASK_COUNTS_SQL.
        per_task_rows = (
            await db.execute(
                text(
                    "SELECT ta.task_id, " + PER_TASK_COUNTS_SQL + " "
                    "FROM task_channels tc "
                    "JOIN task_assignees ta ON ta.task_id = tc.task_id AND ta.org_id = tc.org_id "
                    "WHERE tc.org_id = :org AND tc.channel_id = :ch "
                    "GROUP BY ta.task_id"
                ),
                {"org": org_id, "ch": channel_id},
            )
        ).all()

        workload_rows = (
            await db.execute(
                text(
                    "SELECT ta.assignee_id, COALESCE(up.username, '') AS username, "
                    "       COUNT(*) AS assigned, "
                    "       COUNT(*) FILTER (WHERE ta.status = 'COMPLETED') AS completed, "
                    "       COUNT(*) FILTER (WHERE ta.status = 'IGNORED') AS ignored "
                    "FROM task_channels tc "
                    "JOIN task_assignees ta ON ta.task_id = tc.task_id AND ta.org_id = tc.org_id "
                    "LEFT JOIN user_projection up "
                    "       ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id "
                    "WHERE tc.org_id = :org AND tc.channel_id = :ch "
                    "GROUP BY ta.assignee_id, up.username "
                    "ORDER BY assigned DESC, ta.assignee_id"
                ),
                {"org": org_id, "ch": channel_id},
            )
        ).all()

    breakdown = StatusBreakdownDTO()
    total_assignments = 0
    completed_assignments = 0
    for r in status_rows:
        total_assignments += r.n
        if r.status == "COMPLETED":
            completed_assignments = r.n
        setattr(breakdown, r.status.lower(), r.n)

    completion = _completion_metrics(
        total_assignments=total_assignments,
        completed_assignments=completed_assignments,
        lifecycle=tally(per_task_rows),
    )

    workload = [
        AssigneeWorkloadDTO(
            assigneeId=str(r.assignee_id), assigneeUsername=r.username, **_workload_row_fields(r)
        )
        for r in workload_rows
    ]

    return ChannelAnalyticsDTO(
        channelId=channel_id,
        statusBreakdown=breakdown,
        completion=completion,
        workload=workload,
    )


@router.get("/tasks/projects/{project_id}/analytics", response_model=ProjectAnalyticsDTO)
async def project_analytics(
    project_id: str,
    principal: Principal = PrincipalDep,
    limit: int = Query(default=_DEFAULT_TASKS_LIMIT, ge=1, le=_MAX_TASKS_LIMIT),
    offset: int = Query(default=0, ge=0),
) -> ProjectAnalyticsDTO:
    """Snapshot analytics across every task in a project (tasks.project_id),
    joined to task_assignees. A task belongs to at most one project (a plain
    FK, no join-table fan-out on that side), so the only double-counting risk
    is the usual one-task/many-assignees join already solved below with
    GROUP BY task_id — the exact pattern channel_analytics uses above.

    Authorization reuses _AUTHORIZED_PROJECT from projects_read.py: visible to
    anyone who is the sender or an assignee of at least one task (or
    schedule) in the project — the same rule GET /projects/{id} already
    enforces. A project that doesn't exist, isn't yet channel-ready, or the
    caller cannot see all 404 alike, so existence is never disclosed.

    `tasks` (the per-task breakdown: title, sender, deadline, assignees) is
    paginated via limit/offset; every other field is computed over the WHOLE
    project so a partial page never skews the aggregate metrics.
    """
    org_id, me = principal.org_id, principal.user_id
    try:
        canonical_id = str(uuid.UUID(project_id))
    except ValueError as exc:
        raise HTTPException(status_code=404, detail="project not found") from exc

    async with session() as db:
        # RLS: bind org context before any statement.
        await set_org_context(db, org_id)

        project_row = (
            await db.execute(
                text(
                    "SELECT p.id FROM projects p "
                    "WHERE p.id = :id AND p.org_id = :org AND p.channel_id IS NOT NULL AND "
                    + _AUTHORIZED_PROJECT
                ),
                {"id": canonical_id, "org": org_id, "me": me},
            )
        ).first()
        if project_row is None:
            raise HTTPException(status_code=404, detail="project not found")

        status_rows = (
            await db.execute(
                text(
                    "SELECT ta.status, COUNT(*) AS n "
                    "FROM tasks t "
                    "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
                    "WHERE t.org_id = :org AND t.project_id = :pid "
                    "GROUP BY ta.status"
                ),
                {"org": org_id, "pid": canonical_id},
            )
        ).all()

        # Per-task lifecycle counts, computed in SQL (lifecycle.PER_TASK_COUNTS_SQL),
        # plus how many rows are MISSED (this task's overdue signal).
        per_task_rows = (
            await db.execute(
                text(
                    "SELECT ta.task_id, " + PER_TASK_COUNTS_SQL + ", "
                    "       COUNT(*) FILTER (WHERE ta.status = 'MISSED') AS missed_count "
                    "FROM tasks t "
                    "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
                    "WHERE t.org_id = :org AND t.project_id = :pid "
                    "GROUP BY ta.task_id"
                ),
                {"org": org_id, "pid": canonical_id},
            )
        ).all()

        workload_rows = (
            await db.execute(
                text(
                    "SELECT ta.assignee_id, COALESCE(up.username, '') AS username, "
                    "       COUNT(*) AS assigned, "
                    "       COUNT(*) FILTER (WHERE ta.status = 'COMPLETED') AS completed, "
                    "       COUNT(*) FILTER (WHERE ta.status = 'IGNORED') AS ignored "
                    "FROM tasks t "
                    "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
                    "LEFT JOIN user_projection up "
                    "       ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id "
                    "WHERE t.org_id = :org AND t.project_id = :pid "
                    "GROUP BY ta.assignee_id, up.username "
                    "ORDER BY assigned DESC, ta.assignee_id"
                ),
                {"org": org_id, "pid": canonical_id},
            )
        ).all()

        task_rows = (
            await db.execute(
                text(
                    "SELECT t.id, t.title_enc, t.sender_id, COALESCE(up.username, '') AS sender_username, "
                    "       t.created_at, t.deadline_at "
                    "FROM tasks t "
                    "LEFT JOIN user_projection up ON up.user_id = t.sender_id AND up.org_id = t.org_id "
                    "WHERE t.org_id = :org AND t.project_id = :pid "
                    "ORDER BY t.created_at DESC, t.id DESC "
                    "LIMIT :limit OFFSET :offset"
                ),
                {"org": org_id, "pid": canonical_id, "limit": limit, "offset": offset},
            )
        ).all()

        assignee_rows = []
        if task_rows:
            task_ids = [str(r.id) for r in task_rows]
            assignee_rows = (
                await db.execute(
                    text(
                        "SELECT ta.task_id, ta.assignee_id, ta.status, ta.assigned_at, "
                        "       COALESCE(up.username, '') AS username "
                        "FROM task_assignees ta "
                        "LEFT JOIN user_projection up "
                        "       ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id "
                        "WHERE ta.org_id = :org AND ta.task_id = ANY(:task_ids) "
                        "ORDER BY ta.assigned_at, ta.assignee_id"
                    ),
                    {"org": org_id, "task_ids": task_ids},
                )
            ).all()

        ciphertexts = [r.title_enc for r in task_rows]
        versions = {v for v in (cryptor().peek_version(blob) for blob in ciphertexts) if v is not None}
        await cryptor().warm_dek_versions(db, org_id, versions)

    titles = await asyncio.to_thread(cryptor().decrypt_batch_cached, org_id, ciphertexts)

    breakdown = StatusBreakdownDTO()
    total_assignments = 0
    completed_assignments = 0
    for r in status_rows:
        total_assignments += r.n
        if r.status == "COMPLETED":
            completed_assignments = r.n
        setattr(breakdown, r.status.lower(), r.n)

    per_task_by_id = {str(r.task_id): r for r in per_task_rows}
    lifecycle, overdue_unique = _task_aggregates(per_task_rows)

    completion = _completion_metrics(
        total_assignments=total_assignments,
        completed_assignments=completed_assignments,
        lifecycle=lifecycle,
    )

    workload = [
        AssigneeWorkloadDTO(
            assigneeId=str(r.assignee_id), assigneeUsername=r.username, **_workload_row_fields(r)
        )
        for r in workload_rows
    ]

    assignees_by_task: dict[str, list[ProjectTaskAssigneeDTO]] = {}
    for r in assignee_rows:
        assignees_by_task.setdefault(str(r.task_id), []).append(
            ProjectTaskAssigneeDTO(
                assigneeId=str(r.assignee_id),
                assigneeUsername=r.username,
                status=r.status,
                assignedAt=iso(r.assigned_at),
            )
        )

    tasks: list[ProjectTaskSummaryDTO] = []
    for row, title in zip(task_rows, titles, strict=True):
        task_id = str(row.id)
        per_task = per_task_by_id.get(task_id)
        task_status: ProjectTaskStatus = (
            "ABANDONED"
            if per_task is None
            else classify(per_task.remaining, per_task.remaining_incomplete, per_task.left_count)
        )
        tasks.append(
            ProjectTaskSummaryDTO(
                taskId=task_id,
                title=title or "",
                senderId=str(row.sender_id),
                senderUsername=row.sender_username,
                createdAt=iso(row.created_at),
                deadlineAt=iso(row.deadline_at),
                overdue=bool(per_task is not None and per_task.missed_count > 0),
                taskStatus=task_status,
                assignees=assignees_by_task.get(task_id, []),
            )
        )

    return ProjectAnalyticsDTO(
        projectId=canonical_id,
        statusBreakdown=breakdown,
        completion=completion,
        workload=workload,
        overdueUniqueTasks=overdue_unique,
        tasks=tasks,
        tasksOffset=offset,
        tasksLimit=limit,
        tasksTotal=lifecycle.total,
    )


def _parse_overview_day(value: str | None) -> date | None:
    if not value:
        return None
    try:
        return date.fromisoformat(value)
    except ValueError:
        return None


def _overview_range(from_: str | None, to: str | None) -> tuple[date, date]:
    """Parse the range, defaulting to the last 30 days and bounding its width.

    The client sends absolute dates it computed in the VIEWER's timezone (the
    same rule the tasks export and telemetry-svc's analytics follow) — the
    server never interprets "last week". Reimplemented locally rather than
    imported from telemetry-svc: the two are separate deployable services.
    """
    end = _parse_overview_day(to) or datetime.now(timezone.utc).date()
    start = _parse_overview_day(from_) or (end - timedelta(days=_DEFAULT_OVERVIEW_DAYS - 1))
    if start > end:
        start, end = end, start
    if (end - start).days > _MAX_OVERVIEW_RANGE_DAYS:
        start = end - timedelta(days=_MAX_OVERVIEW_RANGE_DAYS)
    return start, end


def _project_totals(rows: list) -> dict[str, dict[str, int]]:
    """Per-project lifecycle totals from (project_id, task_id, remaining, remaining_incomplete,
    left_count) rows — one row per task. `completed` and `ignored` stay separate; a project's
    lifecycle completion is their sum over `total`."""
    out: dict[str, dict[str, int]] = {}
    for r in rows:
        bucket = out.setdefault(str(r.project_id), {"total": 0, "completed": 0, "ignored": 0})
        bucket["total"] += 1
        state = classify(r.remaining, r.remaining_incomplete, r.left_count)
        if state == "COMPLETED":
            bucket["completed"] += 1
        elif state == "IGNORED":
            bucket["ignored"] += 1
    return out


def _assemble_overview(
    *,
    status_rows: list,
    per_task_rows: list,
    prev_task_rows: list,
    prev_project_rows: list,
    workload_rows: list,
    daily_rows: list,
    totals_by_project: dict[str, dict[str, int]],
    project_names: dict[str, str],
    ranked_ids: list[str],
    lifetime_ids: list[str],
    start_day: date,
    end_day: date,
) -> WorkspaceOverviewDTO:
    """Turn the rows `workspace_overview` fetched into the response DTO.

    Pure: no I/O, no authorization, no scoping. Every row it receives was already
    filtered by the route's tenant/visibility clauses inside the DB session, and
    `project_names` is already decrypted. It ranks projects, folds the status rows
    into the breakdown/completion figures, builds the per-day series and the KPI
    trends. Extracted verbatim from the route body (see CQ-005); the route keeps
    everything that decides WHAT a caller may see.
    """
    ranked_ids = list(ranked_ids)  # the ranking sort below must not reorder the caller's list

    # Most tasks first (the existing ranking); ties — which now include every
    # zero-task project — break by name then id so the order never shuffles
    # between requests.
    ranked_ids.sort(
        key=lambda pid: (-totals_by_project[pid]["total"], project_names.get(pid, "").casefold(), pid)
    )
    lifetime_only = set(lifetime_ids)

    prev_totals_by_project = _project_totals(prev_project_rows)

    breakdown = StatusBreakdownDTO()
    total_assignments = 0
    completed_assignments = 0
    for r in status_rows:
        total_assignments += r.n
        if r.status == "COMPLETED":
            completed_assignments = r.n
        setattr(breakdown, r.status.lower(), r.n)

    lifecycle, overdue_unique = _task_aggregates(per_task_rows)
    prev_lifecycle, prev_overdue = _task_aggregates(prev_task_rows)
    total_unique = lifecycle.total
    completed_unique = lifecycle.completed
    # Still active and not overdue (overdue is a subset of in-progress — see _task_aggregates).
    in_progress_unique = lifecycle.in_progress - overdue_unique
    prev_in_progress = prev_lifecycle.in_progress - prev_overdue

    completion = _completion_metrics(
        total_assignments=total_assignments,
        completed_assignments=completed_assignments,
        lifecycle=lifecycle,
    )

    def _project_perf_rate(totals: dict[str, int]) -> float:
        return _rate(totals["completed"] + totals["ignored"], totals["total"])

    project_performance = [
        ProjectPerformanceDTO(
            projectId=pid,
            name=project_names.get(pid, ""),
            totalUniqueTasks=totals_by_project[pid]["total"],
            completedUniqueTasks=totals_by_project[pid]["completed"],
            ignoredUniqueTasks=totals_by_project[pid]["ignored"],
            remainingUniqueTasks=totals_by_project[pid]["total"]
            - totals_by_project[pid]["completed"]
            - totals_by_project[pid]["ignored"],
            completionRate=_project_perf_rate(totals_by_project[pid]),
            workCompletionRate=_rate(totals_by_project[pid]["completed"], totals_by_project[pid]["total"]),
            trendPct=(
                _project_perf_rate(totals_by_project[pid]) - _project_perf_rate(prev_totals_by_project[pid])
                if pid not in lifetime_only and prev_totals_by_project.get(pid, {}).get("total")
                else None
            ),
        )
        for pid in ranked_ids
    ]

    workload = [
        WorkloadBreakdownDTO(
            assigneeId=str(r.assignee_id),
            assigneeUsername=r.username,
            inProgressCount=r.in_progress,
            **_workload_row_fields(r),
        )
        for r in workload_rows
    ]

    daily_activity = [
        DailyActivityPointDTO(
            day=r.day.isoformat(),
            tasksCreated=r.created_n,
            tasksCompleted=r.completed_n,
            tasksIgnored=r.ignored_task_n,
        )
        for r in daily_rows
    ]
    status_flow = [
        StatusDayPointDTO(
            day=r.day.isoformat(),
            sent=r.sent_n,
            acknowledged=r.acknowledged_n,
            completed=r.completed_e_n,
            missed=r.missed_n,
            ignored=r.ignored_n,
            left=r.left_n,
        )
        for r in daily_rows
    ]

    kpis = WorkspaceKpiTrendsDTO(
        totalTasks=KpiTrendDTO(
            value=total_unique,
            previousValue=prev_lifecycle.total,
            deltaPct=_delta_pct(total_unique, prev_lifecycle.total),
            sparkline=[r.created_n for r in daily_rows],
        ),
        completed=KpiTrendDTO(
            value=completed_unique,
            previousValue=prev_lifecycle.completed,
            deltaPct=_delta_pct(completed_unique, prev_lifecycle.completed),
            sparkline=[r.completed_n for r in daily_rows],
        ),
        inProgress=KpiTrendDTO(
            value=in_progress_unique,
            previousValue=prev_in_progress,
            deltaPct=_delta_pct(in_progress_unique, prev_in_progress),
            sparkline=[r.acknowledged_n for r in daily_rows],
        ),
        overdue=KpiTrendDTO(
            value=overdue_unique,
            previousValue=prev_overdue,
            deltaPct=_delta_pct(overdue_unique, prev_overdue),
            sparkline=[r.missed_n for r in daily_rows],
        ),
    )

    return WorkspaceOverviewDTO(
        statusBreakdown=breakdown,
        completion=completion,
        overdueUniqueTasks=overdue_unique,
        inProgressUniqueTasks=in_progress_unique,
        workload=workload,
        projectPerformance=project_performance,
        dailyActivity=daily_activity,
        kpis=kpis,
        statusFlow=status_flow,
        rangeFrom=start_day.isoformat(),
        rangeTo=end_day.isoformat(),
    )


@router.get("/tasks/analytics/overview", response_model=WorkspaceOverviewDTO)
async def workspace_overview(
    principal: Principal = PrincipalDep,
    from_: str | None = Query(default=None, alias="from"),
    to: str | None = Query(default=None),
    projectId: str | None = Query(default=None),
    allTime: bool = Query(default=False),
) -> WorkspaceOverviewDTO:
    """Workspace-wide rollup: KPI totals (each with a vs-previous-period delta
    and a day-bucketed sparkline), a per-project completion ranking, per-person
    workload, a day-bucketed activity series, and a day×status "flow" series —
    the data behind the Analytics page's overview dashboard.

    Open to any authenticated member, but non-admins only ever see tasks they
    are already a party to (sender or assignee) — the same "am I a party to
    this" rule task_analytics/channel_analytics/project_analytics enforce
    above, just applied as a row filter instead of a single lookup, since this
    endpoint aggregates rather than fetching one task/channel/project. Members
    never see another member's projects or activity this way.

    Per-person workload is scoped further still: `member_where` alone would
    let a non-admin sender see their OWN assignees' individual workload rows
    (every task they sent passes `t.sender_id = :me`, and the workload query
    then groups by every assignee on those tasks) — a real disclosure of a
    colleague's completion stats, not merely "tasks I'm a party to". So the
    workload query additionally restricts non-admins to `ta.assignee_id = :me`:
    a member's Person Workload is always exactly their own row (or empty),
    never another member's, regardless of who sent the task.

    org_admin keeps the original unrestricted, org-wide rollup (including
    projects/members the caller never joined) — the same elevated view
    telemetry-svc's GET /telemetry/org/summary grants admins for the same
    reason.

    `tasks.project_id` is a plain nullable FK (a task belongs to at most one
    project), unlike the many-channels join table — so, unlike the retired
    channel filter, scoping by project needs no extra JOIN, just a WHERE.

    Project Performance is NOT limited to projects that had tasks created in the
    window, and it is never truncated: it lists every project that either (a)
    has tasks created in the window, or (b) is still incomplete (status
    ACTIVE — this includes a "not started" project with no tasks yet), or (c)
    was completed inside the window — all subject to the same visibility rule as
    the rest of the response. Every other section (KPIs, workload, activity,
    flow) stays strictly bound to the selected window. A project included only
    by (b)/(c) has no tasks created in the window, so its completed/total are
    taken over the project's whole history instead of showing a misleading 0/0,
    and its trend is null (there is no like-for-like previous window).

    `allTime=true` ignores `from` and starts at the earliest task visible to the
    caller; the previous-period baseline is then empty (nothing precedes the
    beginning), so deltas/trends are null rather than invented.
    """
    org_id, me = principal.org_id, principal.user_id
    is_admin = "org_admin" in principal.roles

    project_where = "AND t.project_id = :project_id" if projectId else ""
    member_where = (
        ""
        if is_admin
        else (
            "AND (t.sender_id = :me OR EXISTS ("
            "SELECT 1 FROM task_assignees ta_mine WHERE ta_mine.org_id = t.org_id "
            "AND ta_mine.task_id = t.id AND ta_mine.assignee_id = :me"
            "))"
        )
    )
    # Person Workload only: see the docstring above — a non-admin's workload
    # rows are further restricted to their own assignee_id, never a colleague's.
    workload_where = "" if is_admin else "AND ta.assignee_id = :me"
    base_params: dict[str, object] = {"org": org_id, "me": me}
    if projectId:
        base_params["project_id"] = projectId

    if allTime:
        # Earliest task the caller may see, under the same project/member scope
        # as every query below — never a global MIN that would leak that older
        # data exists, and never a hardcoded historical date.
        async with session() as db:
            await set_org_context(db, org_id)
            first = (
                await db.execute(
                    text(
                        "SELECT MIN(t.created_at) AS first_at FROM tasks t "
                        f"WHERE t.org_id = :org {project_where} {member_where}"
                    ),
                    base_params,
                )
            ).scalar()
        end_day = _parse_overview_day(to) or datetime.now(timezone.utc).date()
        start_day = min(first.astimezone(timezone.utc).date(), end_day) if first else end_day
    else:
        start_day, end_day = _overview_range(from_, to)
    start = datetime.combine(start_day, time.min, tzinfo=timezone.utc)
    end = datetime.combine(end_day + timedelta(days=1), time.min, tzinfo=timezone.utc)
    # The immediately preceding, equal-length window — the baseline every KPI
    # and project trend is compared against. Never shown as its own range.
    # All-time has nothing before it: an empty window, so every delta is null.
    prev_end = start
    prev_start = start if allTime else start - (end - start)
    params: dict[str, object] = {**base_params, "start": start, "end": end}
    prev_params: dict[str, object] = {**base_params, "start": prev_start, "end": prev_end}

    # Same per-task lifecycle counts (lifecycle.PER_TASK_COUNTS_SQL) + missed_count as
    # project_analytics above, scoped org-wide (or to one project) instead of
    # to a single project's own route.
    per_task_sql = text(
        "SELECT ta.task_id, " + PER_TASK_COUNTS_SQL + ", "
        "       COUNT(*) FILTER (WHERE ta.status = 'MISSED') AS missed_count "
        "FROM tasks t "
        "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
        "WHERE t.org_id = :org AND t.created_at >= :start AND t.created_at < :end "
        f"{project_where} {member_where} "
        "GROUP BY ta.task_id"
    )
    # Per (project, task) — always grouped by project_id (it IS the ranking
    # key), independent of the optional single-project filter above. Tasks
    # with no project are excluded from the ranking (there is nothing to
    # name), the same way the retired per-channel ranking only ever covered
    # tasks attached to a channel.
    per_project_sql = text(
        "SELECT t.project_id, t.id AS task_id, " + PER_TASK_COUNTS_SQL + " "
        "FROM tasks t "
        "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
        "WHERE t.org_id = :org AND t.created_at >= :start AND t.created_at < :end "
        "AND t.project_id IS NOT NULL "
        f"{project_where} {member_where} "
        "GROUP BY t.project_id, t.id"
    )

    async with session() as db:
        # RLS: bind org context before any statement.
        await set_org_context(db, org_id)

        status_rows = (
            await db.execute(
                text(
                    "SELECT ta.status, COUNT(*) AS n "
                    "FROM tasks t "
                    "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
                    "WHERE t.org_id = :org AND t.created_at >= :start AND t.created_at < :end "
                    f"{project_where} {member_where} "
                    "GROUP BY ta.status"
                ),
                params,
            )
        ).all()

        per_task_rows = (await db.execute(per_task_sql, params)).all()
        prev_task_rows = (await db.execute(per_task_sql, prev_params)).all()
        per_project_rows = (await db.execute(per_project_sql, params)).all()
        prev_project_rows = (await db.execute(per_project_sql, prev_params)).all()

        workload_rows = (
            await db.execute(
                text(
                    "SELECT ta.assignee_id, COALESCE(up.username, '') AS username, "
                    "       COUNT(*) AS assigned, "
                    "       COUNT(*) FILTER (WHERE ta.status = 'COMPLETED') AS completed, "
                    "       COUNT(*) FILTER (WHERE ta.status = 'IGNORED') AS ignored, "
                    "       COUNT(*) FILTER (WHERE ta.status IN ('SENT','ACKNOWLEDGED')) AS in_progress "
                    "FROM tasks t "
                    "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
                    "LEFT JOIN user_projection up "
                    "       ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id "
                    "WHERE t.org_id = :org AND t.created_at >= :start AND t.created_at < :end "
                    f"{project_where} {member_where} {workload_where} "
                    "GROUP BY ta.assignee_id, up.username "
                    "ORDER BY assigned DESC, ta.assignee_id "
                    "LIMIT :workload_limit"
                ),
                {**params, "workload_limit": _OVERVIEW_WORKLOAD_LIMIT},
            )
        ).all()

        # One row per calendar day in range (UTC, matching the >= start / <
        # end scope above), zero-filled where nothing happened that day.
        # `created`/`completed` are TASK-level (COUNT DISTINCT task_id) and
        # feed dailyActivity + the totalTasks/completed KPI sparklines, which
        # are themselves task-level counts. The six `*_e` CTEs are
        # ASSIGNEE-ROW-level event counts (one row per status transition,
        # matching StatusBreakdownDTO's own row-count semantics) and feed
        # statusFlow; `acknowledged_e`/`missed_e` additionally double as the
        # inProgress/overdue KPI sparklines — a real daily event count, not a
        # true per-day in-progress/overdue snapshot (task-svc has no status
        # history table to reconstruct one from).
        daily_rows = (
            await db.execute(
                text(
                    "WITH days AS ("
                    "    SELECT generate_series(CAST(:start_day AS date), CAST(:end_day AS date), "
                    "           interval '1 day')::date AS day"
                    "), created AS ("
                    "    SELECT (t.created_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n "
                    "    FROM tasks t "
                    "    WHERE t.org_id = :org AND t.created_at >= :start AND t.created_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), completed AS ("
                    "    SELECT (ta.completed_at AT TIME ZONE 'UTC')::date AS day, "
                    "           COUNT(DISTINCT ta.task_id) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.completed_at >= :start AND ta.completed_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), ignored_task AS ("
                    "    SELECT (ta.ignored_at AT TIME ZONE 'UTC')::date AS day, "
                    "           COUNT(DISTINCT ta.task_id) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.ignored_at >= :start AND ta.ignored_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), sent_e AS ("
                    "    SELECT (ta.assigned_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.assigned_at >= :start AND ta.assigned_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), acknowledged_e AS ("
                    "    SELECT (ta.acknowledged_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.acknowledged_at >= :start AND ta.acknowledged_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), completed_e AS ("
                    "    SELECT (ta.completed_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.completed_at >= :start AND ta.completed_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), missed_e AS ("
                    "    SELECT (ta.missed_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.missed_at >= :start AND ta.missed_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), ignored_e AS ("
                    "    SELECT (ta.ignored_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.ignored_at >= :start AND ta.ignored_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    "), left_e AS ("
                    "    SELECT (ta.left_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n "
                    "    FROM task_assignees ta "
                    "    JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id "
                    "    WHERE t.org_id = :org AND ta.left_at >= :start AND ta.left_at < :end "
                    f"    {project_where} {member_where} "
                    "    GROUP BY 1"
                    ") "
                    "SELECT days.day, "
                    "       COALESCE(created.n, 0) AS created_n, "
                    "       COALESCE(completed.n, 0) AS completed_n, "
                    "       COALESCE(ignored_task.n, 0) AS ignored_task_n, "
                    "       COALESCE(sent_e.n, 0) AS sent_n, "
                    "       COALESCE(acknowledged_e.n, 0) AS acknowledged_n, "
                    "       COALESCE(completed_e.n, 0) AS completed_e_n, "
                    "       COALESCE(missed_e.n, 0) AS missed_n, "
                    "       COALESCE(ignored_e.n, 0) AS ignored_n, "
                    "       COALESCE(left_e.n, 0) AS left_n "
                    "FROM days "
                    "LEFT JOIN created ON created.day = days.day "
                    "LEFT JOIN completed ON completed.day = days.day "
                    "LEFT JOIN ignored_task ON ignored_task.day = days.day "
                    "LEFT JOIN sent_e ON sent_e.day = days.day "
                    "LEFT JOIN acknowledged_e ON acknowledged_e.day = days.day "
                    "LEFT JOIN completed_e ON completed_e.day = days.day "
                    "LEFT JOIN missed_e ON missed_e.day = days.day "
                    "LEFT JOIN ignored_e ON ignored_e.day = days.day "
                    "LEFT JOIN left_e ON left_e.day = days.day "
                    "ORDER BY days.day"
                ),
                {**params, "start_day": start_day, "end_day": end_day},
            )
        ).all()

        # Every project that belongs in the list: tasks created in the window
        # (per_project_rows) UNION still-incomplete projects UNION projects
        # completed inside the window. A dict keyed by project id, so a project
        # matching more than one reason can only appear once.
        totals_by_project = _project_totals(per_project_rows)

        # Same visibility the Projects list enforces (_AUTHORIZED_PROJECT) for a
        # non-admin; org_admin keeps the org-wide view this endpoint already
        # gives them for in-range tasks.
        extra_where = "AND p.id = :project_id " if projectId else ""
        if not is_admin:
            extra_where += "AND " + _AUTHORIZED_PROJECT
        incomplete_rows = (
            await db.execute(
                text(
                    "SELECT p.id FROM projects p WHERE p.org_id = :org "
                    "AND (p.status = 'ACTIVE' OR "
                    "     (p.status = 'COMPLETED' AND p.completed_at >= :start AND p.completed_at < :end)) "
                    f"{extra_where}"
                ),
                params,
            )
        ).all()
        # No task of its own in the window: report the project's whole history
        # (same per-task completion rule, same member scoping, no date bound).
        lifetime_ids = [str(r.id) for r in incomplete_rows if str(r.id) not in totals_by_project]
        if lifetime_ids:
            lifetime_rows = (
                await db.execute(
                    text(
                        "SELECT t.project_id, t.id AS task_id, " + PER_TASK_COUNTS_SQL + " "
                        "FROM tasks t "
                        "JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id "
                        "WHERE t.org_id = :org AND t.project_id = ANY(:pids) "
                        f"{member_where} "
                        "GROUP BY t.project_id, t.id"
                    ),
                    {"org": org_id, "me": me, "pids": lifetime_ids},
                )
            ).all()
            for pid in lifetime_ids:
                totals_by_project[pid] = {"total": 0, "completed": 0, "ignored": 0}
            for pid, bucket in _project_totals(lifetime_rows).items():
                totals_by_project[pid] = bucket

        ranked_ids = list(totals_by_project)
        name_rows = []
        if ranked_ids:
            name_rows = (
                await db.execute(
                    text("SELECT id, name_enc FROM projects WHERE org_id = :org AND id = ANY(:ids)"),
                    {"org": org_id, "ids": ranked_ids},
                )
            ).all()
            ciphertexts = [r.name_enc for r in name_rows]
            versions = {v for v in (cryptor().peek_version(blob) for blob in ciphertexts) if v is not None}
            await cryptor().warm_dek_versions(db, org_id, versions)

    project_names = {}
    if name_rows:
        decrypted = await asyncio.to_thread(
            cryptor().decrypt_batch_cached, org_id, [r.name_enc for r in name_rows]
        )
        project_names = {str(r.id): (name or "") for r, name in zip(name_rows, decrypted, strict=True)}
    return _assemble_overview(
        status_rows=status_rows,
        per_task_rows=per_task_rows,
        prev_task_rows=prev_task_rows,
        prev_project_rows=prev_project_rows,
        workload_rows=workload_rows,
        daily_rows=daily_rows,
        totals_by_project=totals_by_project,
        project_names=project_names,
        ranked_ids=ranked_ids,
        lifetime_ids=lifetime_ids,
        start_day=start_day,
        end_day=end_day,
    )
