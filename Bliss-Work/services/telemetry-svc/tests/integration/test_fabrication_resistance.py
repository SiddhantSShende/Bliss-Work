"""Phase 8 — resistance to fabricated activity, through the real endpoint and database.

What a server can honestly do about a claim it cannot verify: bound it, bind it to a sign-in it did check,
and flag implausible patterns. None of it proves presence, and nothing here says otherwise."""
from __future__ import annotations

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
from app.config import settings  # noqa: E402
from app.db import session as db_session, set_bypass_rls  # noqa: E402
from app.jobs.rollup import rollup_day  # noqa: E402
from app.main import app  # noqa: E402
from app.rate_limit import limiter  # noqa: E402

M = timedelta(minutes=1)
H = timedelta(hours=1)
_current: dict[str, Principal] = {}


def as_user(org, user, *roles, sid=None):
    _current["p"] = Principal(user_id=user, org_id=org, roles=list(roles) or ["member"], username="u", session_id=sid)


def iso(dt):
    return dt.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


@pytest.fixture(autouse=True)
def _settings_audit_hop_is_not_under_test(monkeypatch):
    """These tests are about what a setting DOES. Reporting a change to auth-svc's audit log is tested against
    the real auth-svc in test_setting_audit.py; here that hop is a no-op."""
    async def no_audit(org_id, events, client=None):
        return None

    monkeypatch.setattr("app.routes.intervals.forward_setting_events", no_audit)


@pytest_asyncio.fixture(loop_scope="module", scope="module")
async def client():
    limiter.enabled = False
    async with app.router.lifespan_context(app):
        app.dependency_overrides[require_principal] = lambda: _current["p"]
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
            yield c
    app.dependency_overrides.clear()
    limiter.enabled = True


def wire(state, a, b, **kw):
    out = {"id": str(uuid.uuid4()), "state": state, "source": "cursor_primary", "startedAt": iso(a), "endedAt": iso(b),
           "confidence": 95, "evidence": ["key"]}
    out.update(kw)
    return out


def span(state, a, b):
    out, t = [], a
    while t < b:
        out.append(wire(state, t, min(t + H, b)))
        t += H
    return out


def batch(ivs, device=None):
    return {"deviceId": device or str(uuid.uuid4()), "batchId": str(uuid.uuid4()),
            "clientNow": iso(datetime.now(timezone.utc)), "platform": "web", "intervals": ivs}


def yday():
    d = datetime.now(timezone.utc).date() - timedelta(days=1)
    return d, datetime(d.year, d.month, d.day, tzinfo=timezone.utc)


async def summary(client, day):
    return (await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")).json()


async def sql(q, **p):
    async with db_session() as db:
        await set_bypass_rls(db)
        res = await db.execute(text(q), p)
        r = res.all() if res.returns_rows else []
        await db.commit()
        return r


@pytest.fixture
def who():
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, user)
    return org, user


async def seed_sessions(org, user, day_start, hours):
    for a, b in hours:
        await sql("INSERT INTO user_sessions (id,org_id,user_id,source,started_at,last_seen_at,ended_at) VALUES (:i,:o,:u,'web',:s,:e,:e)",
                  i=str(uuid.uuid4()), o=org, u=user, s=day_start + a * H, e=day_start + b * H)


# ── implausible claims are flagged, ordinary days are not ─────────────────────
async def test_a_day_of_claimed_continuous_activity_is_flagged_but_still_not_called_presence(client, who):
    org, user = who
    day, midnight = yday()
    await client.post("/telemetry/intervals", json=batch(span("ACTIVE", midnight, midnight + 24 * H)))
    await rollup_day(day)
    s = await summary(client, day)
    assert s["totalActiveMs"] == 24 * 3_600_000                    # the claim is stored, bounded by the wall clock
    flags = {a["code"]: a for a in s["anomalies"]}
    assert flags["continuous_active"]["level"] == "review"
    assert flags["very_long_active_day"]["level"] == "review"
    assert flags["active_without_connection"]["level"] == "review"  # the server saw no authenticated connection at all
    assert all(set(a) == {"code", "level", "days", "value"} for a in s["anomalies"])


async def test_an_ordinary_workday_with_a_matching_connection_raises_no_indicator(client, who):
    org, user = who
    day, midnight = yday()
    ivs = []
    for a, b in ((9, 9.75), (9.9, 10.6), (10.8, 11.9), (13.2, 14.5), (14.7, 15.8), (16.0, 17.3)):
        ivs += span("ACTIVE", midnight + timedelta(hours=a), midnight + timedelta(hours=b))
    await client.post("/telemetry/intervals", json=batch(ivs))
    await seed_sessions(org, user, midnight, [(9, 12), (13, 17.5)])
    await rollup_day(day)
    s = await summary(client, day)
    assert s["anomalies"] == [], s["anomalies"]
    assert s["totalActiveMs"] > 6 * 3_600_000                         # a real, substantial day


async def test_work_delivered_late_is_flagged_as_information_only(client, who):
    org, user = who
    d = datetime.now(timezone.utc).date() - timedelta(days=3)
    t = datetime(d.year, d.month, d.day, 9, tzinfo=timezone.utc)
    await client.post("/telemetry/intervals", json=batch(span("ACTIVE", t, t + 3 * H)))
    # backdate the arrival: it reached the server three days after it happened
    await sql("UPDATE activity_intervals SET received_at = ended_at + interval '3 days' WHERE user_id = :u", u=user)
    await seed_sessions(org, user, datetime(d.year, d.month, d.day, tzinfo=timezone.utc), [(9, 12)])
    await rollup_day(d)
    s = await summary(client, d)
    flag = next(a for a in s["anomalies"] if a["code"] == "late_bulk_delivery")
    assert flag["level"] == "info" and flag["value"] == 3 * 3_600_000


