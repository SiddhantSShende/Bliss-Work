"""Phase 8 — server-authoritative meetings.

Meeting time comes from messaging-svc's call roster (a ledger of continuous stints), never from a
client. These tests cover: the pull from the REAL feed shape (a fixture recorded from the real Go
handler), refusal of client MEETING, reconnect gaps, several participants, no duplicate duration,
open-stint bounds, cross-tenant isolation, and sync failure behaviour.

    TELEMETRY_DATABASE_URL=postgresql://… pytest tests/integration/test_meeting_authority.py
"""
from __future__ import annotations

import copy
import json
import os
import threading
import uuid
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

if not os.getenv("TELEMETRY_DATABASE_URL"):
    pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)

httpx = pytest.importorskip("httpx")
pytest_asyncio = pytest.importorskip("pytest_asyncio")

from sqlalchemy import text  # noqa: E402

from app.auth import Principal, require_principal  # noqa: E402
from app.config import settings  # noqa: E402
from app.db import session as db_session, set_bypass_rls, set_org_context  # noqa: E402
from app.jobs.rollup import rollup_day  # noqa: E402
from app.main import app  # noqa: E402
from app.meeting_sync import sync_meeting_stints  # noqa: E402
from app.rate_limit import limiter  # noqa: E402

M = timedelta(minutes=1)
H = timedelta(hours=1)
FIXTURE = json.loads((Path(__file__).parent.parent / "fixtures" / "messaging_stints_page.json").read_text())
TOKEN = "messaging-test-token"
_current: dict[str, Principal] = {}


def as_user(org, user, *roles):
    _current["p"] = Principal(user_id=user, org_id=org, roles=list(roles) or ["member"], username="u")


def iso(dt):
    return dt.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


@pytest_asyncio.fixture(loop_scope="module", scope="module")
async def client():
    limiter.enabled = False
    async with app.router.lifespan_context(app):
        app.dependency_overrides[require_principal] = lambda: _current["p"]
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
            yield c
    app.dependency_overrides.clear()
    limiter.enabled = True


# ── a real HTTP server standing in for messaging-svc, serving RECORDED real output ──
class _Feed:
    def __init__(self):
        self.page = copy.deepcopy(FIXTURE["page"])
        self.status = 200
        self.requests: list[dict] = []


@pytest.fixture
def feed(monkeypatch):
    f = _Feed()

    class H_(BaseHTTPRequestHandler):
        def do_GET(self):  # noqa: N802
            f.requests.append({"path": self.path, "token": self.headers.get("X-Internal-Token")})
            if self.headers.get("X-Internal-Token") != TOKEN:
                self.send_response(401); self.end_headers(); return
            self.send_response(f.status); self.send_header("content-type", "application/json"); self.end_headers()
            if f.status == 200:
                self.wfile.write(json.dumps(f.page).encode())

        def log_message(self, *a):  # silence
            pass

    srv = ThreadingHTTPServer(("127.0.0.1", 0), H_)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    monkeypatch.setattr(settings, "messaging_internal_base", f"http://127.0.0.1:{srv.server_address[1]}")
    monkeypatch.setattr(settings, "messaging_internal_token", TOKEN)
    monkeypatch.setattr(settings, "meeting_sync_enabled", True)
    yield f
    srv.shutdown()


async def reset_sync_state():
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(text("UPDATE meeting_sync_state SET after_updated_at='epoch', after_id='00000000-0000-0000-0000-000000000000', "
                              "last_ok_at=NULL, last_error=NULL, last_error_at=NULL, stints_total=0 WHERE id=1"))
        await db.execute(text("DELETE FROM meeting_stints"))
        await db.commit()


async def state():
    async with db_session() as db:
        await set_bypass_rls(db)
        return (await db.execute(text("SELECT * FROM meeting_sync_state WHERE id=1"))).one()


async def stint_rows(**where):
    async with db_session() as db:
        await set_bypass_rls(db)
        return (await db.execute(text("SELECT * FROM meeting_stints ORDER BY joined_at"))).all()


async def seed_stint(org, user, start, end, *, confirmed_until=None):
    """A stint at a controlled time, as the sync would have stored it."""
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(text("INSERT INTO meeting_stints (stint_id, org_id, user_id, call_id, joined_at, left_at, source_updated_at) "
                              "VALUES (:i,:o,:u,:c,:s,:e,now())"),
                         {"i": str(uuid.uuid4()), "o": org, "u": user, "c": str(uuid.uuid4()), "s": start, "e": end})
        if confirmed_until is not None:
            await db.execute(text("UPDATE meeting_sync_state SET last_ok_at=:t WHERE id=1"), {"t": confirmed_until})
        await db.commit()


