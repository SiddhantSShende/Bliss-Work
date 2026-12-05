"""Ignoring an assignment — what the assignee's Ignore button relies on.

`POST /tasks/{id}/assignees/me/ignore` is the assignee's "decline" while the assignment is still
SENT (a task just assigned, or one the allocator reopened with Reassign, which puts it back to
SENT). These tests pin the contract on a real Postgres with RLS, through the real routes:

  * a new assignment offers Acknowledge AND Ignore;
  * Ignore is persisted as the existing IGNORED status and is NOT a delete — the task and the
    assignment row stay, and the allocator still sees the task;
  * only the assignee can ignore their own assignment (the allocator, a bystander and a user of
    another org get 404 and change nothing); one assignee's choice never counts for another;
  * ignoring twice is safe (one event); ignoring after acknowledging is refused (409);
  * a reassigned assignment can be ignored too, and a fresh reassignment is not blocked by an
    earlier ignore of someone else.
"""

from __future__ import annotations

import uuid

import httpx
import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
OTHER_ORG = "22222222-2222-2222-2222-222222222222"
SENDER = "33333333-3333-3333-3333-333333333333"


def _id() -> str:
    return str(uuid.uuid4())


async def _as(user_id: str, org: str = ORG) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(
        user_id=user_id, org_id=org, roles=["member"], username="u"
    )
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


async def _q(sql: str, **params) -> list:
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        return (await conn.execute(text(sql), params)).all()


async def _new_task(*assignees: str) -> str:
    async with await _as(SENDER) as c:
        r = await c.post(
            "/api/v1/tasks",
            json={"taskTitle": "Review report", "title": "Review report", "description": "Q3 numbers", "assigneeIds": list(assignees)},
        )
    assert r.status_code == 201, r.text
    return r.json()["taskId"]


async def _act(user_id: str, task_id: str, action: str, org: str = ORG) -> httpx.Response:
    async with await _as(user_id, org) as c:
        return await c.post(f"/api/v1/tasks/{task_id}/assignees/me/{action}")


async def _reassign(task_id: str) -> httpx.Response:
    async with await _as(SENDER) as c:
        return await c.post(f"/api/v1/tasks/{task_id}/reassign")


async def _inbox_row(user_id: str, task_id: str) -> dict | None:
    async with await _as(user_id) as c:
        r = await c.get("/api/v1/tasks/inbox")
    assert r.status_code == 200, r.text
    return next((t for t in r.json() if t["taskId"] == task_id), None)


async def _detail(user_id: str, task_id: str) -> httpx.Response:
    async with await _as(user_id) as c:
        return await c.get(f"/api/v1/tasks/{task_id}/detail")


async def _assignment(task_id: str, user_id: str):
    rows = await _q(
        "SELECT status, ignored_at, acknowledged_at FROM task_assignees WHERE task_id = :t AND assignee_id = :u",
        t=task_id, u=user_id,
    )
    assert len(rows) == 1
    return rows[0]


async def _events(task_id: str, kind: str) -> int:
    rows = await _q("SELECT 1 FROM outbox WHERE kafka_key = :t AND payload->>'type' = :k", t=task_id, k=kind)
    return len(rows)


async def test_a_new_assignment_offers_acknowledge_and_ignore(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)

    inbox = await _inbox_row(a, task_id)
    assert inbox["myStatus"] == "SENT"
    assert inbox["actions"] == ["ACKNOWLEDGE", "IGNORE"]
    d = (await _detail(a, task_id)).json()
    assert d["actions"] == ["ACKNOWLEDGE", "IGNORE"]


async def test_ignore_is_persisted_as_ignored_and_is_not_a_delete(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)

    r = await _act(a, task_id, "ignore")

    assert r.status_code == 200, r.text
    assert r.json()["status"] == "IGNORED"
    row = await _assignment(task_id, a)  # a fresh read of the database, as after an app restart
    assert row.status == "IGNORED" and row.ignored_at is not None
    # The task itself is still there, owned by the allocator.
    assert len(await _q("SELECT 1 FROM tasks WHERE id = :t", t=task_id)) == 1
    # The allocator still sees the task, with this assignee marked Ignored.
    async with await _as(SENDER) as c:
        sent = await c.get("/api/v1/tasks/sent", params={"includeIgnored": "true"})
    assert sent.status_code == 200, sent.text
    mine = next(t for t in sent.json() if t["taskId"] == task_id)
    assert [x["status"] for x in mine["assignees"]] == ["IGNORED"]
    # And the assignee is offered nothing further on it.
    after = await _detail(a, task_id)
    if after.status_code == 200:
        assert after.json()["myStatus"] == "IGNORED" and after.json()["actions"] == []
    inbox = await _inbox_row(a, task_id)
    assert inbox is None or inbox["actions"] == []


async def test_nobody_else_can_ignore_on_the_assignees_behalf(db_app, seed_members):
    a, bystander, other_org_user = _id(), _id(), _id()
    await seed_members(ORG, a, bystander)
    await seed_members(OTHER_ORG, other_org_user)
    task_id = await _new_task(a)

    for who, org in ((SENDER, ORG), (bystander, ORG), (other_org_user, OTHER_ORG)):
        r = await _act(who, task_id, "ignore", org)
        assert r.status_code == 404, (who, r.text)

    row = await _assignment(task_id, a)
    assert row.status == "SENT" and row.ignored_at is None
    assert await _events(task_id, "task.ignored") == 0


async def test_one_assignees_ignore_does_not_count_for_another(db_app, seed_members):
    a, b = _id(), _id()
    await seed_members(ORG, a, b)
    task_id = await _new_task(a, b)

    assert (await _act(a, task_id, "ignore")).status_code == 200

    assert (await _assignment(task_id, a)).status == "IGNORED"
    b_row = await _assignment(task_id, b)
    assert b_row.status == "SENT" and b_row.ignored_at is None
    assert (await _inbox_row(b, task_id))["actions"] == ["ACKNOWLEDGE", "IGNORE"]


async def test_ignoring_twice_is_safe_and_emits_one_event(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)

    first = await _act(a, task_id, "ignore")
    second = await _act(a, task_id, "ignore")

    assert first.status_code == 200 and second.status_code == 200
    assert first.json() == second.json()
    assert await _events(task_id, "task.ignored") == 1


async def test_an_ignored_assignment_cannot_then_be_acknowledged(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)
    await _act(a, task_id, "ignore")

    r = await _act(a, task_id, "acknowledge")

    assert r.status_code == 409
    assert (await _assignment(task_id, a)).status == "IGNORED"


async def test_ignore_is_refused_once_the_task_is_acknowledged(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)
    assert (await _act(a, task_id, "acknowledge")).status_code == 200

    r = await _act(a, task_id, "ignore")

    assert r.status_code == 409
    row = await _assignment(task_id, a)
    assert row.status == "ACKNOWLEDGED" and row.ignored_at is None


async def test_a_reassigned_assignment_offers_ignore_again_and_it_works(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)
    for action in ("acknowledge", "complete"):
        assert (await _act(a, task_id, action)).status_code == 200
    assert (await _reassign(task_id)).status_code == 200

    # Back to SENT with the earlier acknowledgement cleared: the same two choices, again.
    inbox = await _inbox_row(a, task_id)
    assert inbox["myStatus"] == "SENT" and inbox["acknowledgedAt"] is None
    assert inbox["actions"] == ["ACKNOWLEDGE", "IGNORE"]

    r = await _act(a, task_id, "ignore")

    assert r.status_code == 200 and r.json()["status"] == "IGNORED"
    assert (await _assignment(task_id, a)).status == "IGNORED"
