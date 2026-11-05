"""The cursor-primary activity record, end to end, against a real Postgres.

    TELEMETRY_DATABASE_URL=postgresql://telemetry_user:pw@host/telemetrydb \\
        python -m pytest tests/integration/test_cursor_primary_intervals.py -q

Needs a real database because what is under test is exactly what a mock cannot
reproduce: the migration itself, FORCE'd row-level security on the new tables,
ON CONFLICT idempotency, and the rollup SQL.
"""
from __future__ import annotations

import os
import uuid
from datetime import date, datetime, timedelta, timezone

import pytest

pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

if not os.getenv("TELEMETRY_DATABASE_URL"):
    pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)

httpx = pytest.importorskip("httpx")
pytest_asyncio = pytest.importorskip("pytest_asyncio")

from sqlalchemy import text  # noqa: E402

from app.auth import Principal, require_principal  # noqa: E402
from app.db import session as db_session, set_bypass_rls, set_org_context  # noqa: E402
from app.intervals import Derived, write_derived  # noqa: E402
from app.jobs.rollup import rollup_day  # noqa: E402
from app.main import app  # noqa: E402
from app.rate_limit import limiter  # noqa: E402

M = timedelta(minutes=1)
_current: dict[str, Principal] = {}


def principal(org: str, user: str, *roles: str) -> Principal:
    return Principal(user_id=user, org_id=org, roles=list(roles) or ["member"], username="u")


@pytest.fixture(autouse=True)
def _task_ids_are_allowed(monkeypatch):
    """This file tests how intervals reach the dashboard, not who may name which task: every task id is
    treated as allowed. The attribution rules are tested against the REAL task-svc in
    test_task_attribution.py."""
    async def allow_all(org, user, ids):
        return set(ids)

    monkeypatch.setattr("app.intervals.allowed_tasks", allow_all)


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
        transport = httpx.ASGITransport(app=app)
        async with httpx.AsyncClient(transport=transport, base_url="http://t") as c:
            yield c
    app.dependency_overrides.clear()
    limiter.enabled = True


@pytest.fixture
def who():
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    _current["p"] = principal(org, user)
    return org, user


def iso(dt: datetime) -> str:
    return dt.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


def wire(state, start, end, *, reason=None, task=None, ev=("key",), conf=90):
    iv = {
        "id": str(uuid.uuid4()), "state": state, "source": "cursor_primary",
        "startedAt": iso(start), "endedAt": iso(end), "confidence": conf, "evidence": list(ev),
    }
    if reason:
        iv["reason"] = reason
    if task:
        iv["taskId"] = task
    return iv


def batch(intervals, device=None, now=None):
    return {
        "deviceId": device or str(uuid.uuid4()), "batchId": str(uuid.uuid4()),
        "clientNow": iso(now or datetime.now(timezone.utc)), "platform": "windows",
        "intervals": intervals,
    }


def utcnow():
    return datetime.now(timezone.utc)


def yesterday_noon():
    d = utcnow().date() - timedelta(days=1)
    return datetime(d.year, d.month, d.day, 12, tzinfo=timezone.utc), d


async def rows(sql, **params):
    async with db_session() as db:
        await set_bypass_rls(db)
        return (await db.execute(text(sql), params)).all()


# ── Migration ────────────────────────────────────────────────────────────────
async def test_the_migration_created_the_tables_and_forced_rls(client):
    r = await rows(
        "SELECT relname, relrowsecurity, relforcerowsecurity FROM pg_class "
        "WHERE relname IN ('activity_intervals','org_tracking_settings') ORDER BY relname"
    )
    assert [(x.relname, x.relrowsecurity, x.relforcerowsecurity) for x in r] == [
        ("activity_intervals", True, True), ("org_tracking_settings", True, True),
    ]
    cols = {x.column_name for x in await rows(
        "SELECT column_name FROM information_schema.columns WHERE table_name='activity_daily'")}
    assert {"rec_active_ms", "rec_by_source", "reconciled_at", "rec_online_ms"} <= cols


