"""`GET /api/v1/tasks/{id}/detail` end to end against the real schema and RLS role.

Regression: the deployed build (e280d680) raised NameError (a stray `participants_text` in this handler's SQL) on
EVERY call, i.e. HTTP 500 for each detail request. These tests fail against that build and pin the endpoint's
behaviour for the cases a user can reach: participants, a task with only the caller, a missing task, a task the
caller is not assigned to, another organisation, a terminal status, an assignee with no user_projection row, and
an unauthenticated call. The no-database twin is tests/test_task_detail_unit.py.
"""
from __future__ import annotations

import uuid

import httpx
import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "77777777-7777-7777-7777-777777777771"
OTHER_ORG = "77777777-7777-7777-7777-777777777772"
SENDER = "99999999-9999-9999-9999-999999999991"
A = "88888888-8888-8888-8888-888888888881"
B = "88888888-8888-8888-8888-888888888882"
C = "88888888-8888-8888-8888-888888888883"
OUTSIDER = "88888888-8888-8888-8888-888888888889"  # a member of ORG who is NOT assigned
FOREIGN = "88888888-8888-8888-8888-88888888888a"  # a member of OTHER_ORG


def _client(user_id: str, org_id: str) -> httpx.AsyncClient:
    from app.auth import Principal, require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: Principal(
        user_id=user_id, org_id=org_id, roles=["member"], username="u"
    )
    return httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")


async def _seed(task_id: str, assignees: dict[str, str], *, projection: dict[str, tuple[str, str]], org: str = ORG,
                title: str = "Quarterly report", description: str = "Numbers", review: str | None = None) -> None:
    """`assignees` maps user id -> status; `projection` maps user id -> (username, display name)."""
    from app.db import get_engine
    from crypto import cryptor

    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        t_enc = await cryptor().encrypt(conn, org, title)
        d_enc = await cryptor().encrypt(conn, org, description)
        r_enc = await cryptor().encrypt(conn, org, review) if review is not None else None
        await conn.execute(
            text("INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) VALUES (:id, :o, :s, :t, :d)"),
            {"id": task_id, "o": org, "s": SENDER, "t": t_enc, "d": d_enc},
        )
        for uid, (uname, dname) in projection.items():
            await conn.execute(
                text("INSERT INTO user_projection (user_id, org_id, username, display_name) VALUES (:u, :o, :n, :d) "
                     "ON CONFLICT (user_id) DO NOTHING"),
                {"u": uid, "o": org, "n": uname, "d": dname},
            )
        for uid, status in assignees.items():
            await conn.execute(
                text("INSERT INTO task_assignees (task_id, org_id, assignee_id, status, review_enc) "
                     "VALUES (:t, :o, :a, :s, :r)"),
                {"t": task_id, "o": org, "a": uid, "s": status, "r": r_enc if uid == A else None},
            )


PROJ = {
    SENDER: ("sender", "Sam Sender"), A: ("alice", "Alice A"), B: ("bob", "Bob B"), C: ("carol", "Carol C"),
}


async def test_detail_with_participants_returns_every_assignee_with_names_and_status(db_app):
    tid = str(uuid.uuid4())
    await _seed(tid, {A: "ACKNOWLEDGED", B: "SENT", C: "COMPLETED"}, projection=PROJ)
    async with _client(A, ORG) as c:
        r = await c.get(f"/api/v1/tasks/{tid}/detail")
    assert r.status_code == 200, r.text
    d = r.json()
    assert d["taskId"] == tid and d["orgId"] == ORG and d["title"] == "Quarterly report" and d["description"] == "Numbers"
    assert d["myStatus"] == "ACKNOWLEDGED" and d["senderUsername"] == "sender" and d["senderDisplayName"] == "Sam Sender"
    by_user = {p["userId"]: p for p in d["participants"]}
    assert set(by_user) == {A, B, C}
    assert by_user[B] == {"userId": B, "username": "bob", "displayName": "Bob B", "status": "SENT"}
    assert by_user[C]["status"] == "COMPLETED"


