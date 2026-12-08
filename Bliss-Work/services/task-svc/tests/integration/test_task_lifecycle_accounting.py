"""Task lifecycle accounting: Completed and Ignored are both terminal, counted toward
project completion, and reported separately; reassigning / reopening an ignored task
puts it back into the active workload.

Real app, RLS, migrations, transition routes and outbox on a real Postgres. Tasks are
created, ignored, completed and reassigned through the real routes (the rows analytics
reads are the ones production produces); only the messaging-svc channel call is
replaced, by the autouse `project_messaging` fixture, like every project-flow suite.
"""

from __future__ import annotations

import asyncio
import json
import uuid
from contextvars import ContextVar
from datetime import datetime, timedelta, timezone

import httpx
import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
OTHER_ORG = "22222222-2222-2222-2222-222222222222"
SENDER = "33333333-3333-3333-3333-333333333333"
OTHER_SENDER = "44444444-4444-4444-4444-444444444444"


def _id() -> str:
    return str(uuid.uuid4())


# The principal is read from a ContextVar (each asyncio task has its own), so requests issued
# concurrently with asyncio.gather each run as their own user instead of racing one global override.
_PRINCIPAL: ContextVar = ContextVar("principal")


async def _as(user_id: str, org: str = ORG, roles: list[str] | None = None) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    _PRINCIPAL.set(Principal(user_id=user_id, org_id=org, roles=roles or ["member"], username="u"))
    app.dependency_overrides[require_principal] = lambda: _PRINCIPAL.get()
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


async def _q(sql: str, **params) -> list:
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        return (await conn.execute(text(sql), params)).all()


async def _new_task(project: str, *assignees: str, sender: str = SENDER, org: str = ORG) -> str:
    async with await _as(sender, org) as c:
        r = await c.post(
            "/api/v1/tasks",
            json={"taskTitle": "Task", "title": project, "description": "", "assigneeIds": list(assignees)},
        )
    assert r.status_code == 201, r.text
    return r.json()["taskId"]


async def _act(user_id: str, task_id: str, action: str, org: str = ORG) -> httpx.Response:
    async with await _as(user_id, org) as c:
        return await c.post(f"/api/v1/tasks/{task_id}/assignees/me/{action}")


async def _do(user_id: str, task_id: str, *actions: str) -> None:
    for action in actions:
        r = await _act(user_id, task_id, action)
        assert r.status_code == 200, (action, r.text)


async def _complete(user_id: str, task_id: str) -> None:
    await _do(user_id, task_id, "acknowledge", "complete")


async def _project_id(task_id: str) -> str:
    return str((await _q("SELECT project_id FROM tasks WHERE id = :t", t=task_id))[0].project_id)


async def _reassign_task(task_id: str) -> httpx.Response:
    async with await _as(SENDER) as c:
        return await c.post(f"/api/v1/tasks/{task_id}/reassign")


async def _reassign_member(task_id: str, user_id: str) -> httpx.Response:
    async with await _as(SENDER) as c:
        return await c.post(f"/api/v1/tasks/{task_id}/assignees/{user_id}/reassign")


async def _analytics(project_id: str, user: str = SENDER, org: str = ORG) -> dict:
    async with await _as(user, org) as c:
        r = await c.get(f"/api/v1/tasks/projects/{project_id}/analytics", params={"limit": 100})
    assert r.status_code == 200, r.text
    return r.json()


async def _overview(org: str = ORG, user: str = SENDER, **params) -> dict:
    async with await _as(user, org, roles=["org_admin"]) as c:
        r = await c.get("/api/v1/tasks/analytics/overview", params=params)
    assert r.status_code == 200, r.text
    return r.json()


async def _complete_project(project_id: str) -> httpx.Response:
    async with await _as(SENDER) as c:
        return await c.post(f"/api/v1/projects/{project_id}/complete")


