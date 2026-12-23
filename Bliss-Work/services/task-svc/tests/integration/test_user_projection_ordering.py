from __future__ import annotations

import uuid

import pytest
from sqlalchemy import text

from app.consumer import TaskSvcConsumer
from app.db import get_engine

pytestmark = pytest.mark.integration


def _id() -> str:
    return str(uuid.uuid4())


async def _projection(user_id: str):
    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        return (
            await conn.execute(
                text(
                    "SELECT username, display_name, active, source_occurred_at "
                    "FROM user_projection WHERE user_id = :user_id"
                ),
                {"user_id": user_id},
            )
        ).first()


@pytest.mark.parametrize(
    "created_at",
    ["2026-10-08T10:01:00.000Z", "2026-10-08T10:02:00.000Z"],
)
async def test_delayed_user_created_cannot_reactivate_a_deactivated_projection(db_app, created_at):
    consumer = TaskSvcConsumer()
    user_id, org_id = _id(), _id()
    await consumer._handle_membership_changed(
        {
            "eventId": _id(),
            "type": "user.deactivated",
            "orgId": org_id,
            "userId": user_id,
            "occurredAt": "2026-10-08T10:02:00.000Z",
        },
        active=False,
    )
    await consumer._handle_user_created(
        {
            "eventId": _id(),
            "type": "user.created",
            "orgId": org_id,
            "userId": user_id,
            "username": "member",
            "displayName": "Member",
            "occurredAt": created_at,
        }
    )

    row = await _projection(user_id)
    assert row.active is False
    assert row.username == "member"
    assert row.display_name == "Member"
    assert row.source_occurred_at.isoformat().startswith("2026-10-08T10:02:00")


async def test_newer_reactivation_supersedes_the_projection_tombstone(db_app):
    consumer = TaskSvcConsumer()
    user_id, org_id = _id(), _id()
    await consumer._handle_membership_changed(
        {
            "eventId": _id(),
            "type": "user.deactivated",
            "orgId": org_id,
            "userId": user_id,
            "occurredAt": "2026-10-08T10:02:00.000Z",
        },
        active=False,
    )
    await consumer._handle_membership_changed(
        {
            "eventId": _id(),
            "type": "user.reactivated",
            "orgId": org_id,
            "userId": user_id,
            "occurredAt": "2026-10-08T10:03:00.000Z",
        },
        active=True,
    )

    row = await _projection(user_id)
    assert row.active is True
    assert row.source_occurred_at.isoformat().startswith("2026-10-08T10:03:00")


# ── account deletion: user.anonymised (Store remediation, MSA-10) ────────────────────────────────────────────────


async def _anonymise(consumer, user_id, org_id, at="2026-10-08T10:02:00.000Z", event_id=None):
    await consumer._handle(
        {
            "eventId": event_id or _id(),
            "type": "user.anonymised",
            "orgId": org_id,
            "userId": user_id,
            "username": "deleted-0123456789abcdef",
            "displayName": "Deleted user",
            "occurredAt": at,
        }
    )


async def test_anonymised_replaces_the_name_even_when_user_removed_has_the_same_millisecond(db_app):
    consumer = TaskSvcConsumer()
    user_id, org_id = _id(), _id()
    await consumer._handle_user_created(
        {
            "eventId": _id(), "type": "user.created", "orgId": org_id, "userId": user_id,
            "username": "alice", "displayName": "Alice Example", "occurredAt": "2026-10-08T10:00:00.000Z",
        }
    )
    # auth-svc emits both in one transaction: identical occurredAt.
    await consumer._handle_membership_changed(
        {"eventId": _id(), "type": "user.removed", "orgId": org_id, "userId": user_id, "occurredAt": "2026-10-08T10:02:00.000Z"},
        active=False,
    )
    await _anonymise(consumer, user_id, org_id, "2026-10-08T10:02:00.000Z")
    row = await _projection(user_id)
    assert (row.username, row.display_name, row.active) == ("deleted-0123456789abcdef", "Deleted user", False)


async def test_a_delayed_user_created_cannot_bring_the_name_back(db_app):
    consumer = TaskSvcConsumer()
    user_id, org_id = _id(), _id()
    await _anonymise(consumer, user_id, org_id, "2026-10-08T10:02:00.000Z")
    await consumer._handle_user_created(
        {
            "eventId": _id(), "type": "user.created", "orgId": org_id, "userId": user_id,
            "username": "alice", "displayName": "Alice Example", "occurredAt": "2026-10-08T10:01:00.000Z",
        }
    )
    row = await _projection(user_id)
    assert (row.username, row.display_name, row.active) == ("deleted-0123456789abcdef", "Deleted user", False)


async def test_anonymised_is_idempotent_and_redelivery_does_nothing(db_app):
    consumer = TaskSvcConsumer()
    user_id, org_id = _id(), _id()
    eid = _id()
    await _anonymise(consumer, user_id, org_id, event_id=eid)
    first = await _projection(user_id)
    await _anonymise(consumer, user_id, org_id, event_id=eid)  # same event id: claimed already
    await _anonymise(consumer, user_id, org_id, "2026-10-08T10:09:00.000Z")  # a second, distinct event: same result
    again = await _projection(user_id)
    assert (again.username, again.display_name, again.active) == (first.username, first.display_name, first.active)


async def test_anonymised_removes_the_available_roster_curation_naming_the_person(db_app):
    consumer = TaskSvcConsumer()
    user_id, org_id, other, third = _id(), _id(), _id(), _id()
    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        for uid, by in ((user_id, other), (third, user_id), (other, other)):
            await conn.execute(
                text("INSERT INTO availability_hidden (org_id, user_id, hidden_by) VALUES (:o, :u, :b)"),
                {"o": org_id, "u": uid, "b": by},
            )
    await _anonymise(consumer, user_id, org_id)
    async with get_engine().begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        rows = (await conn.execute(text("SELECT user_id, hidden_by FROM availability_hidden WHERE org_id = :o"), {"o": org_id})).all()
    assert [(str(r.user_id), str(r.hidden_by)) for r in rows] == [(other, other)]


async def test_anonymised_ignores_an_incomplete_event(db_app):
    consumer = TaskSvcConsumer()
    await consumer._handle({"type": "user.anonymised", "userId": _id()})  # no eventId/orgId/occurredAt: skipped, no raise
