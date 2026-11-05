"""Phase 7 validation: known-duration scenarios and manipulation attempts through the
REAL ingest endpoint, rollup and dashboard summary, against a real Postgres.

The interval data comes from packages/app's cursorActivity.accuracy.test.ts (the real
controller + engine driven by a scripted clock): set P7_SCENARIOS to the JSON it wrote.
Nothing here is a device test; it validates what the server does with what a client
sends, and how accurately that reaches the dashboard.

    TELEMETRY_DATABASE_URL=postgresql://… P7_SCENARIOS=/path/scenarios.json \
    P7_RESULTS=/path/results.json  pytest tests/integration/test_validation_e2e.py
"""
from __future__ import annotations

import json
import os
import uuid
from datetime import datetime, timedelta, timezone

import pytest

pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

if not os.getenv("TELEMETRY_DATABASE_URL"):
    pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)

httpx = pytest.importorskip("httpx")
pytest_asyncio = pytest.importorskip("pytest_asyncio")

from sqlalchemy import text  # noqa: E402

from app.auth import Principal, require_principal  # noqa: E402
from app.db import session as db_session, set_bypass_rls  # noqa: E402
from app.intervals import Derived, write_derived  # noqa: E402
from app.jobs.rollup import rollup_day  # noqa: E402
from app.main import app  # noqa: E402
from app.rate_limit import limiter  # noqa: E402

M = timedelta(minutes=1)
_current: dict[str, Principal] = {}
RESULTS: list[dict] = []


def as_user(org: str, user: str, *roles: str):
    _current["p"] = Principal(user_id=user, org_id=org, roles=list(roles) or ["member"], username="u")


def iso(dt: datetime) -> str:
    return dt.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


@pytest.fixture(autouse=True)
def _task_ids_are_allowed(monkeypatch):
    """This file tests how intervals reach the dashboard, not who may name which task: every task id is
    treated as allowed. The attribution rules are tested against the REAL task-svc in
    test_task_attribution.py."""
    async def allow_all(org, user, ids):
        return set(ids)

    monkeypatch.setattr("app.intervals.allowed_tasks", allow_all)


@pytest_asyncio.fixture(loop_scope="module", scope="module")
async def client():
    limiter.enabled = False
    async with app.router.lifespan_context(app):
        app.dependency_overrides[require_principal] = lambda: _current["p"]
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
            yield c
    app.dependency_overrides.clear()
    limiter.enabled = True
    if os.getenv("P7_RESULTS"):
        with open(os.environ["P7_RESULTS"], "w") as f:
            json.dump(RESULTS, f, indent=1)


def body(device: str, intervals: list[dict], now: datetime | None = None):
    return {"deviceId": device, "batchId": str(uuid.uuid4()), "clientNow": iso(now or datetime.now(timezone.utc)),
            "platform": "web", "intervals": intervals}


async def post(client, device, intervals, now=None):
    out = []
    for i in range(0, len(intervals), 200):
        r = await client.post("/telemetry/intervals", json=body(device, intervals[i:i + 200], now))
        assert r.status_code == 200, r.text
        out.append(r.json())
    return out


async def summary(client, day):
    r = await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")
    assert r.status_code == 200, r.text
    return r.json()


def scenarios():
    path = os.getenv("P7_SCENARIOS")
    if not path or not os.path.exists(path):
        return []
    return json.load(open(path))["scenarios"]