def wire(state_, a, b, **kw):
    out = {"id": str(uuid.uuid4()), "state": state_, "source": "cursor_primary", "startedAt": iso(a), "endedAt": iso(b),
           "confidence": 90, "evidence": ["key"]}
    out.update(kw)
    return out


def span(state_, a, b, **kw):
    """A long stretch as the client would really send it: intervals of at most an hour."""
    out, t = [], a
    while t < b:
        out.append(wire(state_, t, min(t + H, b), **kw))
        t += H
    return out


def batch(ivs, device=None):
    return {"deviceId": device or str(uuid.uuid4()), "batchId": str(uuid.uuid4()),
            "clientNow": iso(datetime.now(timezone.utc)), "platform": "web", "intervals": ivs}


def yday():
    d = datetime.now(timezone.utc).date() - timedelta(days=1)
    return d, datetime(d.year, d.month, d.day, tzinfo=timezone.utc)


async def day_summary(client, day):
    r = await client.get(f"/telemetry/members/me/summary?from={day}&to={day}")
    assert r.status_code == 200, r.text
    return r.json()


@pytest.fixture
def who():
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    as_user(org, user)
    return org, user


# ── the pull ──────────────────────────────────────────────────────────────────
async def test_the_real_feed_is_pulled_attributed_to_the_participants_org_and_replays_cleanly(client, feed):
    await reset_sync_state()
    assert await sync_meeting_stints() == 3
    rows = await stint_rows()
    assert len(rows) == 3
    alice, bob = FIXTURE["users"]["alice"], FIXTURE["users"]["bob"]
    mine = [r for r in rows if str(r.user_id) == alice]
    assert len(mine) == 2 and sorted(r.left_at is None for r in mine) == [False, True]  # a rejoin is two stints
    guest = next(r for r in rows if str(r.user_id) == bob)
    assert str(guest.org_id) == FIXTURE["orgs"]["guest"]  # the GUEST's own org, not the host's
    st = await state()
    assert st.last_ok_at is not None and st.last_error is None and st.stints_total >= 3  # >=: the app's own roller may also have pulled
    assert feed.requests[0]["token"] == TOKEN  # the per-callee secret travels as X-Internal-Token

    await sync_meeting_stints()  # the same page again
    assert len(await stint_rows()) == 3  # idempotent: nothing duplicated


async def test_a_stint_that_closes_is_updated_and_an_older_revision_never_overwrites_a_newer(client, feed):
    await reset_sync_state()
    await sync_meeting_stints()
    alice = FIXTURE["users"]["alice"]
    open_ = next(s for s in feed.page["stints"] if s["userId"] == alice and s["leftAt"] is None)
    later = (datetime.fromisoformat(open_["updatedAt"].replace("Z", "+00:00")) + 5 * M)
    closed = {**open_, "leftAt": iso(later), "updatedAt": iso(later)}
    feed.page["stints"] = [closed]
    await sync_meeting_stints()
    now_closed = next(r for r in await stint_rows() if str(r.stint_id) == open_["id"])
    assert now_closed.left_at is not None
    # a stale replay of the OPEN revision (older updatedAt) must not reopen it
    feed.page["stints"] = [open_]
    await sync_meeting_stints()
    assert next(r for r in await stint_rows() if str(r.stint_id) == open_["id"]).left_at is not None


async def test_sync_failures_are_recorded_never_raised_and_never_advance_the_cursor(client, feed, monkeypatch):
    await reset_sync_state()
    feed.status = 503
    assert await sync_meeting_stints() is None
    st = await state()
    assert "503" in st.last_error and st.last_ok_at is None and st.after_updated_at == datetime(1970, 1, 1, tzinfo=timezone.utc)
    monkeypatch.setattr(settings, "messaging_internal_token", "")
    assert await sync_meeting_stints() is None
    assert "MESSAGING_INTERNAL_TOKEN" in (await state()).last_error
    monkeypatch.setattr(settings, "messaging_internal_token", "wrong-token")
    feed.status = 200
    assert await sync_meeting_stints() is None  # 401 from the feed
    assert "401" in (await state()).last_error
    monkeypatch.setattr(settings, "messaging_internal_base", "http://127.0.0.1:1")
    monkeypatch.setattr(settings, "messaging_internal_token", TOKEN)
    assert await sync_meeting_stints() is None  # nothing listening
    assert "unreachable" in (await state()).last_error
    assert await stint_rows() == []


