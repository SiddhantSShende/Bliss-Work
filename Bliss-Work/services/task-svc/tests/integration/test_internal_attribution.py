"""POST /api/v1/internal/tasks/attribution — may this person attribute activity to these tasks?

The answer telemetry-svc relies on before it stores time against a task. It must (1) be reachable only
with the internal secret, (2) never look beyond one organisation — enforced by RLS in the database, not
just by the query — and (3) say nothing about tasks that are not allowed, so it cannot be used to discover
which task ids exist.
"""
from __future__ import annotations

import httpx
import pytest
import uuid6
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG_A = "11111111-1111-1111-1111-111111111111"
ORG_B = "22222222-2222-2222-2222-222222222222"
TOKEN = "test-internal-token-for-attribution-suite"
URL = "/api/v1/internal/tasks/attribution"


async def _seed(org_id: str, sender_id: str, assignees: dict[str, str] | None = None) -> str:
    """One task and its assignee rows (user id -> status), under bypass, with a real encrypted title."""
    from crypto import cryptor
    from app.db import get_engine

    task_id = str(uuid6.uuid7())
    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        await conn.execute(
            text("INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) VALUES (:id,:org,:s,:t,:d)"),
            {"id": task_id, "org": org_id, "s": sender_id,
             "t": await cryptor().encrypt(conn, org_id, "secret title"), "d": await cryptor().encrypt(conn, org_id, "")},
        )
        for uid, status in (assignees or {}).items():
            await conn.execute(
                text("INSERT INTO task_assignees (task_id, org_id, assignee_id, status) VALUES (:t,:org,:u,CAST(:st AS assignee_status))"),
                {"t": task_id, "org": org_id, "u": uid, "st": status},
            )
    return task_id


async def _ask(org: str, user: str, ids: list[str], token: str | None = TOKEN):
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        headers = {"X-Internal-Token": token} if token is not None else {}
        return await c.post(URL, json={"orgId": org, "userId": user, "taskIds": ids}, headers=headers)


@pytest.fixture(autouse=True)
def _token(db_app):
    from app.config import settings

    settings.internal_token = TOKEN
    yield


def u():
    return str(uuid6.uuid7())


async def test_the_allocator_and_live_assignees_may_attribute_and_nobody_else(db_app):
    sender, sent, acked, done, left, ignored, stranger = (u() for _ in range(7))
    t = await _seed(ORG_A, sender, {sent: "SENT", acked: "ACKNOWLEDGED", done: "COMPLETED", left: "LEFT", ignored: "IGNORED"})
    allowed = lambda r: {x for x in r.json()["allowed"]}  # noqa: E731
    for who in (sender, sent, acked, done):
        r = await _ask(ORG_A, who, [t])
        assert r.status_code == 200 and allowed(r) == {t}, who
    for who in (left, ignored, stranger):
        r = await _ask(ORG_A, who, [t])
        assert r.status_code == 200 and allowed(r) == set(), who


async def test_another_organisations_task_is_never_allowed_in_either_direction(db_app):
    mine, theirs = u(), u()
    ta = await _seed(ORG_A, mine, {mine: "ACKNOWLEDGED"})
    tb = await _seed(ORG_B, theirs, {theirs: "ACKNOWLEDGED"})
    # asking as org A about org B's task (even naming a real assignee of it): absent
    assert (await _ask(ORG_A, theirs, [tb])).json()["allowed"] == []
    # asking as org B about org A's task: absent (the database's RLS, not just the WHERE clause)
    assert (await _ask(ORG_B, mine, [ta])).json()["allowed"] == []
    # a user id that is real in org B but presented under org A does not borrow B's tasks
    assert (await _ask(ORG_A, theirs, [ta, tb])).json()["allowed"] == []


async def test_a_mixed_list_returns_only_what_is_allowed_and_does_not_reveal_the_rest(db_app):
    me, other = u(), u()
    mine = await _seed(ORG_A, other, {me: "ACKNOWLEDGED"})
    not_mine = await _seed(ORG_A, other, {other: "ACKNOWLEDGED"})
    nonexistent = str(uuid6.uuid7())
    r = await _ask(ORG_A, me, [mine, not_mine, nonexistent, mine])   # duplicates are fine
    assert r.json()["allowed"] == [mine]
    # "forbidden" and "does not exist" are indistinguishable: neither appears
    assert set(r.json()) == {"allowed"}


async def test_only_the_internal_secret_gets_in_and_an_unset_secret_lets_nobody_in(db_app):
    t = await _seed(ORG_A, u(), {})
    me = u()
    assert (await _ask(ORG_A, me, [t], token=None)).status_code == 401
    assert (await _ask(ORG_A, me, [t], token="wrong")).status_code == 401
    from app.config import settings

    settings.internal_token = ""            # not configured: fail closed, even for an empty header
    assert (await _ask(ORG_A, me, [t], token="")).status_code == 401
    assert (await _ask(ORG_A, me, [t], token=TOKEN)).status_code == 401


async def test_malformed_requests_are_refused_before_any_query(db_app):
    from app.main import app

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        h = {"X-Internal-Token": TOKEN}
        ok = {"orgId": ORG_A, "userId": u(), "taskIds": [u()]}
        assert (await c.post(URL, json={**ok, "taskIds": []}, headers=h)).status_code == 422
        assert (await c.post(URL, json={**ok, "taskIds": [u() for _ in range(101)]}, headers=h)).status_code == 422
        assert (await c.post(URL, json={**ok, "taskIds": ["not-a-uuid"]}, headers=h)).status_code == 422
        assert (await c.post(URL, json={**ok, "extra": 1}, headers=h)).status_code == 422
        assert (await c.post(URL, json={**ok, "orgId": "nope"}, headers=h)).status_code == 422