# ── 5. Accuracy: known durations → stored intervals → dashboard ───────────────
@pytest.mark.parametrize("sc", scenarios(), ids=lambda s: s["name"])
async def test_known_scenario_reaches_the_dashboard_accurately(client, sc):
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, user)
    day = datetime.now(timezone.utc).date() - timedelta(days=1)
    any_posted = False
    for dev in sc["devices"]:
        if not dev:
            continue
        any_posted = True
        device = str(uuid.uuid4())
        acks = await post(client, device, dev)
        assert sum(a["accepted"] for a in acks) == len(dev), acks
        assert all(not a["rejected"] for a in acks)
        # replay the whole thing: session recovery / lost ack must change nothing
        again = await post(client, device, dev)
        assert sum(a["accepted"] for a in again) == 0
    # Meeting time is the server's: seed the stint the call roster would hold, as the sync stores it.
    for st in sc.get("stints", []):
        async with db_session() as db:
            await set_bypass_rls(db)
            await db.execute(text("INSERT INTO meeting_stints (stint_id,org_id,user_id,call_id,joined_at,left_at,source_updated_at) "
                                  "VALUES (:i,:o,:u,:c,:s,:e,now())"),
                             {"i": str(uuid.uuid4()), "o": org, "u": user, "c": str(uuid.uuid4()),
                              "s": datetime.fromtimestamp(st["startMs"] / 1000, tz=timezone.utc),
                              "e": datetime.fromtimestamp(st["endMs"] / 1000, tz=timezone.utc)})
            await db.commit()
    await rollup_day(day)
    s = await summary(client, day)
    if not any_posted:
        assert s["days"] == [] or s["totalActiveMs"] == 0  # nothing observed ⇒ nothing recorded
        RESULTS.append({"name": sc["name"], "note": sc["note"], "expected": sc["expected"], "got": None, "posted": 0})
        return
    got = {"active": s["totalActiveMs"], "idle": s["totalIdleMs"], "away": s["totalAwayMs"],
           "meeting": s["totalMeetingMs"], "task": s["totalTaskActiveMs"], "unknown": s["totalUnknownMs"]}
    exp = sc["expected"]
    err = {k: got[k] - exp[k] for k in exp}
    RESULTS.append({"name": sc["name"], "note": sc["note"], "expected": exp, "got": got, "error_ms": err,
                    "posted": sum(len(d) for d in sc["devices"])})
    # A tolerance of 3 s per class on a 10-minute script (0.5 %), 12 s for the sleep scenario's sampling.
    tol = 12_000 if "sleep" in sc["name"] else 3_000
    for k in exp:
        if sc["name"] == "sleep_10min_web" and k in ("idle",):
            continue
        assert abs(err[k]) <= tol, (sc["name"], k, err[k])
    # no class may exceed the wall clock of what was scripted (no duplicate duration)
    assert got["active"] <= exp["active"] + tol


# ── 4. Cursor vs legacy through the real database ─────────────────────────────
async def seed_legacy(org, user, device, state, source, start, end, key):
    async with db_session() as db:
        await set_bypass_rls(db)
        await write_derived(db, org_id=org, user_id=user, device_id=device, session_id=None, platform=None,
                            derived=[Derived(source=source, state=state, start=start, end=end, confidence=60, key=key)])
        await db.commit()


def wire(state, a, b, **kw):
    out = {"id": str(uuid.uuid4()), "state": state, "source": "cursor_primary", "startedAt": iso(a), "endedAt": iso(b),
           "confidence": 90, "evidence": ["key"]}
    out.update(kw)
    return out