# ── client authority over MEETING is gone ─────────────────────────────────────
async def test_a_client_cannot_claim_meeting_time_but_loses_only_that_interval(client, who):
    org, user = who
    day, midnight = yday()
    await reset_sync_state()
    batch_ = batch([
        wire("MEETING", midnight + 9 * H, midnight + 10 * H, evidence=["meeting"], confidence=80),
        wire("ACTIVE", midnight + 11 * H, midnight + 11 * H + 30 * M, evidence=["key", "meeting"]),
    ])
    ack = (await client.post("/telemetry/intervals", json=batch_)).json()
    assert ack["accepted"] == 1 and [r["reason"] for r in ack["rejected"]] == ["meeting_server_authoritative"]
    async with db_session() as db:
        await set_bypass_rls(db)
        ev = (await db.execute(text("SELECT evidence FROM activity_intervals WHERE user_id=:u"), {"u": user})).scalars().all()
    assert ev == [["key"]]  # the stray `meeting` token was stripped, not stored
    await rollup_day(day)
    s = await day_summary(client, day)
    assert s["totalMeetingMs"] == 0 and s["totalActiveMs"] == 30 * 60_000


# ── reconciliation with cursor activity ───────────────────────────────────────
async def test_meeting_time_comes_only_from_the_stint_and_sitting_through_a_call_is_not_idleness(client, who):
    org, user = who
    day, midnight = yday()
    await reset_sync_state()
    await client.post("/telemetry/intervals", json=batch(span("IDLE", midnight + 9 * H, midnight + 11 * H, evidence=["os_idle"])))
    await seed_stint(org, user, midnight + 9 * H + 30 * M, midnight + 10 * H + 30 * M, confirmed_until=midnight + 20 * H)
    await rollup_day(day)
    s = await day_summary(client, day)
    assert s["totalMeetingMs"] == 60 * 60_000                 # exactly the stint
    assert s["totalIdleMs"] == 60 * 60_000                    # the other hour of the IDLE interval
    assert s["totalActiveMs"] == 0
    assert {x["source"] for x in s["sourceBreakdown"]} == {"cursor_primary", "server_meeting"}


async def test_typing_during_a_call_is_active_and_in_a_meeting_once_not_twice(client, who):
    org, user = who
    day, midnight = yday()
    await reset_sync_state()
    await client.post("/telemetry/intervals", json=batch([wire("ACTIVE", midnight + 9 * H, midnight + 9 * H + 30 * M)]))
    await seed_stint(org, user, midnight + 9 * H, midnight + 10 * H, confirmed_until=midnight + 20 * H)
    await seed_stint(org, user, midnight + 9 * H + 15 * M, midnight + 9 * H + 45 * M)  # an overlapping duplicate (second device / replay)
    await rollup_day(day)
    s = await day_summary(client, day)
    assert s["totalActiveMs"] == 30 * 60_000                  # typed 30 min, counted once
    assert s["totalMeetingMs"] == 60 * 60_000                 # the 60-min call, overlapping stints unioned, counted once
    assert s["totalIdleMs"] == 0
    # nothing counted twice: observed time is the union, here exactly the call
    assert sum(x["activeMs"] + x["idleMs"] + x["awayMs"] + x["meetingRestMs"] for x in s["sourceBreakdown"]) == 60 * 60_000


async def test_a_reconnect_gap_is_not_meeting_time(client, who):
    org, user = who
    day, midnight = yday()
    await reset_sync_state()
    await client.post("/telemetry/intervals", json=batch(span("IDLE", midnight + 9 * H, midnight + 11 * H)))
    await seed_stint(org, user, midnight + 9 * H, midnight + 9 * H + 20 * M, confirmed_until=midnight + 20 * H)
    await seed_stint(org, user, midnight + 9 * H + 45 * M, midnight + 10 * H + 30 * M)  # back after a 25-minute gap
    await rollup_day(day)
    s = await day_summary(client, day)
    assert s["totalMeetingMs"] == (20 + 45) * 60_000          # two stints; the gap is excluded
    assert s["totalIdleMs"] == 120 * 60_000 - (20 + 45) * 60_000