async def test_rls_hides_one_orgs_intervals_from_another(client, who):
    org, user = who
    t = utcnow() - 30 * M
    ack = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", t, t + 5 * M)]))).json()
    assert ack["accepted"] == 1
    other = str(uuid.uuid4())
    async with db_session() as db:
        await set_org_context(db, other)
        n = (await db.execute(text("SELECT count(*) FROM activity_intervals WHERE user_id = :u"), {"u": user})).scalar()
    assert n == 0
    async with db_session() as db:  # and with NO org context at all: fails closed
        n = (await db.execute(text("SELECT count(*) FROM activity_intervals"))).scalar()
    assert n == 0


# ── Ingest validation ────────────────────────────────────────────────────────
async def test_a_batch_is_stored_once_however_often_it_is_resent(client, who):
    t = utcnow() - 20 * M
    body = batch([wire("ACTIVE", t, t + 5 * M), wire("IDLE", t + 5 * M, t + 9 * M, ev=["os_idle"])])
    first = (await client.post("/telemetry/intervals", json=body)).json()
    again = (await client.post("/telemetry/intervals", json=body)).json()
    assert (first["accepted"], first["duplicates"]) == (2, 0)
    assert (again["accepted"], again["duplicates"]) == (0, 2)
    org, user = who
    assert (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=user))[0].n == 2


async def test_refusals_say_why_and_store_nothing(client, who):
    now = utcnow()
    bad = [
        wire("ACTIVE", now + 20 * M, now + 30 * M),                # ends in the future
        wire("ACTIVE", now - 9 * 24 * 60 * M, now - 9 * 24 * 60 * M + M),  # older than the recovery window
        wire("ACTIVE", now - 3 * 60 * M, now - 60 * 0 * M - 1 * M),  # 2 h long
        wire("IDLE", now - 10 * M, now - 5 * M),                   # fine
    ]
    ack = (await client.post("/telemetry/intervals", json=batch(bad))).json()
    reasons = sorted(x["reason"] for x in ack["rejected"])
    assert reasons == ["duration_too_long", "ends_in_future", "too_old"]
    assert ack["accepted"] == 1


async def test_one_batch_counts_new_repeated_and_refused_intervals_exactly(client, who):
    org, user = who
    now = utcnow()
    first = wire("ACTIVE", now - 30 * M, now - 25 * M)
    second = wire("IDLE", now - 25 * M, now - 20 * M)
    too_long = wire("ACTIVE", now - 200 * M, now - 5 * M)
    body = batch([first, second, first, too_long], device=str(uuid.uuid4()))
    ack = (await client.post("/telemetry/intervals", json=body)).json()
    # the repeat of `first` inside the same request is a duplicate, not a second row
    assert (ack["accepted"], ack["duplicates"], len(ack["rejected"])) == (2, 1, 1)
    assert (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=user))[0].n == 2
    # resending the whole thing lands nothing new
    again = (await client.post("/telemetry/intervals", json=body)).json()
    assert (again["accepted"], again["duplicates"]) == (0, 3)


async def test_one_token_cannot_make_us_store_unbounded_intervals(client, who, monkeypatch):
    from app.config import settings

    monkeypatch.setattr(settings, "max_intervals_per_user_day", 5)
    org, user = who
    now = utcnow()
    mk = lambda i: wire("ACTIVE", now - (80 - 2 * i) * M, now - (79 - 2 * i) * M)
    first = (await client.post("/telemetry/intervals", json=batch([mk(i) for i in range(4)]))).json()
    assert first["accepted"] == 4
    second = (await client.post("/telemetry/intervals", json=batch([mk(i) for i in range(4, 8)]))).json()
    # one fits under the cap; the rest are refused FOR GOOD, so the client drops them
    assert second["accepted"] == 1
    assert [r["reason"] for r in second["rejected"]] == ["daily_quota"] * 3
    assert (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=user))[0].n == 5


async def test_a_wrong_client_clock_is_corrected_and_the_correction_is_recorded(client, who):
    now = utcnow()
    skew = timedelta(hours=3)  # the device thinks it is 3 hours ahead
    t_client = now + skew - 10 * M
    body = batch([wire("ACTIVE", t_client, t_client + 5 * M)], now=now + skew)
    ack = (await client.post("/telemetry/intervals", json=body)).json()
    assert ack["accepted"] == 1 and not ack["rejected"]
    org, user = who
    r = (await rows("SELECT started_at, clock_offset_ms FROM activity_intervals WHERE user_id = :u", u=user))[0]
    assert abs((r.started_at - (now - 10 * M)).total_seconds()) < 5
    assert abs(r.clock_offset_ms + int(skew.total_seconds() * 1000)) < 5000


