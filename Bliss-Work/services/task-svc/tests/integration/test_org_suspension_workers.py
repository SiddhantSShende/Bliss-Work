"""A suspended organization's background work stops and resumes on renewal.

The deadline sweeper and the schedule worker run ACROSS organizations under RLS
bypass, so they cannot lean on the JWT guard. They exclude suspended organizations in
the query itself (so a suspended backlog cannot crowd healthy ones out of a batch).
Redis is faked at the guard boundary (its real behaviour is covered in
shared/authz_version); everything else is the real worker code on a real Postgres."""
# ruff: noqa: F401, F811
from __future__ import annotations

import uuid
from datetime import datetime, timedelta, timezone

import pytest

from .test_create_task_mixed_targets import ORG, _create, _id, _make_due, _q, _task_count, channels
from .test_task_deadlines import UTC, _expire, _instant, _iso, _status, _sweep, _unpark

pytestmark = pytest.mark.integration


class FakeGuard:
    def __init__(self, orgs=()):
        self.orgs = list(orgs)

    async def suspended_orgs(self):
        return list(self.orgs)


@pytest.fixture
def guard(monkeypatch):
    from app import deadlines, schedule_worker

    g = FakeGuard()
    monkeypatch.setattr(deadlines, "_authz_guard", g)
    monkeypatch.setattr(schedule_worker, "_authz_guard", g)
    return g


async def test_deadlines_do_not_fire_for_a_suspended_org_and_fire_after_renewal(db_app, seed_members, guard):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _instant([a], deadlineAt=_iso(datetime.now(UTC) + timedelta(hours=1)))
    await _expire(task_id)
    before = (await _status(task_id, a)).status

    guard.orgs = [ORG]                       # subscription lapsed
    assert await _sweep() == 0
    assert (await _status(task_id, a)).status == before            # no MISSED, no notice

    guard.orgs = []                          # renewed
    assert await _sweep() == 1
    assert (await _status(task_id, a)).status == "MISSED"


async def test_other_orgs_flags_do_not_affect_this_org(db_app, seed_members, guard):
    a = _id()
    await seed_members(ORG, a)
    task_id = await _instant([a], deadlineAt=_iso(datetime.now(UTC) + timedelta(hours=1)))
    await _expire(task_id)
    guard.orgs = [str(uuid.uuid4()), str(uuid.uuid4())]
    assert await _sweep() == 1
    assert (await _status(task_id, a)).status == "MISSED"


async def test_scheduled_tasks_are_not_created_for_a_suspended_org_and_run_after_renewal(db_app, seed_members, guard):
    from app.schedule_worker import run_due_schedules_once

    a = _id()
    await seed_members(ORG, a)
    when = datetime.now(UTC).replace(microsecond=0) + timedelta(days=1)
    r = await _create(assigneeIds=[a], allocation="SCHEDULED", scheduledFor=_iso(when))
    assert r.status_code == 201, r.text
    schedule_id = r.json()["scheduleId"]
    await _make_due(schedule_id)

    guard.orgs = [ORG]
    assert await run_due_schedules_once() == 0
    assert await _task_count() == 0                                # nothing created while suspended

    guard.orgs = []
    assert await run_due_schedules_once() == 1                     # the schedule was still due: it runs on renewal
    assert await _task_count() == 1