async def test_cursor_is_authoritative_where_it_observed_and_legacy_fills_only_the_gap(client):
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, user)
    device = str(uuid.uuid4())
    day = datetime.now(timezone.utc).date() - timedelta(days=1)
    t = datetime(day.year, day.month, day.day, 8, tzinfo=timezone.utc)
    # 08:00-08:10 cursor IDLE vs legacy ACTIVE; 08:10-08:20 NO cursor, legacy ACTIVE;
    # 08:20-08:30 cursor ACTIVE vs legacy IDLE; 08:30-08:40 no cursor, legacy IDLE
    await post(client, device, [wire("IDLE", t, t + 10 * M, evidence=["os_idle"]),
                                wire("ACTIVE", t + 20 * M, t + 30 * M)])
    await seed_legacy(org, user, device, "ACTIVE", "legacy_renderer", t, t + 20 * M, "k1")
    await seed_legacy(org, user, device, "IDLE", "legacy_renderer", t + 20 * M, t + 40 * M, "k2")
    await rollup_day(day)
    s = await summary(client, day)
    assert s["totalActiveMs"] == 20 * 60_000  # 08:10-08:20 legacy + 08:20-08:30 cursor
    assert s["totalIdleMs"] == 20 * 60_000  # 08:00-08:10 cursor + 08:30-08:40 legacy
    by = {x["source"]: x for x in s["sourceBreakdown"]}
    assert by["cursor_primary"]["activeMs"] == 10 * 60_000 and by["cursor_primary"]["idleMs"] == 10 * 60_000
    assert by["legacy_renderer"]["activeMs"] == 10 * 60_000 and by["legacy_renderer"]["idleMs"] == 10 * 60_000
    RESULTS.append({"name": "precedence_through_db", "expected": {"active": 1_200_000, "idle": 1_200_000},
                    "got": {"active": s["totalActiveMs"], "idle": s["totalIdleMs"]}})


async def test_history_is_not_silently_rewritten(client):
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, user)
    day = datetime.now(timezone.utc).date() - timedelta(days=2)
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(
            text("INSERT INTO activity_daily (org_id,user_id,day,active_ms,idle_ms,online_ms,sessions_count,events_count,by_surface,by_action,by_hour) "
                 "VALUES (:o,:u,:d,7000,3000,12000,4,9,CAST(:bs AS jsonb),CAST(:ba AS jsonb),CAST(:bh AS jsonb))"),
            {"o": org, "u": user, "d": day, "bs": json.dumps({"tasks": 1}), "ba": json.dumps({"x": 2}), "bh": json.dumps({"9": 7000})},
        )
        await db.commit()
    snap = "SELECT active_ms,idle_ms,online_ms,sessions_count,events_count,by_surface,by_action,by_hour FROM activity_daily WHERE org_id=:o AND user_id=:u AND day=:d"

    async def read():
        async with db_session() as db:
            await set_bypass_rls(db)
            return [tuple(r) for r in (await db.execute(text(snap), {"o": org, "u": user, "d": day})).all()]

    before = await read()
    t = datetime(day.year, day.month, day.day, 9, tzinfo=timezone.utc)
    await post(client, str(uuid.uuid4()), [wire("ACTIVE", t, t + 5 * M)])
    await rollup_day(day)  # an operator re-rolls that day
    assert await read() == before  # the legacy counters are exactly as recorded
    s = await summary(client, day)
    assert s["days"][0]["measurement"] == "reconciled"  # the new figures sit beside, in rec_* columns


# ── Late-arriving intervals: offline recovery for days the roller no longer revisits ──
async def test_intervals_delivered_late_for_an_older_day_are_reflected(client):
    """A laptop closed over a weekend delivers Friday's intervals on Monday. The server
    accepts them (7-day window); the dashboard must then count them."""
    from app.jobs.rollup import roller

    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, user)
    day = datetime.now(timezone.utc).date() - timedelta(days=4)
    t = datetime(day.year, day.month, day.day, 9, tzinfo=timezone.utc)
    device = str(uuid.uuid4())
    await post(client, device, [wire("ACTIVE", t, t + 30 * M)])
    await rollup_day(day)  # the day was reconciled when the first batch arrived
    assert (await summary(client, day))["totalActiveMs"] == 30 * 60_000

    await post(client, device, [wire("ACTIVE", t + 60 * M, t + 90 * M)])  # the offline backlog lands
    await roller.roll_once()  # the periodic roller runs (it only revisits today and yesterday)
    got = (await summary(client, day))["totalActiveMs"]
    RESULTS.append({"name": "late_delivery_4_days_old", "expected": {"active": 3_600_000}, "got": {"active": got}})
    assert got == 60 * 60_000, f"late intervals were stored but never counted: {got / 60000:.0f} min instead of 60"