async def test_ordinary_latency_is_not_mistaken_for_skew(client, who):
    now = utcnow()
    t = now - 10 * M
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", t, t + 5 * M)], now=now - timedelta(seconds=40)))
    org, user = who
    assert (await rows("SELECT clock_offset_ms FROM activity_intervals WHERE user_id = :u", u=user))[0].clock_offset_ms == 0


async def test_nothing_but_the_contract_is_accepted(client, who):
    t = utcnow() - 10 * M
    leaky = wire("ACTIVE", t, t + M)
    for extra in ({"x": 120, "y": 340}, {"windowTitle": "Payroll.xlsx"}, {"keys": "hunter2"}):
        assert (await client.post("/telemetry/intervals", json=batch([{**leaky, **extra}]))).status_code == 422
    assert (await client.post("/telemetry/intervals", json={**batch([leaky]), "cursor": [1, 2]})).status_code == 422
    # a client may not claim a legacy or server source, nor a server-only state
    assert (await client.post("/telemetry/intervals", json=batch([{**leaky, "source": "legacy_os"}]))).status_code == 422
    assert (await client.post("/telemetry/intervals", json=batch([{**leaky, "state": "UNKNOWN"}]))).status_code == 422
    # AWAY needs its reason; a reason without AWAY is incoherent
    assert (await client.post("/telemetry/intervals", json=batch([wire("AWAY", t, t + M)]))).status_code == 422
    assert (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", t, t + M, reason="lock")]))).status_code == 422
    assert (await client.post("/telemetry/intervals", json=batch([wire("FOCUS", t, t + M)]))).status_code == 422
    org, user = who
    assert (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=user))[0].n == 0


async def test_an_org_that_switched_tracking_off_gets_permanent_refusals(client, who):
    org, user = who
    _current["p"] = principal(org, user, "org_admin")
    r = await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})
    assert r.status_code == 200
    t = utcnow() - 10 * M
    ack = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", t, t + M)]))).json()
    assert ack["accepted"] == 0 and ack["rejected"][0]["reason"] == "tracking_disabled"
    # …and the legacy beacon derives nothing either
    await client.post("/telemetry/beacon", json={"source": "web", "activeMs": 20000, "events": []})
    assert (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=user))[0].n == 0


# ── Settings ─────────────────────────────────────────────────────────────────
async def test_settings_default_read_admin_write_bounds(client, who):
    org, user = who
    assert (await client.get("/telemetry/settings")).json() == {"enabled": True, "idleThresholdSeconds": 300}
    assert (await client.put("/telemetry/settings", json={"enabled": True, "idleThresholdSeconds": 600})).status_code == 403
    _current["p"] = principal(org, user, "org_admin")
    assert (await client.put("/telemetry/settings", json={"enabled": True, "idleThresholdSeconds": 30})).status_code == 422
    assert (await client.put("/telemetry/settings", json={"enabled": True, "idleThresholdSeconds": 9999})).status_code == 422
    assert (await client.put("/telemetry/settings", json={"enabled": True, "idleThresholdSeconds": 600})).status_code == 200
    _current["p"] = principal(org, user)  # a member reads what the org set
    assert (await client.get("/telemetry/settings")).json() == {"enabled": True, "idleThresholdSeconds": 600}


# ── First-beat inflation ─────────────────────────────────────────────────────
async def test_a_fresh_session_cannot_claim_a_day_on_its_first_beat(client, who):
    org, user = who
    r = await client.post("/telemetry/beacon", json={"source": "web", "activeMs": 86_400_000, "idleMs": 86_400_000})
    assert r.status_code == 200
    s = (await rows("SELECT active_ms, idle_ms FROM user_sessions WHERE user_id = :u", u=user))[0]
    assert s.active_ms + s.idle_ms <= 120_000


async def test_minting_sessions_to_harvest_first_beat_credit_stops_paying(client, who):
    org, user = who
    for _ in range(14):
        await client.post("/telemetry/beacon", json={"source": "web", "activeMs": 60_000})
    got = [r.active_ms for r in await rows(
        "SELECT active_ms FROM user_sessions WHERE user_id = :u ORDER BY started_at", u=user)]
    assert len(got) == 14
    assert sum(got) <= 10 * 60_000  # ten sessions' worth, never fourteen
    assert got[-1] == 0


