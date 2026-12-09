"""`GET /tasks/{id}/detail` must build and run its query (regression: a stray `participants_text` reference
in this handler's SQL raised NameError on every call, i.e. a 500 for every detail request).

No DB: the session, org-context and cryptor are replaced with stubs that record what the handler does.
"""
from __future__ import annotations

from contextlib import asynccontextmanager
from datetime import datetime, timezone
from types import SimpleNamespace
from uuid import UUID

import pytest
from fastapi import HTTPException

from app.auth import Principal
from app.routes import tasks_read

pytestmark = pytest.mark.asyncio

ORG = "00000000-0000-0000-0000-0000000000aa"
PRINCIPAL = Principal(user_id="00000000-0000-0000-0000-0000000000bb", org_id=ORG, roles=["member"], username="u")


class _Result:
    def __init__(self, row):
        self._row = row

    def first(self):
        return self._row


def _install(monkeypatch, row):
    seen: dict = {}

    class _Db:
        async def execute(self, stmt, params=None):
            seen["sql"] = str(stmt)
            seen["params"] = params
            return _Result(row)

    @asynccontextmanager
    async def _session():
        yield _Db()

    async def _ctx(db, org):
        seen["org"] = org

    class _Cryptor:
        async def decrypt(self, db, org, blob):
            return blob.decode() if blob is not None else None

    monkeypatch.setattr(tasks_read, "session", _session)
    monkeypatch.setattr(tasks_read, "set_org_context", _ctx)
    monkeypatch.setattr(tasks_read, "cryptor", lambda: _Cryptor())
    return seen


async def test_detail_runs_its_query_and_scopes_it_to_caller_and_org(monkeypatch):
    seen = _install(monkeypatch, None)
    with pytest.raises(HTTPException) as ei:
        await tasks_read.task_detail("11111111-1111-1111-1111-111111111111", principal=PRINCIPAL)
    assert ei.value.status_code == 404
    sql = seen["sql"]
    assert "AS participants" in sql and "::text" not in sql   # the DTO path wants real JSON, not text
    assert "ta.org_id = :org" in sql and "ta.assignee_id = :me" in sql and "ta.task_id = :tid" in sql
    assert seen["params"] == {"org": ORG, "me": PRINCIPAL.user_id, "tid": "11111111-1111-1111-1111-111111111111"}
    assert seen["org"] == ORG


async def test_detail_builds_the_dto_from_a_row(monkeypatch):
    ts = datetime(2026, 12, 1, 9, 30, tzinfo=timezone.utc)
    row = SimpleNamespace(
        id=UUID(int=1), org_id=UUID(ORG), title_enc=b"title", description_enc=b"desc", project_id=None,
        sender_id=UUID(int=2), status="SENT", status_version=3, assigned_at=ts, acknowledged_at=None,
        completed_at=None, ignored_at=None, left_at=None, reviewed_at=None, review_enc=None, review_rating=None,
        missed_at=None, deadline_at=None, reassign_count=0, reassigned_at=None, sender_username="s",
        sender_display_name="S", channel_id=None, participants=[{"userId": "u1", "username": "a", "displayName": "A", "status": "SENT"}],
    )
    _install(monkeypatch, row)
    dto = await tasks_read.task_detail(str(UUID(int=1)), principal=PRINCIPAL)
    assert dto.title == "title" and dto.description == "desc" and dto.myStatus == "SENT"
    assert dto.participants and dto.participants[0]["userId"] == "u1"


async def test_a_malformed_task_id_is_404_without_touching_the_database(monkeypatch):
    seen = _install(monkeypatch, None)
    for bad in ("not-a-uuid", "", "123", "11111111-1111-1111-1111-11111111111Z"):
        with pytest.raises(HTTPException) as ei:
            await tasks_read.task_detail(bad, principal=PRINCIPAL)
        assert ei.value.status_code == 404
    assert "sql" not in seen  # never reached the session
