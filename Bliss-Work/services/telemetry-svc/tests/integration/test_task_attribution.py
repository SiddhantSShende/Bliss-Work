"""Phase 8 — a task id in an activity interval is a claim; the service that owns tasks decides.

Runs the REAL task-svc as a subprocess against its own non-superuser database (RLS enforced) and drives
telemetry's real ingest at it, so tenant isolation is shown across the actual service boundary rather
than assumed. Opt-in:

    P8_TASK_DB_URL=postgresql://task_user:pw@host/taskdb          # the role task-svc connects as
    P8_TASK_DB_ADMIN_URL=postgresql://postgres:…@host/taskdb      # a superuser URL for the SAME database, to seed
    TELEMETRY_DATABASE_URL=…  pytest tests/integration/test_task_attribution.py
"""
from __future__ import annotations

import asyncio
import os
import signal
import subprocess
import sys
import time
import uuid
from datetime import datetime, timedelta, timezone
from pathlib import Path

import pytest

pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

if not (os.getenv("TELEMETRY_DATABASE_URL") and os.getenv("P8_TASK_DB_URL") and os.getenv("P8_TASK_DB_ADMIN_URL")):
    pytest.skip("needs TELEMETRY_DATABASE_URL, P8_TASK_DB_URL and P8_TASK_DB_ADMIN_URL", allow_module_level=True)

httpx = pytest.importorskip("httpx")
pytest_asyncio = pytest.importorskip("pytest_asyncio")
asyncpg = pytest.importorskip("asyncpg")

from sqlalchemy import text  # noqa: E402

from app import task_check  # noqa: E402
from app.auth import Principal, require_principal  # noqa: E402
from app.config import settings  # noqa: E402
from app.db import session as db_session, set_bypass_rls  # noqa: E402
from app.jobs.rollup import rollup_day  # noqa: E402
from app.main import app  # noqa: E402
from app.rate_limit import limiter  # noqa: E402

M = timedelta(minutes=1)
H = timedelta(hours=1)
TOKEN = "e2e-task-token"
TASK_SVC = Path(__file__).resolve().parents[3] / "task-svc"
_current: dict[str, Principal] = {}


def as_user(org, user, *roles):
    _current["p"] = Principal(user_id=user, org_id=org, roles=list(roles) or ["member"], username="u")


def iso(dt):
    return dt.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


def _free_port() -> int:
    import socket

    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@pytest.fixture(scope="module")