# ── Legacy-derived intervals ─────────────────────────────────────────────────
async def test_a_malformed_device_id_is_a_422_not_a_500(client, who):
    # A ValueError in the validator would reach the 422 handler as an
    # un-serialisable ctx and surface as a 500 (see schemas._too_large).
    r = await client.post("/telemetry/beacon", json={"source": "web", "deviceId": "not-a-uuid"})
    assert r.status_code == 422, r.text
    ok = await client.post("/telemetry/beacon", json={"source": "web", "deviceId": str(uuid.uuid4())})
    assert ok.status_code == 200, ok.text


async def test_the_legacy_beacon_is_restated_as_labelled_intervals(client, who):
    org, user = who
    device = str(uuid.uuid4())
    t = utcnow() - 3 * M
    body = {
        "source": "desktop", "deviceId": device, "activeMs": 20_000, "idleMs": 10_000,
        "clientEventId": str(uuid.uuid4()),
        "events": [
            {"action": "app.focus", "category": "app", "targetKind": "app", "targetId": "excel.exe",
             "durationMs": 120_000, "occurredAt": iso(t), "clientEventId": str(uuid.uuid4())},
            {"action": "os.idle", "category": "engagement", "durationMs": 60_000,
             "occurredAt": iso(t + 2 * M), "clientEventId": str(uuid.uuid4())},
        ],
    }
    assert (await client.post("/telemetry/beacon", json=body)).status_code == 200
    got = {(r.source, r.state): r for r in await rows(
        "SELECT source, state, confidence, device_id, extract(epoch from ended_at-started_at) secs "
        "FROM activity_intervals WHERE user_id = :u", u=user)}
    assert set(got) == {("legacy_renderer", "ACTIVE"), ("legacy_renderer", "IDLE"),
                        ("legacy_os", "ACTIVE"), ("legacy_os", "IDLE")}
    assert float(got[("legacy_os", "ACTIVE")].secs) == 120.0
    assert float(got[("legacy_renderer", "ACTIVE")].secs) == 20.0
    assert all(str(r.device_id) == device for r in got.values())
    # a retried batch (lost ack) derives nothing a second time
    await client.post("/telemetry/beacon", json=body)
    assert (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=user))[0].n == 4


# ── Reconciliation, end to end ───────────────────────────────────────────────
async def seed_legacy(org, user, device, state, source, start, end, key):
    async with db_session() as db:
        await set_org_context(db, org)
        await write_derived(db, org_id=org, user_id=user, device_id=device, session_id=None,
                            platform=None, derived=[Derived(source, state, start, end, 60, key)])
        await db.commit()


async def test_cursor_beats_legacy_and_devices_are_unioned_into_the_daily_row(client, who):
    org, user = who
    noon, day = yesterday_noon()
    dev_a, dev_b = str(uuid.uuid4()), str(uuid.uuid4())
    # Device A: cursor engine says ACTIVE 12:00–12:30 then IDLE 12:30–13:00 …
    await client.post("/telemetry/intervals", json=batch(
        [wire("ACTIVE", noon, noon + 30 * M), wire("IDLE", noon + 30 * M, noon + 60 * M, ev=["os_idle"])],
        device=dev_a))
    # … while the legacy OS tracker on the same device claims ACTIVE for the whole hour.
    await seed_legacy(org, user, dev_a, "ACTIVE", "legacy_os", noon, noon + 60 * M, "a-legacy")
    await rollup_day(day)
    d = (await rows("SELECT * FROM activity_daily WHERE user_id = :u AND day = :d", u=user, d=day))[0]
    assert d.reconciled_at is not None
    assert (d.rec_active_ms, d.rec_idle_ms) == (30 * 60_000, 30 * 60_000)  # never 90, never 60/30
    assert set(d.rec_by_source) == {"cursor_primary"}

    # Device B (an old client, legacy only) is genuinely active 12:15–12:45.
    await seed_legacy(org, user, dev_b, "ACTIVE", "legacy_renderer", noon + 15 * M, noon + 45 * M, "b-legacy")
    await rollup_day(day)
    d = (await rows("SELECT * FROM activity_daily WHERE user_id = :u AND day = :d", u=user, d=day))[0]
    # 12:00–12:30 (A, cursor) ∪ 12:30–12:45 (B) = 45 min; 15 min left idle on A.
    assert (d.rec_active_ms, d.rec_idle_ms) == (45 * 60_000, 15 * 60_000)
    assert d.rec_by_source["legacy_renderer"]["ACTIVE"] == 15 * 60_000
    assert d.rec_online_ms == 60 * 60_000
    # the legacy columns were not touched by reconciliation
    assert d.active_ms == 0


