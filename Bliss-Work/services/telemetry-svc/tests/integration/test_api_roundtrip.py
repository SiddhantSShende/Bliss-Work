"""Beacon in, timeline out — through the real ASGI app against a real Postgres.

Marked `integration` because it needs a database: the behaviours it pins are
exactly the ones a mock cannot reproduce — RLS scoping, partition routing, the
session upsert, and the `resolve_subject` gate that is the whole transparency
model.

JWT verification is stubbed via FastAPI's dependency_overrides (the alternative
is standing up auth-svc and a JWKS endpoint to test something that is not the
subject of these tests). Everything downstream of the principal is real.

    TELEMETRY_DATABASE_URL=postgresql://telemetry_user:pw@host/telemetrydb \\
        python -m pytest tests/integration -q
"""
from __future__ import annotations

import os
import uuid
from datetime import datetime, timedelta, timezone

import pytest
from sqlalchemy import text

# ONE event loop for the whole module, and the app's lifespan entered exactly
# once inside it. The SQLAlchemy engine and its connection pool are module-level
# singletons bound to the loop that created them, so a per-test loop leaves the
# previous test's pooled connections orphaned — which surfaces as
# "Event loop is closed" during teardown rather than as anything to do with the
# behaviour under test.
pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

if not os.getenv("TELEMETRY_DATABASE_URL"):
    pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)

httpx = pytest.importorskip("httpx")
pytest_asyncio = pytest.importorskip("pytest_asyncio")

from app.auth import Principal, require_principal  # noqa: E402
from app.main import app  # noqa: E402

ORG = str(uuid.uuid4())
ALICE = str(uuid.uuid4())
BOB = str(uuid.uuid4())


def as_user(user_id: str, *roles: str):
    """Stub JWT verification. Everything downstream of the principal is real —
    standing up auth-svc and a JWKS endpoint would test something these tests
    are not about."""
    app.dependency_overrides[require_principal] = lambda: Principal(
        user_id=user_id, org_id=ORG, roles=list(roles), username="u"
    )


@pytest_asyncio.fixture(loop_scope="module", scope="module")
async def client():
    async with app.router.lifespan_context(app):
        transport = httpx.ASGITransport(app=app)
        async with httpx.AsyncClient(transport=transport, base_url="http://t") as c:
            yield c
    app.dependency_overrides.clear()


async def test_beacon_opens_a_session_and_records_activity(client):
    as_user(ALICE, "member")
    r = await client.post("/telemetry/beacon", json={
        "source": "web", "activeMs": 60000, "idleMs": 0,
        "events": [
            {"action": "route.enter", "category": "navigation", "surface": "tasks"},
            {"action": "route.dwell", "category": "navigation", "surface": "tasks",
             "durationMs": 45000},
        ],
    })
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["accepted"] == 2
    session_id = body["sessionId"]
    assert session_id

    # A second beat must extend the SAME session, not open another.
    r2 = await client.post("/telemetry/beacon", json={
        "sessionId": session_id, "source": "web", "activeMs": 60000, "events": [],
    })
    assert r2.json()["sessionId"] == session_id

    sessions = (await client.get(f"/telemetry/members/{ALICE}/sessions")).json()["sessions"]
    assert len(sessions) == 1
    assert sessions[0]["activeMs"] == 120000
    assert sessions[0]["endedAt"] is None


async def test_a_member_reads_their_own_timeline_via_me(client):
    as_user(ALICE, "member")
    await client.post("/telemetry/beacon", json={
        "source": "web", "events": [{"action": "route.enter", "surface": "chats"}],
    })
    r = await client.get("/telemetry/members/me/timeline")
    assert r.status_code == 200
    assert any(e["surface"] == "chats" for e in r.json()["entries"])


async def test_a_member_cannot_read_someone_elses_timeline(client):
    as_user(ALICE, "member")
    r = await client.get(f"/telemetry/members/{BOB}/timeline")
    assert r.status_code == 403


async def test_an_admin_can_read_anyone(client):
    as_user(BOB, "member")
    await client.post("/telemetry/beacon", json={
        "source": "web", "events": [{"action": "route.enter", "surface": "tasks"}],
    })
    as_user(ALICE, "org_admin")
    r = await client.get(f"/telemetry/members/{BOB}/timeline")
    assert r.status_code == 200
    assert r.json()["entries"]


async def test_the_roster_is_admin_only(client):
    as_user(ALICE, "member")
    assert (await client.get("/telemetry/members")).status_code == 403
    as_user(ALICE, "org_admin")
    assert (await client.get("/telemetry/members")).status_code == 200


async def test_a_client_cannot_forge_a_verified_row(client):
    # `source` is taken from the payload's declared client type and `category`
    # is clamped to the client-allowed set — a client claiming category "auth"
    # would be asserting a sign-in that never happened.
    as_user(ALICE, "member")
    await client.post("/telemetry/beacon", json={
        "source": "web",
        "events": [{"action": "login", "category": "auth"}],
    })
    entries = (await client.get("/telemetry/members/me/timeline")).json()["entries"]
    forged = [e for e in entries if e["action"] == "login"]
    assert forged, "the row should still be recorded"
    assert forged[0]["source"] == "web", "never 'server'"
    assert forged[0]["category"] == "navigation", "'auth' must be rejected"


