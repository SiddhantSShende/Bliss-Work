"""Organisation-setting changes reported by telemetry-svc reach the hash-chained audit log.

Turning measurement of people's activity on or off, or changing the idle threshold, is an administrative act.
telemetry-svc reports each one to POST /internal/audit/org-setting-events; it must land in the real
`audit_log` exactly once however often it is delivered, only for an actor who really is an admin of that org
right now, and without breaking the chain.

Against a REAL Postgres at the RLS-scoped role. Marked `integration`.
"""
from __future__ import annotations

import uuid

import httpx
import pytest
from fastapi import FastAPI
from pydantic import ValidationError
from sqlalchemy import text

from app import service
# Imported first on purpose (see test_file_audit_events.py): avoids an import cycle that exists independently.
from app.routes import mfa_service  # noqa: F401  isort: skip
from app.routes import internal_setting_audit as route
from app.routes import members as members_routes
from app.security.auth_dep import Principal

pytestmark = pytest.mark.integration

TOKEN = "t" * 32


async def _seed(sa_engine, *, admins: int = 1, members: int = 1) -> tuple[str, list[str], list[str]]:
    org = str(uuid.uuid4())
    adm = [str(uuid.uuid4()) for _ in range(admins)]
    mem = [str(uuid.uuid4()) for _ in range(members)]
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("INSERT INTO orgs (id, name, slug) VALUES (:id, 'S Co', :s)"), {"id": org, "s": f"s-{org}"})
        for uid, role in [(u, "org_admin") for u in adm] + [(u, "member") for u in mem]:
            await conn.execute(text("INSERT INTO users (id, org_id, username, password_hash) VALUES (:id,:o,:u,'x')"),
                               {"id": uid, "o": org, "u": f"u-{uid[:8]}"})
            await conn.execute(text("INSERT INTO user_roles (user_id, role_id, org_id) SELECT :u, id, :o FROM roles WHERE name = :r"),
                               {"u": uid, "r": role, "o": org})
    return org, adm, mem


def _ev(actor: str, **kw) -> route.OrgSettingEvent:
    f = {"eventId": uuid.uuid4(), "actorId": actor, "setting": "activity.tracking_enabled", "previous": True, "new": False,
         "requestId": "req-9", "ip": "203.0.113.7", "userAgent": "Mozilla/5.0 (Test)"}
    f.update(kw)
    return route.OrgSettingEvent(**f)


async def _record(sa_engine, org, events):
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        return await route.record_setting_events_tx(conn, org, events)


async def _trail(monkeypatch, sa_engine, org, admin, action=None):
    monkeypatch.setattr(members_routes, "engine", sa_engine)
    p = Principal(user_id=admin, org_id=org, roles=["org_admin"], username="a")
    return (await members_routes.list_audit(before=None, limit=50, action=action, targetId=org, principal=p)).entries


async def test_turning_tracking_off_is_recorded_with_actor_org_and_what_changed(monkeypatch, sa_engine):
    org, [admin], _ = await _seed(sa_engine)
    ev = _ev(admin)
    assert await _record(sa_engine, org, [ev]) == route.OrgSettingResult(written=1, duplicates=0, rejected=0)
    [entry] = await _trail(monkeypatch, sa_engine, org, admin)
    assert (entry.action, entry.actorId, entry.target) == ("org.activity_tracking_changed", admin, org)
    assert entry.meta == {"setting": "activity.tracking_enabled", "previous": True, "new": False, "eventId": str(ev.eventId),
                          "reportedBy": "telemetry-svc", "requestId": "req-9", "ip": "203.0.113.7", "userAgent": "Mozilla/5.0 (Test)"}
    assert entry.at                                      # the timestamp is the log's own, not the caller's


async def test_an_idle_threshold_change_is_recorded_under_its_own_action(monkeypatch, sa_engine):
    org, [admin], _ = await _seed(sa_engine)
    await _record(sa_engine, org, [_ev(admin, setting="activity.idle_threshold_seconds", previous=300, new=900)])
    [entry] = await _trail(monkeypatch, sa_engine, org, admin)
    assert entry.action == "org.activity_idle_threshold_changed"
    assert (entry.meta["previous"], entry.meta["new"]) == (300, 900)