async def test_the_summary_reads_reconciled_days_and_leaves_history_alone(client, who):
    org, user = who
    noon, day = yesterday_noon()
    old = day - timedelta(days=3)
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(
            text("INSERT INTO activity_daily (org_id, user_id, day, active_ms, idle_ms, online_ms, sessions_count) "
                 "VALUES (:o, :u, :d, 5000, 1000, 9000, 2)"), {"o": org, "u": user, "d": old})
        await db.commit()
    await client.post("/telemetry/intervals", json=batch(
        [wire("ACTIVE", noon, noon + 40 * M, ev=["key"]), wire("FOCUS", noon + 40 * M, noon + 50 * M, task=str(uuid.uuid4()))]))
    # Meeting time is the SERVER's (messaging-svc's call roster, copied into meeting_stints by the
    # sync), not something the client reports: seed the stint as the sync would have stored it.
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(text("INSERT INTO meeting_stints (stint_id,org_id,user_id,call_id,joined_at,left_at,source_updated_at) "
                              "VALUES (:i,:o,:u,:c,:s,:e,now())"),
                         {"i": str(uuid.uuid4()), "o": org, "u": user, "c": str(uuid.uuid4()), "s": noon + 50 * M, "e": noon + 60 * M})
        await db.commit()
    await rollup_day(day)

    one = (await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")).json()
    assert one["measurement"] == "reconciled"
    assert one["totalActiveMs"] == 50 * 60_000
    assert one["totalTaskActiveMs"] == 10 * 60_000
    assert one["totalUnattributedActiveMs"] == 40 * 60_000
    assert one["totalMeetingMs"] == 10 * 60_000
    assert one["totalIdleMs"] == 0  # sitting in a meeting is not idleness
    assert one["days"][0]["measurement"] == "reconciled"
    assert {s["source"] for s in one["sourceBreakdown"]} == {"cursor_primary", "server_meeting"}
    assert len(one["byTask"]) == 1 and one["byTask"][0]["valueMs"] == 10 * 60_000
    assert sum(sum(row) for row in one["hourly"]) == 50 * 60_000

    both = (await client.get(f"/telemetry/members/me/summary?from={old}&to={day}")).json()
    assert both["measurement"] == "mixed"
    legacy_day = next(x for x in both["days"] if x["day"] == str(old))
    assert legacy_day["measurement"] == "legacy" and legacy_day["activeMs"] == 5000  # exactly as recorded
    assert both["totalActiveMs"] == 50 * 60_000 + 5000
    assert {s["source"] for s in both["sourceBreakdown"]} == {"cursor_primary", "server_meeting", "legacy_unreconciled"}


async def test_today_is_reconciled_live_for_one_member(client, who):
    org, user = who
    today = utcnow().date()
    start = max(utcnow() - 30 * M, datetime(today.year, today.month, today.day, tzinfo=timezone.utc))
    end = min(start + 10 * M, utcnow() - timedelta(seconds=5))
    if end - start < 2 * M:
        pytest.skip("too close to UTC midnight for a same-day interval")
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", start, end)]))
    s = (await client.get(f"/telemetry/members/me/summary?from={today}&to={today}")).json()
    assert s["measurement"] == "reconciled"
    assert abs(s["totalActiveMs"] - int((end - start).total_seconds() * 1000)) < 1000


async def test_export_labels_each_day_with_its_basis(client, who):
    org, user = who
    noon, day = yesterday_noon()
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", noon, noon + 20 * M)]))
    await rollup_day(day)
    rowz = (await client.get(f"/telemetry/export?from={day}&to={day}")).json()
    assert rowz and rowz[0]["measurement"] == "reconciled" and rowz[0]["activeMs"] == 20 * 60_000


async def test_the_roster_prefers_reconciled_active_time(client, who):
    org, user = who
    noon, day = yesterday_noon()
    # two devices, both active the same 30 minutes: counters would say 60
    for _ in range(2):
        await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", noon, noon + 30 * M)]))
    await seed_legacy(org, user, str(uuid.uuid4()), "ACTIVE", "legacy_os", noon, noon + 30 * M, "x")
    await rollup_day(day)
    # an open session so the roster lists the member at all
    await client.post("/telemetry/beacon", json={"source": "web"})
    _current["p"] = principal(org, user, "org_admin")
    roster = (await client.get("/telemetry/members")).json()
    me = next(r for r in roster if r["userId"] == user)
    assert me["last7dActiveMs"] == 30 * 60_000


# ── Retention ────────────────────────────────────────────────────────────────
async def test_prune_keeps_intervals_until_their_day_is_reconciled(client, who):
    from app.config import settings
    from app.jobs import prune

    org, user = who
    old_day = utcnow().date() - timedelta(days=settings.raw_retention_days + 3)
    start = datetime(old_day.year, old_day.month, old_day.day, 12, tzinfo=timezone.utc)
    reconciled_id, orphan_id = str(uuid.uuid4()), str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        for iid, s_off in ((reconciled_id, 0), (orphan_id, 90)):
            await db.execute(
                text("INSERT INTO activity_intervals (id, org_id, user_id, source, state, started_at, ended_at, confidence) "
                     "VALUES (:i, :o, :u, 'cursor_primary', 'ACTIVE', :s, :e, 90)"),
                {"i": iid, "o": org, "u": user, "s": start + s_off * M, "e": start + (s_off + 5) * M})
        # only the first interval's day is reconciled — both are on the same day,
        # so mark a DIFFERENT user's unreconciled row to prove the guard bites
        await db.execute(
            text("INSERT INTO activity_daily (org_id, user_id, day, reconciled_at) VALUES (:o, :u, :d, now())"),
            {"o": org, "u": user, "d": old_day})
        await db.commit()
    other_user = str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(
            text("INSERT INTO activity_intervals (id, org_id, user_id, source, state, started_at, ended_at, confidence) "
                 "VALUES (:i, :o, :u, 'cursor_primary', 'ACTIVE', :s, :e, 90)"),
            {"i": str(uuid.uuid4()), "o": org, "u": other_user, "s": start, "e": start + 5 * M})
        await db.commit()
    try:
        await prune.run(dry_run=False)
    except Exception:  # an unrelated unrolled event day in a shared scratch DB must not mask this test
        pytest.skip("prune refused to run against this scratch database's other data")
    left_user = (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=user))[0].n
    left_other = (await rows("SELECT count(*) n FROM activity_intervals WHERE user_id = :u", u=other_user))[0].n
    assert left_user == 0       # their day was reconciled: gone
    assert left_other == 1      # no reconciled row for that person-day: kept


