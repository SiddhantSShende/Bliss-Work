"""DA-02 / TEN-01 (2026-12-09 bug hunt, decision approved the same day).

An ordinary org member used to be able to name an EXISTING project — by legacy title,
`newProjectName`, `projectId`, or a `POST /projects` name collision — put themselves on
a task in it, and so be synced into its private channel (chat history, files) and see its
analytics: creating the task made them "authorized" by the very rule they were bypassing.

Rule now: filing into an existing project is allowed to its creator, an org admin, or a
member already authorized by the project (sender/assignee of one of its tasks/schedules).
Anyone else gets 403 and NOTHING is written: no task, no assignee row, no channel sync.
Creating a NEW project is unaffected (the creator becomes its owner).
"""
from __future__ import annotations

import uuid

import httpx
import pytest

from tests.integration.test_projects import ORG, SENDER, _id, _q, project_calls  # noqa: F401

pytestmark = pytest.mark.integration

PROJECT = "Secret Project"


async def _as(user_id: str, roles: tuple[str, ...] = ("member",)) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(
        user_id=user_id, org_id=ORG, roles=list(roles), username="u"
    )
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


async def _post_task(user_id: str, payload: dict, roles: tuple[str, ...] = ("member",)) -> httpx.Response:
    async with await _as(user_id, roles) as client:
        return await client.post("/api/v1/tasks", json=payload)


def _legacy(assignee: str, project: str = PROJECT) -> dict:
    return {"taskTitle": "x", "title": project, "assigneeIds": [assignee]}


async def _world(seed_members, project_calls):
    """SENDER owns PROJECT and has assigned `member` to it; `outsider` is just an org member."""
    member, outsider, other = _id(), _id(), _id()
    await seed_members(ORG, member, outsider, other)
    created = await _post_task(SENDER, _legacy(member))
    assert created.status_code == 201, created.text
    project_id = str((await _q("SELECT id FROM projects WHERE org_id = :o", o=ORG))[0].id)
    project_calls["synced"].clear()
    return project_id, member, outsider, other


async def _nothing_written(project_calls, tasks_before: int) -> None:
    assert (await _q("SELECT count(*) FROM tasks WHERE org_id = :o", o=ORG))[0][0] == tasks_before
    assert project_calls["synced"] == [], "a denied filing must not sync anyone into the project channel"


async def test_outsider_cannot_file_by_legacy_title_or_join_the_channel(db_app, seed_members, project_calls):
    project_id, _member, outsider, _ = await _world(seed_members, project_calls)
    denied = await _post_task(outsider, _legacy(outsider, "  secret   PROJECT "))
    assert denied.status_code == 403, denied.text
    assert "not a member" in denied.text
    await _nothing_written(project_calls, tasks_before=1)
    # and the project stays invisible to them (list + analytics rely on the same predicate)
    async with await _as(outsider) as client:
        assert (await client.get("/api/v1/projects")).json() == []
        assert (await client.get(f"/api/v1/projects/{project_id}")).status_code == 404


async def test_outsider_cannot_file_by_project_id(db_app, seed_members, project_calls):
    project_id, _member, outsider, _ = await _world(seed_members, project_calls)
    denied = await _post_task(outsider, {"projectId": project_id, "assigneeIds": [outsider]})
    assert denied.status_code == 403, denied.text
    await _nothing_written(project_calls, tasks_before=1)


async def test_outsider_cannot_file_by_new_project_name_collision(db_app, seed_members, project_calls):
    # Two people is what makes the server honour newProjectName (allocation rule B/E/G/H);
    # with a single assignee the name is ignored and no project is involved at all.
    _pid, _member, outsider, other = await _world(seed_members, project_calls)
    denied = await _post_task(
        outsider, {"newProjectName": "secret project", "assigneeIds": [outsider, other]}
    )
    assert denied.status_code == 403, denied.text
    await _nothing_written(project_calls, tasks_before=1)


async def test_outsider_cannot_file_a_scheduled_task_into_it(db_app, seed_members, project_calls):
    from datetime import datetime, timedelta, timezone

    _pid, _member, outsider, _ = await _world(seed_members, project_calls)
    when = (datetime.now(timezone.utc) + timedelta(days=1)).isoformat()
    denied = await _post_task(
        outsider, {**_legacy(outsider), "allocation": "SCHEDULED", "scheduledFor": when}
    )
    assert denied.status_code == 403, denied.text
    assert (await _q("SELECT count(*) FROM task_schedules WHERE org_id = :o", o=ORG))[0][0] == 0


async def test_project_name_collision_on_create_project_does_not_hand_over_the_project(
    db_app, seed_members, project_calls, monkeypatch
):
    from app.routes import projects_write

    project_id, _member, outsider, _ = await _world(seed_members, project_calls)

    async def two_members(channel_id, org_id, caller_id):
        return [_id(), _id()]

    monkeypatch.setattr(projects_write, "fetch_channel_members", two_members)
    body = {"name": PROJECT, "channelIds": [str(uuid.uuid4())]}
    async with await _as(outsider) as client:
        denied = await client.post("/api/v1/projects", json=body)
    assert denied.status_code == 403, denied.text
    assert project_id not in denied.text and "channelId" not in denied.text
    async with await _as(SENDER) as client:            # the owner's own retry keeps working
        again = await client.post("/api/v1/projects", json=body)
    assert again.status_code == 201 and again.json()["id"] == project_id


async def test_owner_org_admin_and_authorized_assignee_can_still_file(db_app, seed_members, project_calls):
    project_id, member, outsider, other = await _world(seed_members, project_calls)
    owner = await _post_task(SENDER, _legacy(other))
    assert owner.status_code == 201, owner.text
    admin = await _post_task(outsider, _legacy(other), roles=("org_admin",))
    assert admin.status_code == 201, admin.text
    # `member` was explicitly assigned by the owner, so they are an authorized project member
    assigned = await _post_task(member, {"projectId": project_id, "assigneeIds": [other]})
    assert assigned.status_code == 201, assigned.text
    assert (await _q("SELECT count(*) FROM tasks WHERE org_id = :o", o=ORG))[0][0] == 4


async def test_outsider_can_still_create_their_own_new_project(db_app, seed_members, project_calls):
    _pid, _member, outsider, other = await _world(seed_members, project_calls)
    created = await _post_task(outsider, _legacy(other, "Brand New Project"))
    assert created.status_code == 201, created.text
    row = (await _q("SELECT created_by FROM projects WHERE org_id = :o ORDER BY created_at DESC LIMIT 1", o=ORG))[0]
    assert str(row.created_by) == outsider