async def test_detail_for_a_task_with_only_the_caller_lists_just_the_caller(db_app):
    tid = str(uuid.uuid4())
    await _seed(tid, {A: "SENT"}, projection=PROJ)
    async with _client(A, ORG) as c:
        r = await c.get(f"/api/v1/tasks/{tid}/detail")
    assert r.status_code == 200, r.text
    assert [p["userId"] for p in r.json()["participants"]] == [A]


async def test_detail_survives_assignees_without_a_user_projection_row(db_app):
    """The participants/sender joins are LEFT JOINs: a missing projection row must give empty names, not a 500/404."""
    tid = str(uuid.uuid4())
    await _seed(tid, {A: "SENT", B: "SENT"}, projection={})
    async with _client(A, ORG) as c:
        r = await c.get(f"/api/v1/tasks/{tid}/detail")
    assert r.status_code == 200, r.text
    d = r.json()
    assert d["senderUsername"] == "" and d["senderDisplayName"] == ""
    assert {p["userId"]: (p["username"], p["displayName"]) for p in d["participants"]} == {A: ("", ""), B: ("", "")}


@pytest.mark.parametrize("status", ["COMPLETED", "IGNORED", "LEFT", "MISSED"])
async def test_detail_resolves_terminal_statuses_the_list_endpoints_hide(db_app, status):
    """The reason this endpoint exists: /tasks/inbox only returns active tasks."""
    tid = str(uuid.uuid4())
    await _seed(tid, {A: status}, projection=PROJ, review="Well done" if status == "COMPLETED" else None)
    async with _client(A, ORG) as c:
        r = await c.get(f"/api/v1/tasks/{tid}/detail")
        assert r.status_code == 200, r.text
        assert r.json()["myStatus"] == status
        if status == "COMPLETED":
            assert r.json()["review"] == "Well done"
        assert tid not in {row["taskId"] for row in (await c.get("/api/v1/tasks/inbox")).json()}  # hidden from the inbox


async def test_missing_task_is_404(db_app):
    async with _client(A, ORG) as c:
        r = await c.get(f"/api/v1/tasks/{uuid.uuid4()}/detail")
    assert r.status_code == 404


async def test_a_member_who_is_not_assigned_cannot_read_the_task(db_app):
    tid = str(uuid.uuid4())
    await _seed(tid, {A: "SENT", B: "SENT"}, projection=PROJ)
    async with _client(OUTSIDER, ORG) as c:
        assert (await c.get(f"/api/v1/tasks/{tid}/detail")).status_code == 404
    async with _client(SENDER, ORG) as c:  # the sender is not an assignee either: /tasks/sent is their view
        assert (await c.get(f"/api/v1/tasks/{tid}/detail")).status_code == 404


async def test_another_organisation_cannot_read_the_task_even_with_the_right_id_and_user(db_app):
    tid = str(uuid.uuid4())
    await _seed(tid, {A: "SENT"}, projection=PROJ)
    async with _client(FOREIGN, OTHER_ORG) as c:  # a different user in a different org
        assert (await c.get(f"/api/v1/tasks/{tid}/detail")).status_code == 404
    async with _client(A, OTHER_ORG) as c:  # the assignee's id, but a token for the wrong org: RLS hides the rows
        assert (await c.get(f"/api/v1/tasks/{tid}/detail")).status_code == 404


async def test_unauthenticated_request_is_401_not_500(db_app):
    from app.auth import require_principal
    from app.main import app

    app.dependency_overrides.pop(require_principal, None)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        r = await c.get(f"/api/v1/tasks/{uuid.uuid4()}/detail")
    assert r.status_code == 401


async def test_a_malformed_task_id_is_404_not_a_500(db_app):
    """Pre-existing: asyncpg rejected the non-UUID bind parameter and the request surfaced as an internal error."""
    async with _client(A, ORG) as c:
        r = await c.get("/api/v1/tasks/not-a-uuid/detail")
    assert r.status_code == 404