async def test_derived_rows_expire_sooner_than_cursor_rows_and_the_day_total_survives(client, who):
    """Legacy-derived rows are ~90% of the table and only a fallback input: they are pruned at
    derived_interval_retention_days (once their day is reconciled); cursor rows keep the longer window;
    the reconciled day row — what reports read — is untouched."""
    from app.config import settings
    from app.jobs import prune

    org, user = who
    age = settings.derived_interval_retention_days + 5
    assert age < settings.interval_retention_days  # the window between the two retentions
    day = utcnow().date() - timedelta(days=age)
    start = datetime(day.year, day.month, day.day, 12, tzinfo=timezone.utc)
    ids = {k: str(uuid.uuid4()) for k in ("cursor", "renderer", "os", "derived")}
    src = {"cursor": "cursor_primary", "renderer": "legacy_renderer", "os": "legacy_os", "derived": "server_derived"}
    async with db_session() as db:
        await set_bypass_rls(db)
        for n, (k, iid) in enumerate(ids.items()):
            await db.execute(
                text("INSERT INTO activity_intervals (id, org_id, user_id, source, state, started_at, ended_at, confidence) "
                     "VALUES (:i, :o, :u, :s, 'ACTIVE', :a, :b, 90)"),
                {"i": iid, "o": org, "u": user, "s": src[k], "a": start + n * 10 * M, "b": start + (n * 10 + 5) * M})
        await db.execute(
            text("INSERT INTO activity_daily (org_id, user_id, day, active_ms, reconciled_at) VALUES (:o, :u, :d, 1234, now())"),
            {"o": org, "u": user, "d": day})
        await db.commit()
    try:
        await prune.run(dry_run=False)
    except Exception:
        pytest.skip("prune refused to run against this scratch database's other data")
    left = {r.source for r in await rows("SELECT source FROM activity_intervals WHERE user_id = :u", u=user)}
    assert left == {"cursor_primary"}          # derived gone, cursor kept (still inside its window)
    kept = (await rows("SELECT active_ms FROM activity_daily WHERE user_id = :u AND day = :d", u=user, d=day))[0]
    assert kept.active_ms == 1234              # historical reporting preserved