# A project of single-assignee tasks, each driven to the requested end state through the real routes.
async def _project_with(project: str, user: str, states: list[str]) -> tuple[str, list[str]]:
    task_ids = []
    for state in states:
        task_id = await _new_task(project, user)
        if state == "COMPLETED":
            await _complete(user, task_id)
        elif state == "IGNORED":
            await _do(user, task_id, "ignore")
        elif state == "ACKNOWLEDGED":
            await _do(user, task_id, "acknowledge")
        else:
            assert state == "SENT"
        task_ids.append(task_id)
    return await _project_id(task_ids[0]), task_ids


def _rates(a: dict) -> tuple[int, int, int, int, float, float]:
    c = a["completion"]
    return (
        c["totalUniqueTasks"],
        c["completedUniqueTasks"],
        c["ignoredUniqueTasks"],
        c["remainingUniqueTasks"],
        c["uniqueTaskCompletionRate"],
        c["workCompletionRate"],
    )


@pytest.fixture
async def user(seed_members):
    uid = _id()
    await seed_members(ORG, SENDER, uid)
    return uid


# ── 1–3: terminal outcomes both count ───────────────────────────────────────────


async def test_all_tasks_completed_is_one_hundred_percent(db_app, user):
    project_id, _ = await _project_with("All Done", user, ["COMPLETED"] * 4)
    assert _rates(await _analytics(project_id)) == (4, 4, 0, 0, 100.0, 100.0)


async def test_all_tasks_ignored_is_one_hundred_percent_lifecycle_and_zero_work(db_app, user):
    project_id, _ = await _project_with("All Ignored", user, ["IGNORED"] * 3)
    a = await _analytics(project_id)
    assert _rates(a) == (3, 0, 3, 0, 100.0, 0.0)  # closed, but nothing was "done"
    assert a["completion"]["abandonedUniqueTasks"] == 0
    assert {t["taskStatus"] for t in a["tasks"]} == {"IGNORED"}
    assert a["statusBreakdown"]["ignored"] == 3 and a["statusBreakdown"]["completed"] == 0


async def test_mixed_completed_and_ignored_both_contribute_and_stay_separate(db_app, user):
    project_id, _ = await _project_with("Mixed", user, ["COMPLETED", "COMPLETED", "IGNORED"])
    a = await _analytics(project_id)
    assert _rates(a) == (3, 2, 1, 0, 100.0, pytest.approx(200 / 3))
    assert sorted(t["taskStatus"] for t in a["tasks"]) == ["COMPLETED", "COMPLETED", "IGNORED"]


# ── 4: the example from the brief ───────────────────────────────────────────────


async def test_five_completed_three_ignored_one_in_progress_one_pending_is_eighty_percent(db_app, user):
    states = ["COMPLETED"] * 5 + ["IGNORED"] * 3 + ["ACKNOWLEDGED", "SENT"]
    project_id, _ = await _project_with("Brief Example", user, states)
    a = await _analytics(project_id)
    assert _rates(a) == (10, 5, 3, 2, 80.0, 50.0)
    c = a["completion"]
    assert c["completedUniqueTasks"] + c["ignoredUniqueTasks"] + c["abandonedUniqueTasks"] + c["remainingUniqueTasks"] == 10


# ── 5–6: reassign and reopen put an ignored task back into the active workload ──


async def test_reassigning_an_ignored_task_lowers_completion_from_80_to_70(db_app, user):
    states = ["COMPLETED"] * 5 + ["IGNORED"] * 3 + ["ACKNOWLEDGED", "SENT"]
    project_id, tasks = await _project_with("Reassign Example", user, states)
    assert _rates(await _analytics(project_id))[4] == 80.0

    r = await _reassign_task(tasks[5])  # the first ignored task

    assert r.status_code == 200, r.text
    a = await _analytics(project_id)
    assert _rates(a) == (10, 5, 2, 3, 70.0, 50.0)
    reopened = next(t for t in a["tasks"] if t["taskId"] == tasks[5])
    assert reopened["taskStatus"] == "IN_PROGRESS"
    assert [x["status"] for x in reopened["assignees"]] == ["SENT"]


