"""Phase 7 validation: what a MODIFIED client can and cannot do to the activity record.

Each test is an attack attempt against the real HTTP surface and real Postgres. Tests
named LIMITATION_* assert behaviour that is a known, accepted weakness (the attack
succeeds) so that the limitation is demonstrated and cannot silently change.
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
from app.db import session as db_session, set_bypass_rls, set_org_context  # noqa: E402
from app.jobs.rollup import rollup_day  # noqa: E402
from app.main import app  # noqa: E402
from app.rate_limit import limiter  # noqa: E402

M = timedelta(minutes=1)
H = timedelta(hours=1)
_current: dict[str, Principal] = {}


def as_user(org, user, *roles):
    _current["p"] = Principal(user_id=user, org_id=org, roles=list(roles) or ["member"], username="u")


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
           "confidence": 100, "evidence": ["key"]}
    out.update(kw)
    return out


def batch(ivs, device=None, now=None):
    return {"deviceId": device or str(uuid.uuid4()), "batchId": str(uuid.uuid4()),
            "clientNow": iso(now or datetime.now(timezone.utc)), "platform": "web", "intervals": ivs}


def yday():
    d = datetime.now(timezone.utc).date() - timedelta(days=1)
    return d, datetime(d.year, d.month, d.day, tzinfo=timezone.utc)


async def active_ms(client, day):
    r = await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")
    assert r.status_code == 200, r.text
    return r.json()["totalActiveMs"]


async def count(sql, **p):
    async with db_session() as db:
        await set_bypass_rls(db)
        return (await db.execute(text(sql), p)).scalar()


@pytest.fixture
def who():
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, user)
    return org, user


# ── fabrication ────────────────────────────────────────────────────────────────
async def test_LIMITATION_a_modified_client_can_claim_a_full_day_of_activity(client, who):
    """The record cannot prove presence: a client that simply asserts ACTIVE for every minute is believed."""
    day, midnight = yday()
    ivs = [wire("ACTIVE", midnight + i * H, midnight + (i + 1) * H) for i in range(24)]
    r = await client.post("/telemetry/intervals", json=batch(ivs))
    assert r.json()["accepted"] == 24
    await rollup_day(day)
    assert await active_ms(client, day) == 24 * 3_600_000  # the whole day, fabricated


async def test_excessive_durations_cannot_exceed_the_wall_clock(client, who):
    """Claiming 5 devices x 24 h, plus every legacy source, still yields at most the day."""
    day, midnight = yday()
    for _ in range(5):
        ivs = [wire("ACTIVE", midnight + i * H, midnight + (i + 1) * H) for i in range(24)]
        await client.post("/telemetry/intervals", json=batch(ivs))
    await rollup_day(day)
    assert await active_ms(client, day) == 24 * 3_600_000  # not 120 h


async def test_a_single_interval_longer_than_an_hour_is_refused(client, who):
    _, midnight = yday()
    r = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight, midnight + 90 * M)]))).json()
    assert r["accepted"] == 0 and r["rejected"][0]["reason"] == "duration_too_long"


# ── replay / duplicates / forged ids ───────────────────────────────────────────
async def test_replaying_a_batch_or_one_interval_many_times_changes_nothing(client, who):
    org, user = who
    day, midnight = yday()
    body = batch([wire("ACTIVE", midnight + 9 * H, midnight + 9 * H + 30 * M)])
    for _ in range(25):
        await client.post("/telemetry/intervals", json=body)
    # same interval id re-sent in a brand-new batch (a different batchId)
    again = {**body, "batchId": str(uuid.uuid4())}
    r = (await client.post("/telemetry/intervals", json=again)).json()
    assert r["accepted"] == 0 and r["duplicates"] == 1
    assert await count("SELECT count(*) FROM activity_intervals WHERE user_id=:u", u=user) == 1
    await rollup_day(day)
    assert await active_ms(client, day) == 30 * 60_000


async def test_replaying_the_same_interval_under_many_device_ids_never_adds_time(client, who):
    """Storage is bounded by the daily quota; the TIME cannot grow, because overlapping devices are unioned."""
    org, user = who
    day, midnight = yday()
    iv = wire("ACTIVE", midnight + 9 * H, midnight + 9 * H + 30 * M)
    for _ in range(30):
        await client.post("/telemetry/intervals", json=batch([iv], device=str(uuid.uuid4())))
    await rollup_day(day)
    assert await active_ms(client, day) == 30 * 60_000


async def test_a_forged_device_id_cannot_touch_another_users_intervals(client):
    org = str(uuid.uuid4())
    alice, mallory = str(uuid.uuid4()), str(uuid.uuid4())
    day, midnight = yday()
    device = str(uuid.uuid4())
    iv = wire("ACTIVE", midnight + 9 * H, midnight + 9 * H + 30 * M)
    as_user(org, alice)
    await client.post("/telemetry/intervals", json=batch([iv], device=device))
    # Mallory (same org) uses Alice's device id AND the very same interval id
    as_user(org, mallory)
    r = (await client.post("/telemetry/intervals", json=batch([iv], device=device))).json()
    assert r["accepted"] == 1  # a separate row, owned by Mallory
    assert await count("SELECT count(*) FROM activity_intervals WHERE user_id=:u", u=alice) == 1
    assert await count("SELECT count(*) FROM activity_intervals WHERE user_id=:u", u=mallory) == 1
    await rollup_day(day)
    as_user(org, alice)
    assert await active_ms(client, day) == 30 * 60_000  # unchanged by Mallory


# ── timestamps ─────────────────────────────────────────────────────────────────
@pytest.mark.parametrize("label, mk, expect", [
    ("future", lambda n: wire("ACTIVE", n + 30 * M, n + 40 * M), "ends_in_future"),
    ("8 days old", lambda n: wire("ACTIVE", n - timedelta(days=8), n - timedelta(days=8) + M), "too_old"),
    ("zero length", None, 422),
    ("end before start", None, 422),
])
async def test_invalid_timestamps_are_refused(client, who, label, mk, expect):
    now = datetime.now(timezone.utc)
    if mk is not None:
        r = (await client.post("/telemetry/intervals", json=batch([mk(now)]))).json()
        assert r["accepted"] == 0 and r["rejected"][0]["reason"] == expect
        return
    a = now - 30 * M
    bad = wire("ACTIVE", a, a if label == "zero length" else a - M)
    resp = await client.post("/telemetry/intervals", json=batch([bad]))
    # stored intervals must end after they start: refused either at the API or the CHECK constraint
    assert resp.status_code == 422 or resp.json()["accepted"] == 0


async def test_malformed_timestamps_and_shapes_are_422_not_500(client, who):
    now = datetime.now(timezone.utc)
    ok = wire("ACTIVE", now - 20 * M, now - 10 * M)
    for mutate in (
        lambda b: b["intervals"][0].update(startedAt="2026-11-05T10:00:00"),  # no UTC offset
        lambda b: b["intervals"][0].update(startedAt="not a date"),
        lambda b: b["intervals"][0].update(endedAt="9999-12-31T23:59:59Z"),
        lambda b: b["intervals"][0].update(confidence=101),
        lambda b: b["intervals"][0].update(id="not-a-uuid"),
        lambda b: b["intervals"][0].update(evidence=["telepathy"]),
        lambda b: b["intervals"][0].update(state="DISCONNECTED"),
        lambda b: b.update(deviceId="x"),
        lambda b: b.update(intervals=[]),
        lambda b: b.update(intervals=[wire("ACTIVE", now - 20 * M, now - 10 * M) for _ in range(201)]),
        lambda b: b.update(platform="amiga"),
    ):
        b = batch([dict(ok)])
        mutate(b)
        r = await client.post("/telemetry/intervals", json=b)
        # Refused either at the schema (422) or per interval with a reason (200, accepted 0); never a 500.
        assert r.status_code == 422 or (r.status_code == 200 and r.json()["accepted"] == 0), (r.status_code, r.text[:200])


# ── organisation controls and isolation ────────────────────────────────────────
async def test_tracking_controls_cannot_be_bypassed_or_changed_by_a_member(client):
    org_a, org_b = str(uuid.uuid4()), str(uuid.uuid4())
    admin, member = str(uuid.uuid4()), str(uuid.uuid4())
    now = datetime.now(timezone.utc)
    as_user(org_a, admin, "org_admin")
    assert (await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})).status_code == 200
    as_user(org_a, member)
    assert (await client.put("/telemetry/settings", json={"enabled": True, "idleThresholdSeconds": 300})).status_code == 403
    r = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", now - 20 * M, now - 10 * M)]))).json()
    assert r["accepted"] == 0 and r["rejected"][0]["reason"] == "tracking_disabled"
    # A body field naming a different org changes nothing (and is refused outright)
    b = batch([wire("ACTIVE", now - 20 * M, now - 10 * M)])
    b["orgId"] = org_b
    assert (await client.post("/telemetry/intervals", json=b)).status_code == 422
    # Org A's switch does not affect org B
    as_user(org_b, str(uuid.uuid4()))
    r = (await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", now - 20 * M, now - 10 * M)]))).json()
    assert r["accepted"] == 1


async def test_another_organisations_activity_is_unreachable(client):
    org_a, org_b = str(uuid.uuid4()), str(uuid.uuid4())
    alice, bob_admin = str(uuid.uuid4()), str(uuid.uuid4())
    day, midnight = yday()
    as_user(org_a, alice)
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + 9 * H, midnight + 10 * H)]))
    await rollup_day(day)
    as_user(org_b, bob_admin, "org_admin")  # an ADMIN, of the wrong org
    for path in (f"/telemetry/members/{alice}/summary?from={day}&to={day}",
                 f"/telemetry/members/{alice}/timeline", f"/telemetry/members/{alice}/sessions"):
        r = await client.get(path)
        body = r.json() if r.content else {}
        assert r.status_code in (403, 404) or not body.get("totalActiveMs"), (path, r.status_code, str(body)[:200])
    org = (await client.get(f"/telemetry/org/summary?from={day}&to={day}")).json()
    assert all(m["userId"] != alice for m in org.get("members", []))
    assert all(d["activeMs"] == 0 for d in org.get("days", []))
    # …and at the database, with the other org's context, the rows are invisible (forced RLS)
    async with db_session() as db:
        await set_org_context(db, org_b)
        assert (await db.execute(text("SELECT count(*) FROM activity_intervals"))).scalar() == 0
        assert (await db.execute(text("SELECT count(*) FROM activity_daily WHERE user_id=:u"), {"u": alice})).scalar() == 0


async def test_a_member_cannot_read_a_colleagues_record(client):
    org = str(uuid.uuid4())
    alice, bob = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, bob)
    r = await client.get(f"/telemetry/members/{alice}/summary")
    assert r.status_code == 403


# ── history ────────────────────────────────────────────────────────────────────
async def test_there_is_no_way_to_edit_or_delete_stored_intervals(client, who):
    iid = str(uuid.uuid4())
    for method in ("put", "patch", "delete"):
        r = await getattr(client, method)(f"/telemetry/intervals/{iid}")
        assert r.status_code in (404, 405), (method, r.status_code)
    for method in ("put", "patch", "delete"):
        r = await getattr(client, method)("/telemetry/intervals")
        assert r.status_code == 405


async def test_LIMITATION_late_backdated_intervals_within_seven_days_do_change_a_past_day(client, who):
    """Offline recovery requires accepting old intervals, so a past day can GAIN time for up to
    seven days (by design). It can never lose any, and never past the wall clock."""
    from app.jobs.rollup import roller

    day = datetime.now(timezone.utc).date() - timedelta(days=5)
    t = datetime(day.year, day.month, day.day, 9, tzinfo=timezone.utc)
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", t, t + 30 * M)]))
    await rollup_day(day)
    before = await active_ms(client, day)
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", t + 2 * H, t + 3 * H)]))
    await roller.roll_once()
    after = await active_ms(client, day)
    assert after >= before and after == 90 * 60_000


# ── trust boundaries that do NOT exist ─────────────────────────────────────────
async def test_meeting_state_is_not_a_client_claim_any_more(client, who):
    """Phase 7 found MEETING believable from a client (D1). Phase 8: the server's call roster is the
    only source of meeting time; a client's MEETING interval is refused and counts for nothing."""
    day, midnight = yday()
    r = (await client.post("/telemetry/intervals", json=batch([
        wire("MEETING", midnight + 9 * H, midnight + 10 * H, evidence=["meeting"], confidence=80)]))).json()
    assert r["accepted"] == 0 and r["rejected"][0]["reason"] == "meeting_server_authoritative"
    await rollup_day(day)
    s = (await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")).json()
    assert s["totalMeetingMs"] == 0


async def test_a_task_id_the_person_cannot_attribute_to_is_stripped_not_believed(client, who):
    """Phase 7 found a task id accepted unchecked (L5). Now the owning service is asked; with no verification
    available the time is kept as plain ACTIVE and the attribution is refused (the end-to-end cases, against
    the real task-svc, are in test_task_attribution.py)."""
    day, midnight = yday()
    foreign = str(uuid.uuid4())
    r = (await client.post("/telemetry/intervals", json=batch([
        wire("FOCUS", midnight + 9 * H, midnight + 10 * H, taskId=foreign)]))).json()
    assert r["accepted"] == 1 and len(r["unattributed"]) == 1
    await rollup_day(day)
    s = (await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")).json()
    assert s["totalActiveMs"] == 3_600_000 and s["totalTaskActiveMs"] == 0 and s["byTask"] == []


# ── limits ─────────────────────────────────────────────────────────────────────
async def test_the_request_rate_limit_applies(client, who):
    limiter.enabled = True
    limiter.reset()
    try:
        now = datetime.now(timezone.utc)
        statuses = []
        for i in range(62):
            r = await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", now - 120 * M + i * M, now - 120 * M + i * M + 30 * timedelta(seconds=1))]))
            statuses.append(r.status_code)
        assert statuses[:60].count(200) == 60 and 429 in statuses[60:], statuses[55:]
    finally:
        limiter.enabled = False


async def test_an_oversized_body_is_refused_before_parsing(client, who):
    r = await client.post("/telemetry/intervals", content=b"x" * (2 * 1024 * 1024), headers={"content-type": "application/json"})
    assert r.status_code in (413, 422)