async def test_participants_get_their_own_time_and_never_each_others(client):
    org = str(uuid.uuid4())
    a, b = str(uuid.uuid4()), str(uuid.uuid4())
    day, midnight = yday()
    await reset_sync_state()
    for u in (a, b):
        as_user(org, u)
        await client.post("/telemetry/intervals", json=batch(span("IDLE", midnight + 9 * H, midnight + 12 * H)))
    await seed_stint(org, a, midnight + 9 * H, midnight + 10 * H, confirmed_until=midnight + 20 * H)
    await seed_stint(org, b, midnight + 9 * H + 30 * M, midnight + 11 * H)
    await rollup_day(day)
    as_user(org, a)
    assert (await day_summary(client, day))["totalMeetingMs"] == 60 * 60_000
    as_user(org, b)
    assert (await day_summary(client, day))["totalMeetingMs"] == 90 * 60_000


async def test_an_open_stint_is_counted_only_to_the_last_confirmed_sync_and_never_past_the_cap(client, who):
    org, user = who
    day, midnight = yday()
    await reset_sync_state()
    await client.post("/telemetry/intervals", json=batch(span("IDLE", midnight + 8 * H, midnight + 23 * H + 30 * M)))
    await seed_stint(org, user, midnight + 9 * H, None, confirmed_until=midnight + 9 * H + 20 * M)
    await rollup_day(day)
    assert (await day_summary(client, day))["totalMeetingMs"] == 20 * 60_000   # we only KNOW they were in it for 20 min
    # a sync that stopped confirming for a day cannot stretch a meeting without end past the cap
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(text("UPDATE meeting_sync_state SET last_ok_at=:t WHERE id=1"), {"t": midnight + 23 * H})
        await db.commit()
    await rollup_day(day)
    assert (await day_summary(client, day))["totalMeetingMs"] == settings.meeting_stint_max_hours * 3_600_000
    # no confirmation ever: an open stint contributes nothing
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(text("UPDATE meeting_sync_state SET last_ok_at=NULL WHERE id=1"))
        await db.commit()
    await rollup_day(day)
    assert (await day_summary(client, day))["totalMeetingMs"] == 0


async def test_a_meeting_alone_never_turns_a_legacy_day_into_a_reconciled_one(client, who):
    org, user = who
    day, midnight = yday()
    await reset_sync_state()
    async with db_session() as db:
        await set_bypass_rls(db)
        await db.execute(text("INSERT INTO activity_daily (org_id,user_id,day,active_ms,idle_ms,online_ms,sessions_count) VALUES (:o,:u,:d,5000,1000,9000,2)"),
                         {"o": org, "u": user, "d": day})
        await db.commit()
    await seed_stint(org, user, midnight + 9 * H, midnight + 10 * H, confirmed_until=midnight + 20 * H)
    await rollup_day(day)
    s = await day_summary(client, day)
    assert s["days"][0]["measurement"] == "legacy" and s["totalActiveMs"] == 5000  # untouched


# ── cross-tenant ──────────────────────────────────────────────────────────────
async def test_one_organisations_stints_are_invisible_to_another_and_never_attributed_across(client):
    org_a, org_b = str(uuid.uuid4()), str(uuid.uuid4())
    ua, ub = str(uuid.uuid4()), str(uuid.uuid4())
    day, midnight = yday()
    await reset_sync_state()
    as_user(org_b, ub)
    await client.post("/telemetry/intervals", json=batch(span("IDLE", midnight + 9 * H, midnight + 12 * H)))
    # a stint for user ub but recorded under org A (a mismatched/hostile row) must not apply to org B's record
    await seed_stint(org_a, ub, midnight + 9 * H, midnight + 11 * H, confirmed_until=midnight + 20 * H)
    await seed_stint(org_a, ua, midnight + 9 * H, midnight + 10 * H)
    await rollup_day(day)
    assert (await day_summary(client, day))["totalMeetingMs"] == 0
    async with db_session() as db:
        await set_org_context(db, org_b)
        assert (await db.execute(text("SELECT count(*) FROM meeting_stints"))).scalar() == 0   # forced RLS
        await set_org_context(db, org_a)
        assert (await db.execute(text("SELECT count(*) FROM meeting_stints"))).scalar() == 2