async def test_reopening_a_single_member_row_lowers_completion_the_same_way(db_app, user):
    project_id, tasks = await _project_with("Reopen Member", user, ["COMPLETED", "IGNORED"])
    assert _rates(await _analytics(project_id))[4] == 100.0

    r = await _reassign_member(tasks[1], user)

    assert r.status_code == 200, r.text
    assert _rates(await _analytics(project_id)) == (2, 1, 0, 1, 50.0, 50.0)


# ── 7: ignoring an active task raises completion ────────────────────────────────


async def test_ignoring_an_active_task_raises_completion(db_app, user):
    project_id, tasks = await _project_with("Ignore Active", user, ["COMPLETED", "SENT"])
    assert _rates(await _analytics(project_id))[4] == 50.0

    await _do(user, tasks[1], "ignore")

    assert _rates(await _analytics(project_id)) == (2, 1, 1, 0, 100.0, 50.0)


# ── 8: repeated ignore/reassign cycles never double count ───────────────────────


async def test_an_ignored_task_reassigned_many_times_is_never_counted_twice(db_app, user):
    project_id, [task] = await _project_with("Cycles", user, ["IGNORED"])
    for cycle in range(3):
        assert (await _reassign_task(task)).status_code == 200
        a = await _analytics(project_id)
        assert _rates(a) == (1, 0, 0, 1, 0.0, 0.0), cycle
        assert a["statusBreakdown"]["sent"] == 1 and a["statusBreakdown"]["ignored"] == 0
        await _do(user, task, "ignore")
        a = await _analytics(project_id)
        assert _rates(a) == (1, 0, 1, 0, 100.0, 0.0), cycle
        assert a["statusBreakdown"]["ignored"] == 1 and a["statusBreakdown"]["sent"] == 0
        [workload] = a["workload"]
        assert workload["assignedCount"] == 1
    assert len(await _q("SELECT 1 FROM task_assignees WHERE task_id = :t", t=task)) == 1


# ── 9: a task handed from one person to another keeps both workloads accurate ───


async def test_task_handed_to_another_person_keeps_each_persons_workload_accurate(db_app, seed_members):
    a, b, c = _id(), _id(), _id()
    await seed_members(ORG, SENDER, a, b, c)
    task = await _new_task("Handover", a, b)
    project_id = await _project_id(task)
    await _do(a, task, "ignore")

    async with await _as(SENDER) as client:  # A has dropped it: bring C in alongside B
        r = await client.post(f"/api/v1/tasks/{task}/assignees", json={"userIds": [c]})
    assert r.status_code == 200, r.text

    def by_user(analytics: dict) -> dict:
        return {w["assigneeId"]: w for w in analytics["workload"]}

    snap = await _analytics(project_id)
    w = by_user(snap)
    assert (w[a]["assignedCount"], w[a]["ignoredCount"], w[a]["completedCount"]) == (1, 1, 0)
    assert (w[b]["assignedCount"], w[b]["ignoredCount"]) == (1, 0)
    assert (w[c]["assignedCount"], w[c]["ignoredCount"]) == (1, 0)
    assert _rates(snap) == (1, 0, 0, 1, 0.0, 0.0)  # A's Ignore does not close a task B and C still hold

    await _complete(b, task)
    await _complete(c, task)
    snap = await _analytics(project_id)
    # A ignored, B and C completed: the task is completed (an Ignore never holds it open).
    assert _rates(snap) == (1, 1, 0, 0, 100.0, 100.0)
    w = by_user(snap)
    assert w[a]["resolutionRate"] == 100.0 and w[a]["completionRate"] == 0.0
    assert w[b]["completionRate"] == 100.0
    assert snap["completion"]["totalAssignments"] == 3  # one row per person, never one per transition


# ── 10–12: scoping and empty cases ──────────────────────────────────────────────