async def test_redelivery_of_the_same_event_writes_once(sa_engine):
    org, [admin], _ = await _seed(sa_engine)
    ev = _ev(admin)
    assert (await _record(sa_engine, org, [ev])).written == 1
    again = await _record(sa_engine, org, [ev])
    assert (again.written, again.duplicates) == (0, 1)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        n = (await conn.execute(text("SELECT count(*) FROM audit_log WHERE org_id=:o AND action LIKE 'org.activity_%'"), {"o": org})).scalar()
    assert n == 1


async def test_a_non_admin_member_cannot_have_a_change_recorded_as_legitimate(sa_engine):
    org, [admin], [member] = await _seed(sa_engine)
    r = await _record(sa_engine, org, [_ev(member)])
    assert (r.written, r.rejected) == (0, 1)


async def test_an_admin_whose_role_was_just_revoked_is_refused(sa_engine):
    org, [admin], _ = await _seed(sa_engine)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        await conn.execute(text("DELETE FROM user_roles WHERE user_id = :u"), {"u": admin})
    assert (await _record(sa_engine, org, [_ev(admin)])).rejected == 1   # a JWT that has not expired yet is not enough


async def test_an_actor_from_another_organisation_is_refused(sa_engine):
    org_a, [admin_a], _ = await _seed(sa_engine)
    org_b, [admin_b], _ = await _seed(sa_engine)
    r = await _record(sa_engine, org_a, [_ev(admin_b)])               # a real admin — of a different org
    assert (r.written, r.rejected) == (0, 1)


async def test_the_chain_still_verifies_with_setting_events_among_other_rows(sa_engine):
    org, [admin], _ = await _seed(sa_engine)
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        await service.write_audit(conn, org_id=org, actor_id=admin, action="auth.login", target=admin)
    await _record(sa_engine, org, [_ev(admin), _ev(admin, setting="activity.idle_threshold_seconds", previous=300, new=600)])
    async with sa_engine.begin() as conn:
        await service.set_org_guc(conn, org)
        assert await service.verify_audit_chain(conn, org) == {"ok": True, "count": 3, "broken_at": None, "reason": None}


def test_the_wire_contract_is_closed():
    base = {"eventId": str(uuid.uuid4()), "actorId": str(uuid.uuid4()), "setting": "activity.tracking_enabled", "previous": True, "new": False}
    route.OrgSettingEvent(**base)
    for bad in ({"setting": "something.else"}, {"previous": "yes"}, {"extra": 1}, {"new": 1.5}, {"ip": "x" * 65}):
        with pytest.raises(ValidationError):
            route.OrgSettingEvent(**{**base, **bad})
    with pytest.raises(ValidationError):
        route.OrgSettingBatch(orgId=uuid.uuid4(), events=[])
    with pytest.raises(ValidationError):
        route.OrgSettingBatch(orgId=uuid.uuid4(), events=[route.OrgSettingEvent(**base)] * 11)


async def test_only_the_internal_secret_gets_in(monkeypatch, sa_engine):
    monkeypatch.setattr(route, "_INTERNAL_TOKEN", TOKEN)
    app = FastAPI()
    app.include_router(route.router)
    body = {"orgId": str(uuid.uuid4()), "events": [{"eventId": str(uuid.uuid4()), "actorId": str(uuid.uuid4()),
            "setting": "activity.tracking_enabled", "previous": True, "new": False}]}
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
        assert (await c.post("/internal/audit/org-setting-events", json=body)).status_code == 401
        assert (await c.post("/internal/audit/org-setting-events", json=body, headers={"X-Internal-Token": "wrong"})).status_code == 401
        # an unauthenticated caller learns nothing about the schema from a 422
        assert (await c.post("/internal/audit/org-setting-events", json={"bad": 1})).status_code == 401
    monkeypatch.setattr(route, "_INTERNAL_TOKEN", "")                  # unconfigured: fail closed
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
        assert (await c.post("/internal/audit/org-setting-events", json=body, headers={"X-Internal-Token": ""})).status_code == 401