async def test_ending_a_session_closes_it_precisely(client):
    as_user(ALICE, "member")
    started = (await client.post("/telemetry/beacon", json={
        "source": "web", "activeMs": 1000, "events": [],
    })).json()["sessionId"]
    await client.post("/telemetry/beacon", json={
        "sessionId": started, "source": "web", "ended": True, "events": [],
    })
    sessions = (await client.get("/telemetry/members/me/sessions")).json()["sessions"]
    closed = [s for s in sessions if s["id"] == started]
    assert closed and closed[0]["endedAt"] is not None
    assert closed[0]["endReason"] == "disconnect"


async def test_oversized_batches_are_rejected_not_truncated(client):
    as_user(ALICE, "member")
    r = await client.post("/telemetry/beacon", json={
        "source": "web",
        "events": [{"action": "x"} for _ in range(101)],
    })
    assert r.status_code == 422


async def test_summary_reports_todays_partial_before_any_rollup(client):
    # The nightly rollup runs at 01:30 for the PREVIOUS day, so today never has
    # one. A dashboard that showed nothing until tomorrow would be useless on the
    # day anyone actually looks at it.
    as_user(ALICE, "member")
    await client.post("/telemetry/beacon", json={
        "source": "web", "activeMs": 90000, "events": [],
    })
    s = (await client.get("/telemetry/members/me/summary")).json()
    assert s["totalActiveMs"] >= 90000
    assert s["days"]


async def test_beacon_replay_with_missing_timestamp_dedupes_independently_of_time(client):
    as_user(ALICE, "member")
    event_id = str(uuid.uuid4())
    batch = {
        "events": [{
            "action": "app.focus",
            "category": "app",
            "targetId": "Missing Timestamp Replay",
            "clientEventId": event_id,
        }]
    }
    first = await client.post("/telemetry/beacon", json=batch)
    replay = await client.post("/telemetry/beacon", json=batch)
    assert first.status_code == replay.status_code == 200
    assert first.json()["accepted"] == 1
    assert replay.json()["accepted"] == 0


async def test_concurrent_beacon_replay_claims_event_once(client):
    import asyncio

    as_user(ALICE, "member")
    event_id = str(uuid.uuid4())
    batch = {
        "events": [{
            "action": "app.focus",
            "category": "app",
            "targetId": "Concurrent Beacon Replay",
            "clientEventId": event_id,
        }]
    }
    responses = await asyncio.gather(
        client.post("/telemetry/beacon", json=batch),
        client.post("/telemetry/beacon", json=batch),
    )
    assert all(response.status_code == 200 for response in responses)
    assert sum(response.json()["accepted"] for response in responses) == 1

    entries = (await client.get("/telemetry/members/me/timeline")).json()["entries"]
    assert sum(entry["targetId"] == "Concurrent Beacon Replay" for entry in entries) == 1


async def test_session_touch_caps_duration_to_elapsed_since_last_seen(client):
    import asyncio

    as_user(ALICE, "member")
    created = await client.post(
        "/telemetry/beacon",
        json={"source": "web", "activeMs": 0, "idleMs": 0, "events": []},
    )
    session_id = created.json()["sessionId"]
    before = (await client.get("/telemetry/members/me/sessions")).json()["sessions"][0]
    await asyncio.sleep(0.05)

    updated = await client.post(
        "/telemetry/beacon",
        json={
            "sessionId": session_id,
            "source": "web",
            "activeMs": 86_400_000,
            "idleMs": 86_400_000,
            "events": [],
        },
    )
    assert updated.status_code == 200
    after = (await client.get("/telemetry/members/me/sessions")).json()["sessions"][0]
    elapsed_ms = int(
        (
            datetime.fromisoformat(after["lastSeenAt"].replace("Z", "+00:00"))
            - datetime.fromisoformat(before["lastSeenAt"].replace("Z", "+00:00"))
        ).total_seconds()
        * 1000
    )
    assert after["activeMs"] + after["idleMs"] <= elapsed_ms


async def test_malformed_session_id_and_cursors_are_rejected(client):
    as_user(ALICE, "member")
    malformed_session = await client.post(
        "/telemetry/beacon", json={"sessionId": "not-a-uuid", "events": []}
    )
    assert malformed_session.status_code == 422

    for path in (
        "/telemetry/members/me/timeline?cursor=",
        "/telemetry/members/me/timeline?cursor=not-valid",
        "/telemetry/members/me/sessions?cursor=not-valid",
    ):
        response = await client.get(path)
        assert response.status_code == 400


async def test_live_bucket_includes_and_clips_session_crossing_day_start(client, monkeypatch):
    from app.db import session, set_org_context
    from app.routes import analytics

    as_user(ALICE, "org_admin")
    monkeypatch.setattr(analytics.settings, "rollup_timezone", "UTC")
    today = datetime.now(timezone.utc).date()
    start, _end = analytics._day_bounds(today)
    session_start = start - timedelta(hours=1)
    session_end = start + timedelta(hours=1)
    session_id = str(uuid.uuid4())
    async with session() as db:
        await set_org_context(db, ORG)
        await db.execute(
            text(
                """
                INSERT INTO user_sessions
                    (id, org_id, user_id, source, started_at, last_seen_at, ended_at,
                     active_ms, idle_ms)
                VALUES (:id, :org, :uid, 'web', :started, :ended, :ended, 3600000, 0)
                """
            ),
            {
                "id": session_id,
                "org": ORG,
                "uid": ALICE,
                "started": session_start,
                "ended": session_end,
            },
        )
        await db.commit()
        await set_org_context(db, ORG)
        live = await analytics._today_live(db, ORG, ALICE, today)

    assert live is not None
    assert live.sessions == 1
    assert live.onlineMs == 3_600_000
    assert live.activeMs == 1_800_000