async def test_projects_do_not_contaminate_each_other(db_app, user):
    p1, _ = await _project_with("Project One", user, ["COMPLETED", "IGNORED"])
    p2, t2 = await _project_with("Project Two", user, ["SENT", "IGNORED", "IGNORED"])
    assert _rates(await _analytics(p1)) == (2, 1, 1, 0, 100.0, 50.0)
    assert _rates(await _analytics(p2)) == (3, 0, 2, 1, pytest.approx(200 / 3), 0.0)

    await _reassign_task(t2[1])
    assert _rates(await _analytics(p1)) == (2, 1, 1, 0, 100.0, 50.0)  # untouched
    assert _rates(await _analytics(p2)) == (3, 0, 1, 2, pytest.approx(100 / 3), 0.0)

    ranked = {p["projectId"]: p for p in (await _overview())["projectPerformance"]}
    assert ranked[p1]["completionRate"] == 100.0 and ranked[p1]["ignoredUniqueTasks"] == 1
    assert ranked[p2]["completionRate"] == pytest.approx(100 / 3) and ranked[p2]["ignoredUniqueTasks"] == 1


async def test_another_organisation_never_sees_or_shifts_the_numbers(db_app, seed_members):
    mine, theirs = _id(), _id()
    await seed_members(ORG, SENDER, mine)
    await seed_members(OTHER_ORG, OTHER_SENDER, theirs)
    p_mine, _ = await _project_with("Shared Name", mine, ["IGNORED", "COMPLETED"])
    task_theirs = await _new_task("Shared Name", theirs, sender=OTHER_SENDER, org=OTHER_ORG)
    await _do_other(theirs, task_theirs)
    p_theirs = await _project_id(task_theirs)

    assert _rates(await _analytics(p_mine)) == (2, 1, 1, 0, 100.0, 50.0)
    assert _rates(await _analytics(p_theirs, OTHER_SENDER, OTHER_ORG)) == (1, 0, 1, 0, 100.0, 0.0)

    async with await _as(SENDER) as c:  # cross-tenant read: 404, existence not disclosed
        assert (await c.get(f"/api/v1/tasks/projects/{p_theirs}/analytics")).status_code == 404

    mine_ov = await _overview()
    theirs_ov = await _overview(OTHER_ORG, OTHER_SENDER)
    assert {p["projectId"] for p in mine_ov["projectPerformance"]} == {p_mine}
    assert {p["projectId"] for p in theirs_ov["projectPerformance"]} == {p_theirs}
    assert mine_ov["completion"]["totalUniqueTasks"] == 2 and theirs_ov["completion"]["totalUniqueTasks"] == 1
    assert mine_ov["statusBreakdown"]["ignored"] == 1 and theirs_ov["statusBreakdown"]["ignored"] == 1
    assert [w["assigneeId"] for w in theirs_ov["workload"]] == [theirs]


async def _do_other(user_id: str, task_id: str) -> None:
    r = await _act(user_id, task_id, "ignore", org=OTHER_ORG)
    assert r.status_code == 200, r.text


async def test_empty_project_and_empty_org_never_report_a_misleading_completion(db_app, user):
    empty = await _overview()
    assert empty["completion"]["uniqueTaskCompletionRate"] == 0.0
    assert empty["completion"]["workCompletionRate"] == 0.0
    assert empty["projectPerformance"] == []

    # A project with no tasks yet is listed (not started), at 0% — not 100%, and no division by zero.
    from app.projects import resolve_or_create_project

    resolution = await resolve_or_create_project(ORG, SENDER, "Not Started")
    row = next(p for p in (await _overview())["projectPerformance"] if p["projectId"] == resolution.project_id)
    assert (row["totalUniqueTasks"], row["completedUniqueTasks"], row["ignoredUniqueTasks"]) == (0, 0, 0)
    assert row["completionRate"] == 0.0 and row["workCompletionRate"] == 0.0 and row["trendPct"] is None
    assert (await _complete_project(resolution.project_id)).status_code == 409  # "project has no tasks"


