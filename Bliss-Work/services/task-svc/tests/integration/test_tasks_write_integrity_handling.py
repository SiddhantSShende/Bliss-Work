"""`create_task`'s idempotency-key INSERT: only the expected
`idempotency_keys_pkey` duplicate-claim race (see tasks_write.py) is
swallowed and resolved to the winning task — any other IntegrityError at
that exact call site (e.g. a NOT NULL violation) must propagate as a real
error instead of being silently treated as "another request already claimed
this key". See app/db_errors.is_unique_violation.

Runs against the real app/real Postgres (matches
test_create_task_assignee_batching.py) with the session wrapped so only the
idempotency_keys INSERT is faked to raise a crafted IntegrityError — every
other statement in the request runs for real.
"""
from __future__ import annotations

import uuid

import httpx
import pytest
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncSession

pytestmark = pytest.mark.integration

ORG = "11111111-1111-1111-1111-111111111111"
SENDER = "33333333-3333-3333-3333-333333333333"


def _principal(user_id: str = SENDER, org_id: str = ORG):
    from app.auth import Principal

    return Principal(user_id=user_id, org_id=org_id, roles=["member"], username="sender")


async def _client() -> httpx.AsyncClient:
    from app.auth import require_principal
    from app.main import app

    app.dependency_overrides[require_principal] = lambda: _principal()
    transport = httpx.ASGITransport(app=app)
    return httpx.AsyncClient(transport=transport, base_url="http://test")


class _FakeDriverExc(Exception):
    def __init__(self, sqlstate: str, constraint_name: str | None) -> None:
        super().__init__("fake driver error")
        self.sqlstate = sqlstate
        self.constraint_name = constraint_name


def _fake_integrity_error(sqlstate: str, constraint_name: str | None) -> IntegrityError:
    driver_exc = _FakeDriverExc(sqlstate, constraint_name)
    # Mirror asyncpg's dialect: constraint_name survives only as __cause__.
    orig = _FakeDriverExc(sqlstate, None)
    orig.__cause__ = driver_exc
    return IntegrityError("statement", {}, orig)


@pytest.mark.asyncio
async def test_create_task_propagates_an_unrelated_integrity_error_on_the_idempotency_insert(
    db_app, seed_members, monkeypatch
):
    assignee = str(uuid.uuid4())
    await seed_members(ORG, assignee)

    real_execute = AsyncSession.execute
    fake_exc = _fake_integrity_error("23502", None)  # NOT NULL violation, not a pkey race

    async def _patched_execute(self, statement, *a, **kw):
        sql_text = str(getattr(statement, "text", statement))
        if "INSERT INTO idempotency_keys" in sql_text:
            raise fake_exc
        return await real_execute(self, statement, *a, **kw)

    monkeypatch.setattr(AsyncSession, "execute", _patched_execute)

    body = {"taskTitle": "Should not be swallowed", "title": "Should not be swallowed", "assigneeIds": [assignee]}
    headers = {"Idempotency-Key": "integrity-fault-key-1"}

    # The route must not treat this as "another attempt owns this key" (a
    # 201 with the resolved task) — it must surface as a real failure.
    # httpx's ASGI test transport re-raises an unhandled server exception
    # rather than turning it into a response, which is itself proof the
    # error was never caught and swallowed by the idempotency-race handler.
    with pytest.raises(IntegrityError):
        async with await _client() as c:
            await c.post("/api/v1/tasks", json=body, headers=headers)