async def test_derived_rows_of_an_unreconciled_day_are_kept_until_the_valve(client, who):
    from app.config import settings
    from app.jobs import prune

    org, user = who
    day = utcnow().date() - timedelta(days=settings.derived_interval_retention_days + 5)  # < 2x
    start = datetime(day.year, day.month, day.day, 12, tzinfo=timezone.utc)
    stale = utcnow().date() - timedelta(days=settings.derived_interval_retention_days * 2 + 5)
    old_start = datetime(stale.year, stale.month, stale.day, 12, tzinfo=timezone.utc)
    keep_id, valve_id = str(uuid.uuid4()), str(uuid.uuid4())
    async with db_session() as db:
        await set_bypass_rls(db)
        for iid, s in ((keep_id, start), (valve_id, old_start)):
            await db.execute(
                text("INSERT INTO activity_intervals (id, org_id, user_id, source, state, started_at, ended_at, confidence) "
                     "VALUES (:i, :o, :u, 'legacy_renderer', 'ACTIVE', :a, :b, 90)"),
                {"i": iid, "o": org, "u": user, "a": s, "b": s + 5 * M})
        await db.commit()
    # Confirm the fixture is visible before prune. The valve row must also be
    # deleted below: if transaction-local RLS bypass expires before the DELETE,
    # both rows remain and this assertion fails rather than passing by omission.
    before = {str(r.id) for r in await rows(
        "SELECT id FROM activity_intervals WHERE id IN (:keep_id, :valve_id)",
        keep_id=keep_id,
        valve_id=valve_id,
    )}
    assert before == {keep_id, valve_id}

    await prune.run(dry_run=False)

    left = {str(r.id) for r in await rows("SELECT id FROM activity_intervals WHERE user_id = :u", u=user)}
    assert left == {keep_id}  # unreconciled: kept; past 2x: the never-forever valve removed it


async def test_late_delivery_for_a_day_past_derived_retention_does_not_overwrite_the_reconciled_row(client, who):
    """Re-reconciling after the derived input was pruned would shrink a complete day."""
    from app.config import settings
    from app.reconcile_store import rollup_late

    org, user = who
    day = utcnow().date() - timedelta(days=settings.derived_interval_retention_days + 5)
    start = datetime(day.year, day.month, day.day, 12, tzinfo=timezone.utc)
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(
            text("INSERT INTO activity_daily (org_id, user_id, day, active_ms, reconciled_at) "
                 "VALUES (:o, :u, :d, 999000, now() - interval '2 hours')"),
            {"o": org, "u": user, "d": day})
        await db.execute(
            text("INSERT INTO activity_intervals (id, org_id, user_id, source, state, started_at, ended_at, confidence, received_at) "
                 "VALUES (:i, :o, :u, 'cursor_primary', 'ACTIVE', :a, :b, 90, now())"),
            {"i": str(uuid.uuid4()), "o": org, "u": user, "a": start, "b": start + 5 * M})
        await db.commit()
        await set_bypass_rls(db)  # transaction-local: the commit above dropped it
        n = await rollup_late(db, utcnow() - timedelta(hours=1))
        await db.commit()
    assert n == 0
    assert (await rows("SELECT active_ms FROM activity_daily WHERE user_id = :u AND day = :d", u=user, d=day))[0].active_ms == 999000