# ── 13–14: history stays, reads follow every transition immediately ─────────────


async def test_the_ignored_history_survives_a_reassignment(db_app, user):
    _, [task] = await _project_with("Audit", user, ["IGNORED"])
    before = (await _q("SELECT status_version, ignored_at, sender_dismissed FROM task_assignees WHERE task_id = :t", t=task))[0]
    assert before.ignored_at is not None

    assert (await _reassign_task(task)).status_code == 200

    after = (await _q(
        "SELECT status, status_version, ignored_at, reassign_count, reassigned_at "
        "FROM task_assignees WHERE task_id = :t", t=task))[0]
    assert after.status == "SENT" and after.status_version == before.status_version + 1
    assert after.ignored_at == before.ignored_at  # the ignore timestamp is history: never rewritten or cleared
    assert after.reassign_count == 1 and after.reassigned_at is not None
    rows = await _q("SELECT payload FROM outbox WHERE kafka_key = :t ORDER BY created_at, id", t=task)
    types = [(json.loads(r.payload) if isinstance(r.payload, str) else r.payload)["type"] for r in rows]
    assert types.index("task.ignored") < len(types) - 1 - types[::-1].index("task.assigned")  # both events kept, in order
    assert types.count("task.ignored") == 1 and types.count("task.assigned") == 2


async def test_analytics_are_never_stale_after_a_lifecycle_transition(db_app, user):
    """task-svc keeps no analytics cache (every read aggregates the live rows), so the
    first read after a transition must already show it — checked after every step."""
    project_id, [t1, t2] = await _project_with("Fresh", user, ["SENT", "SENT"])
    seen = [_rates(await _analytics(project_id))[4]]
    await _do(user, t1, "ignore"); seen.append(_rates(await _analytics(project_id))[4])
    await _complete(user, t2); seen.append(_rates(await _analytics(project_id))[4])
    await _reassign_task(t1); seen.append(_rates(await _analytics(project_id))[4])
    await _do(user, t1, "ignore"); seen.append(_rates(await _analytics(project_id))[4])
    assert seen == [0.0, 50.0, 100.0, 50.0, 100.0]
    # The workspace rollup reads the same rows, so it agrees at the end.
    row = next(p for p in (await _overview())["projectPerformance"] if p["projectId"] == project_id)
    assert row["completionRate"] == 100.0


# ── 15: concurrent reassignment + status updates never leave the aggregates inconsistent ─


async def test_concurrent_reassignments_and_transitions_leave_consistent_aggregates(db_app, seed_members):
    users = [_id() for _ in range(6)]
    await seed_members(ORG, SENDER, *users)
    tasks = [await _new_task("Concurrent", u) for u in users]
    project_id = await _project_id(tasks[0])
    for u, t in zip(users[:3], tasks[:3], strict=True):
        await _do(u, t, "ignore")

    # Reopen the three ignored rows while the other three people complete theirs, all at once.
    jobs = [_reassign_member(t, u) for u, t in zip(users[:3], tasks[:3], strict=True)]
    jobs += [_complete(u, t) for u, t in zip(users[3:], tasks[3:], strict=True)]
    await asyncio.gather(*jobs)

    a = await _analytics(project_id)
    rows = await _q("SELECT status, count(*) AS n FROM task_assignees GROUP BY status")
    by_status = {r.status: r.n for r in rows}
    assert by_status == {"SENT": 3, "COMPLETED": 3}
    # The aggregate equals what the raw rows say — independently derived, not read back from the service.
    assert _rates(a) == (6, 3, 0, 3, 50.0, 50.0)
    assert a["statusBreakdown"]["sent"] == 3 and a["statusBreakdown"]["completed"] == 3 and a["statusBreakdown"]["ignored"] == 0
    c = a["completion"]
    assert c["completedUniqueTasks"] + c["ignoredUniqueTasks"] + c["abandonedUniqueTasks"] + c["remainingUniqueTasks"] == c["totalUniqueTasks"]