def task_svc():
    """The real task-svc, started and stopped here."""
    port = _free_port()
    shared = TASK_SVC.parent / "shared"
    env = {
        **os.environ,
        "TASK_DATABASE_URL": os.environ["P8_TASK_DB_URL"], "TASK_INTERNAL_TOKEN": TOKEN, "KAFKA_BROKERS": "127.0.0.1:1",
        "PYTHONPATH": ":".join(str(shared / m) for m in (
            "internal_auth", "logging_setup", "crypto", "jwks_auth", "client_ip", "authz_version", "db_pool_metrics",
            "kafka_stuck_metrics", "backoff", "outbox_dlq", "kafka_security", "kafka_lazy_producer", "resilience",
            "tracing", "org_purge_tables", "prune_events", "jwtauth")),
    }
    proc = subprocess.Popen([str(TASK_SVC / ".venv/bin/python"), "-m", "uvicorn", "app.main:app", "--host", "127.0.0.1",
                             "--port", str(port), "--log-level", "warning"], cwd=TASK_SVC, env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    base = f"http://127.0.0.1:{port}"
    for _ in range(80):
        try:
            if httpx.get(base + "/readyz", timeout=1).status_code == 200:
                break
        except httpx.HTTPError:
            time.sleep(0.25)
    else:
        os.killpg(proc.pid, signal.SIGKILL)
        pytest.fail("task-svc did not become ready")
    yield base
    os.killpg(proc.pid, signal.SIGKILL)


@pytest_asyncio.fixture(loop_scope="module", scope="module")
async def client(task_svc):
    limiter.enabled = False
    settings.task_internal_base, settings.task_internal_token = task_svc, TOKEN
    async with app.router.lifespan_context(app):
        app.dependency_overrides[require_principal] = lambda: _current["p"]
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
            yield c
    app.dependency_overrides.clear()
    limiter.enabled = True


@pytest.fixture(autouse=True)
def _fresh_cache(task_svc):
    task_check.clear_cache()
    settings.task_internal_base, settings.task_internal_token = task_svc, TOKEN
    yield


async def seed_task(org, sender, assignees=None):
    conn = await asyncpg.connect(os.environ["P8_TASK_DB_ADMIN_URL"])
    try:
        tid = str(uuid.uuid4())
        await conn.execute("INSERT INTO tasks (id, org_id, sender_id) VALUES ($1,$2,$3)", uuid.UUID(tid), uuid.UUID(org), uuid.UUID(sender))
        for uid, st in (assignees or {}).items():
            await conn.execute("INSERT INTO task_assignees (task_id, org_id, assignee_id, status) VALUES ($1,$2,$3,$4::assignee_status)",
                               uuid.UUID(tid), uuid.UUID(org), uuid.UUID(uid), st)
        return tid
    finally:
        await conn.close()


def focus(task, a, b):
    return {"id": str(uuid.uuid4()), "state": "FOCUS", "source": "cursor_primary", "startedAt": iso(a), "endedAt": iso(b),
            "confidence": 95, "evidence": ["key"], "taskId": task}


def batch(ivs):
    return {"deviceId": str(uuid.uuid4()), "batchId": str(uuid.uuid4()), "clientNow": iso(datetime.now(timezone.utc)),
            "platform": "web", "intervals": ivs}


def yday():
    d = datetime.now(timezone.utc).date() - timedelta(days=1)
    return d, datetime(d.year, d.month, d.day, tzinfo=timezone.utc)


async def rows(user):
    async with db_session() as db:
        await set_bypass_rls(db)
        return (await db.execute(text("SELECT state, task_id::text AS task FROM activity_intervals WHERE user_id=:u ORDER BY started_at"), {"u": user})).all()


def ids():
    return str(uuid.uuid4()), str(uuid.uuid4())


async def test_an_assignee_attributes_time_to_their_task_and_it_shows_on_the_dashboard(client):
    org, me = ids()
    other = str(uuid.uuid4())
    day, midnight = yday()
    task = await seed_task(org, other, {me: "ACKNOWLEDGED"})
    as_user(org, me)
    ack = (await client.post("/telemetry/intervals", json=batch([focus(task, midnight + 9 * H, midnight + 10 * H)]))).json()
    assert ack["accepted"] == 1 and ack["unattributed"] == []
    assert [(r.state, r.task) for r in await rows(me)] == [("FOCUS", task)]
    await rollup_day(day)
    s = (await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")).json()
    assert s["totalTaskActiveMs"] == 3_600_000 and s["byTask"][0]["key"] == task


async def test_a_stranger_keeps_the_time_but_not_the_attribution(client):
    org, me = ids()
    owner = str(uuid.uuid4())
    day, midnight = yday()
    task = await seed_task(org, owner, {owner: "ACKNOWLEDGED"})       # someone else's task, in MY org
    as_user(org, me)
    iv = focus(task, midnight + 9 * H, midnight + 10 * H)
    ack = (await client.post("/telemetry/intervals", json=batch([iv]))).json()
    assert ack["accepted"] == 1 and ack["unattributed"] == [iv["id"]]
    assert [(r.state, r.task) for r in await rows(me)] == [("ACTIVE", None)]   # active time stands; the task does not
    await rollup_day(day)
    s = (await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")).json()
    assert s["totalActiveMs"] == 3_600_000 and s["totalTaskActiveMs"] == 0 and s["byTask"] == []


async def test_a_task_from_another_organisation_can_never_be_attributed(client):
    org_a, org_b = str(uuid.uuid4()), str(uuid.uuid4())
    alice, bob = str(uuid.uuid4()), str(uuid.uuid4())
    _, midnight = yday()
    task_b = await seed_task(org_b, bob, {bob: "ACKNOWLEDGED"})
    as_user(org_a, alice)
    # Alice names Bob's task — and even tries it with Bob's user id as the assignee elsewhere: absent either way
    ack = (await client.post("/telemetry/intervals", json=batch([focus(task_b, midnight + 9 * H, midnight + 10 * H)]))).json()
    assert ack["unattributed"] and (await rows(alice))[0].task is None
    # and Bob cannot name an org-A task
    task_a = await seed_task(org_a, alice, {alice: "ACKNOWLEDGED"})
    as_user(org_b, bob)
    ack = (await client.post("/telemetry/intervals", json=batch([focus(task_a, midnight + 9 * H, midnight + 10 * H)]))).json()
    assert ack["unattributed"] and (await rows(bob))[0].task is None


@pytest.mark.parametrize("status", ["LEFT", "IGNORED"])
async def test_an_assignee_who_left_or_ignored_the_task_cannot_attribute_to_it(client, status):
    org, me = ids()
    task = await seed_task(org, str(uuid.uuid4()), {me: status})
    _, midnight = yday()
    as_user(org, me)
    ack = (await client.post("/telemetry/intervals", json=batch([focus(task, midnight + 9 * H, midnight + 10 * H)]))).json()
    assert ack["unattributed"] and (await rows(me))[0].task is None


async def test_a_task_id_that_does_not_exist_is_treated_exactly_like_a_forbidden_one(client):
    org, me = ids()
    _, midnight = yday()
    as_user(org, me)
    ack = (await client.post("/telemetry/intervals", json=batch([focus(str(uuid.uuid4()), midnight + 9 * H, midnight + 10 * H)]))).json()
    assert ack["accepted"] == 1 and len(ack["unattributed"]) == 1   # no way to tell "not yours" from "not there"


async def test_when_task_svc_cannot_be_asked_the_batch_is_retried_not_lost_and_not_attributed_unchecked(client, monkeypatch):
    org, me = ids()
    task = await seed_task(org, str(uuid.uuid4()), {me: "ACKNOWLEDGED"})
    _, midnight = yday()
    as_user(org, me)
    good = settings.task_internal_base
    batch_ = batch([focus(task, midnight + 9 * H, midnight + 10 * H)])
    monkeypatch.setattr(settings, "task_internal_base", "http://127.0.0.1:1")           # nothing listening
    r = await client.post("/telemetry/intervals", json=batch_)
    assert r.status_code == 503 and await rows(me) == []                                # nothing stored
    monkeypatch.setattr(settings, "task_internal_token", "wrong-secret")                # task-svc answers 401
    monkeypatch.setattr(settings, "task_internal_base", good)
    assert (await client.post("/telemetry/intervals", json=batch_)).status_code == 503
    monkeypatch.setattr(settings, "task_internal_token", TOKEN)                         # recovered: the SAME batch now lands
    ack = (await client.post("/telemetry/intervals", json=batch_)).json()
    assert ack["accepted"] == 1 and ack["unattributed"] == [] and (await rows(me))[0].task == task


async def test_answers_are_cached_briefly_so_a_focus_session_does_not_hammer_task_svc(client, monkeypatch):
    org, me = ids()
    task = await seed_task(org, str(uuid.uuid4()), {me: "ACKNOWLEDGED"})
    _, midnight = yday()
    as_user(org, me)
    await client.post("/telemetry/intervals", json=batch([focus(task, midnight + 9 * H, midnight + 10 * H)]))
    monkeypatch.setattr(settings, "task_internal_base", "http://127.0.0.1:1")           # task-svc "goes down"
    ack = await client.post("/telemetry/intervals", json=batch([focus(task, midnight + 11 * H, midnight + 12 * H)]))
    assert ack.status_code == 200 and ack.json()["unattributed"] == []                  # served from the cache


async def test_with_no_secret_configured_nothing_is_attributed(client, monkeypatch):
    org, me = ids()
    task = await seed_task(org, str(uuid.uuid4()), {me: "ACKNOWLEDGED"})
    _, midnight = yday()
    as_user(org, me)
    monkeypatch.setattr(settings, "task_internal_token", "")
    ack = (await client.post("/telemetry/intervals", json=batch([focus(task, midnight + 9 * H, midnight + 10 * H)]))).json()
    assert ack["accepted"] == 1 and len(ack["unattributed"]) == 1 and (await rows(me))[0].task is None