# ── device identity ───────────────────────────────────────────────────────────
async def test_one_person_cannot_mint_unlimited_devices(client, who, monkeypatch):
    org, user = who
    monkeypatch.setattr(settings, "max_devices_per_user", 3)
    day, midnight = yday()
    devices = [str(uuid.uuid4()) for _ in range(4)]
    for i, dev in enumerate(devices[:3]):
        r = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + i * H, midnight + i * H + 20 * M)], device=dev))).json()
        assert r["accepted"] == 1
    r = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + 5 * H, midnight + 5 * H + 20 * M)], device=devices[3]))).json()
    assert r["accepted"] == 0 and r["rejected"][0]["reason"] == "device_limit"
    # a device the person already has keeps working
    ok = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + 6 * H, midnight + 6 * H + 20 * M)], device=devices[0]))).json()
    assert ok["accepted"] == 1


async def test_a_device_id_used_by_two_people_is_noted_not_refused(client):
    org = str(uuid.uuid4())
    a, b = str(uuid.uuid4()), str(uuid.uuid4())
    day, midnight = yday()
    shared = str(uuid.uuid4())      # one browser profile, two accounts: a normal shared computer
    for u, h in ((a, 9), (b, 11)):
        as_user(org, u)
        r = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + h * H, midnight + h * H + 30 * M)], device=shared))).json()
        assert r["accepted"] == 1                      # refusing would break every shared computer
    await rollup_day(day)
    for u in (a, b):
        as_user(org, u)
        flags = {x["code"]: x for x in (await summary(client, day))["anomalies"]}
        assert flags["shared_device"]["level"] == "info"


# ── session ownership ─────────────────────────────────────────────────────────
async def test_each_interval_records_the_verified_auth_session_that_sent_it(client, who):
    org, user = who
    _, midnight = yday()
    sid = str(uuid.uuid4())
    as_user(org, user, sid=sid)
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + 9 * H, midnight + 9 * H + 20 * M)]))
    as_user(org, user, sid="not-a-uuid")      # a malformed sid must neither break ingest nor be stored
    r = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + 10 * H, midnight + 10 * H + 20 * M)]))).json()
    assert r["accepted"] == 1
    got = await sql("SELECT auth_session_id::text AS s FROM activity_intervals WHERE user_id=:u ORDER BY started_at", u=user)
    assert [x.s for x in got] == [sid, None]


async def test_someone_elses_legacy_session_id_cannot_be_extended_or_claimed(client):
    org = str(uuid.uuid4())
    alice, mallory = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, alice)
    sid = (await client.post("/telemetry/beacon", json={"source": "web", "activeMs": 1000})).json()["sessionId"]
    before = await sql("SELECT last_seen_at, active_ms FROM user_sessions WHERE id=:i", i=sid)
    as_user(org, mallory)
    r = (await client.post("/telemetry/beacon", json={"source": "web", "sessionId": sid, "activeMs": 50_000})).json()
    assert r["sessionId"] != sid                                   # a new session of her own; Alice's is not touched
    after = await sql("SELECT last_seen_at, active_ms FROM user_sessions WHERE id=:i", i=sid)
    assert [tuple(x) for x in after] == [tuple(x) for x in before]


# ── what the server refused is visible ────────────────────────────────────────
async def test_a_client_that_sends_mostly_garbage_and_hits_the_quota_is_flagged(client, who, monkeypatch):
    org, user = who
    monkeypatch.setattr(settings, "max_intervals_per_user_day", 5)
    now = datetime.now(timezone.utc)
    today = now.astimezone(timezone.utc).date()
    bad = [wire("ACTIVE", now + 30 * M, now + 40 * M) for _ in range(30)]       # ends in the future
    r = (await client.post("/telemetry/intervals", json=batch(bad))).json()
    assert len(r["rejected"]) == 30 and r["accepted"] == 0
    good = [wire("ACTIVE", now - (400 - 5 * i) * M, now - (400 - 5 * i - 4) * M) for i in range(8)]
    r = (await client.post("/telemetry/intervals", json=batch(good))).json()
    assert r["accepted"] == 5 and sum(x["reason"] == "daily_quota" for x in r["rejected"]) == 3
    c = (await sql("SELECT accepted, rejected, quota_hits FROM activity_ingest_counters WHERE user_id=:u AND day=:d", u=user, d=today))[0]
    assert (c.accepted, c.rejected, c.quota_hits) == (5, 33, 1)
    await rollup_day(today)
    flags = {a["code"] for a in (await summary(client, today))["anomalies"]}
    assert {"many_rejected_intervals", "daily_quota_reached"} <= flags


async def test_nothing_is_recorded_for_an_org_that_switched_tracking_off(client):
    org, admin = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, admin, "org_admin")
    await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})
    _, midnight = yday()
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + 9 * H, midnight + 10 * H)]))
    assert (await sql("SELECT count(*) AS n FROM activity_devices WHERE org_id=:o", o=org))[0].n == 0
    assert (await sql("SELECT count(*) AS n FROM activity_ingest_counters WHERE org_id=:o", o=org))[0].n == 0