# ── Workspace Analytics: every component keeps Completed and Ignored apart ──────


async def test_person_workload_status_distribution_and_flow_keep_ignored_separate(db_app, user):
    project_id, tasks = await _project_with("Overview", user, ["COMPLETED", "COMPLETED", "IGNORED", "IGNORED", "SENT"])

    ov = await _overview()
    [w] = ov["workload"]
    # Person Workload: completed work, ignored work and active work are each their own column.
    assert (w["assignedCount"], w["completedCount"], w["ignoredCount"], w["inProgressCount"]) == (5, 2, 2, 1)
    assert w["completionRate"] == 40.0  # productive output: ignored work is not output
    assert w["resolutionRate"] == 80.0  # lifecycle closure
    # Status Distribution keeps Ignored its own category.
    assert ov["statusBreakdown"]["ignored"] == 2 and ov["statusBreakdown"]["completed"] == 2
    # Project Performance: 4 of 5 closed, 2 of 5 actually completed.
    [p] = [p for p in ov["projectPerformance"] if p["projectId"] == project_id]
    assert (p["completedUniqueTasks"], p["ignoredUniqueTasks"], p["remainingUniqueTasks"]) == (2, 2, 1)
    assert p["completionRate"] == 80.0 and p["workCompletionRate"] == 40.0
    # KPIs: "completed" never includes the ignored tasks.
    assert ov["kpis"]["completed"]["value"] == 2
    # Activity Pulse: an ignored task is not a successful completion, and is reported on its own series.
    assert sum(d["tasksCompleted"] for d in ov["dailyActivity"]) == 2
    assert sum(d["tasksIgnored"] for d in ov["dailyActivity"]) == 2
    # Status Flow: one event per row that ENTERED each status.
    assert sum(d["completed"] for d in ov["statusFlow"]) == 2 and sum(d["ignored"] for d in ov["statusFlow"]) == 2

    assert (await _reassign_task(tasks[2])).status_code == 200

    ov = await _overview()
    [w] = ov["workload"]
    assert (w["assignedCount"], w["completedCount"], w["ignoredCount"], w["inProgressCount"]) == (5, 2, 1, 2)
    assert w["resolutionRate"] == 60.0 and w["completionRate"] == 40.0
    assert ov["statusBreakdown"]["ignored"] == 1 and ov["statusBreakdown"]["sent"] == 2
    [p] = [p for p in ov["projectPerformance"] if p["projectId"] == project_id]
    assert (p["ignoredUniqueTasks"], p["remainingUniqueTasks"], p["completionRate"]) == (1, 2, 60.0)
    # History is not rewritten: the ignore stays in the Activity Pulse / Status Flow on the day it happened.
    # (Status Flow keys "sent" off the row's single assigned_at, which a reassignment moves to now — there is
    # no status-history table to keep both — so only the ignored events are asserted here.)
    assert sum(d["tasksIgnored"] for d in ov["dailyActivity"]) == 2
    assert sum(d["ignored"] for d in ov["statusFlow"]) == 2


async def test_project_trend_uses_lifecycle_completion_in_both_windows(db_app, user):
    from sqlalchemy import text as sql

    project_id, _ = await _project_with("Trend", user, ["SENT"])
    now = datetime.now(timezone.utc)
    # One task in the PREVIOUS 7-day window that was ignored (100% lifecycle then), plus the SENT one now (0%).
    old = _id()
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(sql("SELECT set_config('app.bypass_rls', 'on', true)"))
        await conn.execute(
            sql("INSERT INTO tasks (id, org_id, sender_id, title_enc, project_id, created_at) "
                "SELECT :id, :org, :s, title_enc, :p, :c FROM tasks WHERE project_id = :p LIMIT 1"),
            {"id": old, "org": ORG, "s": SENDER, "p": project_id, "c": now - timedelta(days=10)},
        )
        await conn.execute(
            sql("INSERT INTO task_assignees (task_id, org_id, assignee_id, status, assigned_at, ignored_at) "
                "VALUES (:t, :o, :a, 'IGNORED', now(), now())"),
            {"t": old, "o": ORG, "a": user},
        )
    today = now.date()
    ov = await _overview(**{"from": (today - timedelta(days=6)).isoformat(), "to": today.isoformat()})
    [row] = [p for p in ov["projectPerformance"] if p["projectId"] == project_id]
    assert row["completionRate"] == 0.0
    assert row["trendPct"] == pytest.approx(-100.0)  # 0% now vs 100% (an ignored task counts) before


