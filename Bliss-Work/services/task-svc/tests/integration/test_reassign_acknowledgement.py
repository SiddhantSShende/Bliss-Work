"""Acknowledging a REASSIGNED task — what the assignee's client needs from task-svc.

`POST /tasks/{id}/reassign` reopens a COMPLETED task for the people who completed it.
Each reopened assignment now carries `reassignCount` / `reassignedAt` (migration 014),
and the assignee reads them from the inbox and detail routes; the acknowledgement is the
existing `POST /tasks/{id}/assignees/me/acknowledge`. These tests pin the behaviour the
Acknowledge button relies on, on a real Postgres with RLS, through the real routes:

  * a first-time assignment is not marked as reassigned;
  * a reopened one is, with a fresh requirement to acknowledge;
  * only the assignee can acknowledge their own assignment — never the allocator, a
    co-assignee for someone else, or another org's user;
  * acknowledging twice is safe;
  * reopening again resets the acknowledgement for the new count.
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


async def _complete(user_id: str, task_id: str) -> None:
    for action in ("acknowledge", "complete"):
        r = await _act(user_id, task_id, action)
        assert r.status_code == 200, r.text


async def _reassign(task_id: str) -> httpx.Response:
    async with await _as(SENDER) as c:
        return await c.post(f"/api/v1/tasks/{task_id}/reassign")


async def _detail(user_id: str, task_id: str) -> dict:
    async with await _as(user_id) as c:
        r = await c.get(f"/api/v1/tasks/{task_id}/detail")
    assert r.status_code == 200, r.text
    return r.json()


async def _inbox_row(user_id: str, task_id: str) -> dict:
    async with await _as(user_id) as c:
        r = await c.get("/api/v1/tasks/inbox")
    assert r.status_code == 200, r.text
    return next(t for t in r.json() if t["taskId"] == task_id)


async def _ack_events(task_id: str) -> int:
    rows = await _q("SELECT payload FROM outbox WHERE kafka_key = :t AND payload->>'type' = 'task.acknowledged'", t=task_id)
    return len(rows)


async def test_a_first_assignment_is_not_marked_as_reassigned(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)

    d = await _detail(a, task_id)

    assert d["reassignCount"] == 0 and d["reassignedAt"] is None
    assert d["myStatus"] == "SENT" and "ACKNOWLEDGE" in d["actions"]
    assert (await _inbox_row(a, task_id))["reassignCount"] == 0


async def test_a_reopened_assignment_is_marked_and_owes_a_fresh_acknowledgement(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)
    await _complete(a, task_id)
    done = await _detail(a, task_id)
    assert done["myStatus"] == "COMPLETED" and done["acknowledgedAt"] is not None and done["reassignCount"] == 0

    assert (await _reassign(task_id)).status_code == 200

    for view in (await _detail(a, task_id), await _inbox_row(a, task_id)):
        assert view["reassignCount"] == 1
        assert view["reassignedAt"] is not None
        assert view["myStatus"] == "SENT"
        assert view["acknowledgedAt"] is None  # the earlier acknowledgement does not carry over
        assert "ACKNOWLEDGE" in view["actions"]


async def test_the_assignee_acknowledges_the_reassignment_and_it_sticks(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)
    await _complete(a, task_id)
    await _reassign(task_id)

    r = await _act(a, task_id, "acknowledge")

    assert r.status_code == 200, r.text
    assert r.json()["status"] == "ACKNOWLEDGED"
    d = await _detail(a, task_id)  # a fresh read, as after reopening the app
    assert d["myStatus"] == "ACKNOWLEDGED"
    assert d["acknowledgedAt"] is not None
    assert d["reassignCount"] == 1 and d["reassignedAt"] is not None
    assert "ACKNOWLEDGE" not in d["actions"] and "COMPLETE" in d["actions"]


async def test_acknowledging_twice_is_safe_and_emits_one_event(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)
    await _complete(a, task_id)
    await _reassign(task_id)
    before = await _ack_events(task_id)

    first = await _act(a, task_id, "acknowledge")
    second = await _act(a, task_id, "acknowledge")

    assert first.status_code == 200 and second.status_code == 200
    assert first.json() == second.json()  # same status, same version: nothing happened twice
    assert await _ack_events(task_id) == before + 1


async def test_nobody_else_can_acknowledge_on_the_assignees_behalf(db_app, seed_members):
    a, bystander, other_org_user = _id(), _id(), _id()
    await seed_members(ORG, a, bystander)
    await seed_members(OTHER_ORG, other_org_user)
    task_id = await _new_task(a)
    await _complete(a, task_id)
    await _reassign(task_id)

    # The allocator, a member who is not on the task, and a user of another org.
    for who, org in ((SENDER, ORG), (bystander, ORG), (other_org_user, OTHER_ORG)):
        r = await _act(who, task_id, "acknowledge", org)
        assert r.status_code == 404, (who, r.text)

    d = await _detail(a, task_id)
    assert d["myStatus"] == "SENT" and d["acknowledgedAt"] is None


async def test_one_assignees_acknowledgement_does_not_count_for_another(db_app, seed_members):
    a, b = _id(), _id()
    await seed_members(ORG, a, b)
    task_id = await _new_task(a, b)
    for u in (a, b):
        await _complete(u, task_id)
    await _reassign(task_id)

    assert (await _act(a, task_id, "acknowledge")).status_code == 200

    assert (await _detail(a, task_id))["myStatus"] == "ACKNOWLEDGED"
    b_view = await _detail(b, task_id)
    assert b_view["myStatus"] == "SENT" and b_view["acknowledgedAt"] is None
    assert b_view["reassignCount"] == 1 and "ACKNOWLEDGE" in b_view["actions"]


async def test_reassigning_again_resets_the_acknowledgement_for_the_new_count(db_app, seed_members):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _new_task(a)
    await _complete(a, task_id)
    await _reassign(task_id)
    assert (await _act(a, task_id, "acknowledge")).status_code == 200
    assert (await _act(a, task_id, "complete")).status_code == 200
    first = await _detail(a, task_id)
    assert first["reassignCount"] == 1 and first["acknowledgedAt"] is not None

    assert (await _reassign(task_id)).status_code == 200

    second = await _detail(a, task_id)
    assert second["reassignCount"] == 2
    assert second["myStatus"] == "SENT" and second["acknowledgedAt"] is None
    assert second["reassignedAt"] > first["reassignedAt"]
    assert "ACKNOWLEDGE" in second["actions"]
    assert (await _act(a, task_id, "acknowledge")).status_code == 200
    assert (await _detail(a, task_id))["acknowledgedAt"] is not None


async def test_only_reopened_assignments_are_counted(db_app, seed_members):
    done, left = _id(), _id()
    await seed_members(ORG, done, left)
    task_id = await _new_task(done, left)
    await _complete(done, task_id)
    await _act(left, task_id, "acknowledge")
    assert (await _act(left, task_id, "leave")).status_code == 200

    assert (await _reassign(task_id)).status_code == 200

    assert (await _detail(done, task_id))["reassignCount"] == 1
    assert (await _detail(left, task_id))["reassignCount"] == 0  # LEFT stands; it was not reopened