# ── The complete-project gate follows the same rule ─────────────────────────────


async def test_a_project_of_completed_and_ignored_tasks_can_be_completed(db_app, user):
    project_id, _ = await _project_with("Closable", user, ["COMPLETED", "IGNORED", "IGNORED"])
    r = await _complete_project(project_id)
    assert r.status_code == 200, r.text
    assert r.json()["status"] == "COMPLETED"


async def test_a_wholly_ignored_project_can_be_completed(db_app, user):
    project_id, _ = await _project_with("Only Ignored", user, ["IGNORED", "IGNORED"])
    assert (await _complete_project(project_id)).status_code == 200


async def test_reassigning_an_ignored_task_blocks_project_completion_again(db_app, user):
    project_id, tasks = await _project_with("Reopened Blocks", user, ["COMPLETED", "IGNORED"])
    await _reassign_task(tasks[1])
    r = await _complete_project(project_id)
    assert r.status_code == 409, r.text
    await _do(user, tasks[1], "ignore")
    assert (await _complete_project(project_id)).status_code == 200


async def test_a_task_someone_left_is_still_not_closed(db_app, seed_members):
    a, b = _id(), _id()
    await seed_members(ORG, SENDER, a, b)
    task = await _new_task("Left Stays Open", a, b)
    await _do(a, task, "acknowledge", "leave")
    await _do(b, task, "ignore")
    project_id = await _project_id(task)
    snap = await _analytics(project_id)
    assert snap["completion"]["abandonedUniqueTasks"] == 1 and snap["completion"]["uniqueTaskCompletionRate"] == 0.0
    assert [t["taskStatus"] for t in snap["tasks"]] == ["ABANDONED"]
    assert (await _complete_project(project_id)).status_code == 409


# ── Single task and channel views use the same rule ─────────────────────────────


async def test_single_task_analytics_reports_an_ignored_task_as_ignored_not_completed(db_app, user):
    _, [task] = await _project_with("Single", user, ["IGNORED"])
    async with await _as(SENDER) as c:
        r = await c.get(f"/api/v1/tasks/{task}/analytics")
    assert r.status_code == 200, r.text
    c_ = r.json()["completion"]
    assert (c_["completedUniqueTasks"], c_["ignoredUniqueTasks"], c_["abandonedUniqueTasks"], c_["remainingUniqueTasks"]) == (0, 1, 0, 0)
    assert c_["uniqueTaskCompletionRate"] == 100.0 and c_["workCompletionRate"] == 0.0
    assert r.json()["statusBreakdown"]["ignored"] == 1


# ── The sender sees a reassigned task again ─────────────────────────────────────


async def test_a_reassigned_ignored_task_is_visible_to_the_sender_again(db_app, user):
    """Ignore hides the row from the sender's default Sent view (sender_dismissed). Reassigning
    puts the task back in front of that person, so it must come back to the sender too."""
    _, [task] = await _project_with("Sent View", user, ["IGNORED"])
    async with await _as(SENDER) as c:
        assert [t["taskId"] for t in (await c.get("/api/v1/tasks/sent")).json()] == []
    assert (await _reassign_task(task)).status_code == 200
    async with await _as(SENDER) as c:
        sent = (await c.get("/api/v1/tasks/sent")).json()
    assert [t["taskId"] for t in sent] == [task]
    assert sent[0]["assignees"][0]["status"] == "SENT"
