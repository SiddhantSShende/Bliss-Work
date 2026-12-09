"""Desktop OTA remote configuration — real Postgres (migrations + RLS) and the real ASGI app.

The database role used by the app under test is ``rls_test`` (a non-superuser), so the RLS policy on
feature_config_revisions is genuinely exercised, exactly as it is under the service's least-privilege role in
production. Nothing here touches any shared or production database: ``pg_dsn`` is a throwaway.
"""
from __future__ import annotations

import asyncio
import uuid

import asyncpg
import httpx
import pytest
import pytest_asyncio
from sqlalchemy import text
from sqlalchemy.exc import OperationalError

from conftest import MIGRATIONS, _stub_admin_jwks_fetch, admin_auth_header, admin_client

pytestmark = pytest.mark.asyncio

ADMIN = "/admin/v1/feature-control"
ORG_A = str(uuid.uuid4())
ORG_B = str(uuid.uuid4())


def _user_token(org_id: str, roles: list[str] | None = None) -> str:
    from app.security.keys import mint_access_token

    token, _ = mint_access_token(
        user_id=str(uuid.uuid4()), org_id=org_id, roles=roles or ["member"], username="someone", ttl_seconds=3600
    )
    return token


@pytest_asyncio.fixture
async def world(pg_dsn, sa_engine, monkeypatch):
    """Two organisations, a clean revision table, the app's engine pointed at the RLS-scoped test engine."""
    conn = await asyncpg.connect(pg_dsn)
    try:
        await conn.execute("SET session_replication_role = replica")
        await conn.execute("DELETE FROM feature_config_revisions")
        await conn.execute("SET session_replication_role = DEFAULT")
        await conn.execute("SELECT set_config('app.bypass_rls', 'on', false)")
        for oid, slug in ((ORG_A, "ota-a"), (ORG_B, "ota-b")):
            await conn.execute(
                "INSERT INTO orgs (id, name, slug) VALUES ($1, $2, $3) ON CONFLICT (id) DO NOTHING", uuid.UUID(oid), slug, slug
            )
    finally:
        await conn.close()
    import app.admin.routes as admin_routes
    from app.feature_control import client_routes

    monkeypatch.setattr(admin_routes, "engine", sa_engine)
    monkeypatch.setattr(client_routes, "engine", sa_engine)
    _stub_admin_jwks_fetch(monkeypatch)
    from conftest import _mint_admin_token

    class W:
        engine = sa_engine
        dsn = pg_dsn
        admin = {"Authorization": f"Bearer {_mint_admin_token(['super_admin'])}"}
        org_admin = {"Authorization": f"Bearer {_mint_admin_token(['org_admin'])}"}
        user_a = {"Authorization": f"Bearer {_user_token(ORG_A)}"}
        user_a_admin = {"Authorization": f"Bearer {_user_token(ORG_A, ['org_admin'])}"}
        user_b = {"Authorization": f"Bearer {_user_token(ORG_B)}"}

    return W


async def _publish(c, w, scope, doc, base, *, org=None, confirm=False, reason="test"):
    body = {"scope": scope, "document": doc, "baseVersion": base, "reason": reason, "confirmHighImpact": confirm}
    if org:
        body["orgId"] = org
    return await c.post(f"{ADMIN}/publish", json=body, headers=w.admin)


async def _client_cfg(c, headers, **params):
    return await c.get("/config/client", params={"platform": "desktop", **params}, headers=headers)


# ── migration ────────────────────────────────────────────────────────────────


async def test_migration_0044_is_idempotent_and_rolls_back_cleanly(pg_dsn):
    sql = (MIGRATIONS / "0044_desktop_feature_control.sql").read_text()
    conn = await asyncpg.connect(pg_dsn)
    try:
        # The fixture applies migrations without the runner's ledger; the rollback script clears a ledger row, so
        # provide the same table the real runner (app/db.py run_migrations) creates.
        await conn.execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (filename text PRIMARY KEY, checksum text NOT NULL, "
            "applied_at timestamptz NOT NULL DEFAULT now())"
        )
        await conn.execute(sql)  # second application on top of the fixture's first
        await conn.execute(sql)
        down = (MIGRATIONS.parent / "rollback" / "0044_desktop_feature_control_down.sql").read_text()
        await conn.execute(down)
        assert await conn.fetchval("SELECT to_regclass('feature_config_revisions')") is None
        await conn.execute(sql)  # and it re-applies after a rollback
        assert await conn.fetchval("SELECT to_regclass('feature_config_revisions')") is not None
    finally:
        await conn.close()


# ── authentication / authorization ───────────────────────────────────────────

ADMIN_READS = ["/catalogue", "/config?scope=global", "/history?scope=global", "/overrides", f"/effective?orgId={ORG_A}"]
ADMIN_WRITES = ["/preview", "/publish", "/kill-switch", "/rollback"]


@pytest.mark.parametrize("path", ADMIN_READS)
async def test_admin_reads_require_a_token(world, path):
    async with admin_client() as c:
        assert (await c.get(ADMIN + path)).status_code == 401


@pytest.mark.parametrize("path", ADMIN_READS)
async def test_admin_reads_refuse_org_users_even_org_admins(world, path):
    async with admin_client() as c:
        for h in (world.user_a, world.user_a_admin, world.org_admin):
            r = await c.get(ADMIN + path, headers=h)
            assert r.status_code == 403, (path, r.text)


@pytest.mark.parametrize("path", ADMIN_WRITES)
async def test_admin_writes_require_super_admin(world, path):
    async with admin_client() as c:
        assert (await c.post(ADMIN + path, json={})).status_code == 401  # auth wins over body validation
        for h in (world.user_a, world.user_a_admin, world.org_admin):
            r = await c.post(ADMIN + path, json={"scope": "global", "document": {"schemaVersion": 1}}, headers=h)
            assert r.status_code == 403, (path, r.text)


async def test_org_admin_cannot_write_their_own_org_override(world):
    async with admin_client() as c:
        r = await c.post(
            f"{ADMIN}/publish",
            json={"scope": "organization", "orgId": ORG_A, "document": {"schemaVersion": 1, "killSwitches": ["module.mail"]},
                  "baseVersion": 0, "reason": "x", "confirmHighImpact": True},
            headers=world.user_a_admin,
        )
        assert r.status_code == 403
        cfg = await _client_cfg(c, world.user_a)
        assert cfg.json()["features"]["module.mail"] is True


async def test_client_config_requires_a_token_and_refuses_the_operator_credential(world):
    async with admin_client() as c:
        assert (await c.get("/config/client")).status_code == 401
        assert (await c.get("/config/client", headers={"Authorization": "Bearer nope"})).status_code == 401
        assert (await _client_cfg(c, world.admin)).status_code == 403


# ── end to end: publish -> served -> kill -> rollback -> isolation ───────────


async def test_full_remote_change_flow_without_any_client_rebuild(world):
    async with admin_client() as c:
        # Nothing configured: defaults, version 0.
        r = await _client_cfg(c, world.user_a, version="0.3.27")
        assert r.status_code == 200, r.text
        base = r.json()
        # Nothing configured = catalogue defaults. Everything is on EXCEPT the deliberately deferred External Mail V2
        # feature (default OFF, docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md); a second off-by-default feature
        # appearing here would be a new, unreviewed deferral, so the set is pinned.
        from app.feature_control.catalogue import FEATURES

        deferred = {f.id for f in FEATURES if not f.default}
        assert deferred == {"feature.mail.external"}
        assert base["configVersion"] == 0
        assert all(v is False for k, v in base["features"].items() if k in deferred)
        assert all(v is True for k, v in base["features"].items() if k not in deferred)
        assert base["version"]["state"] == "ok"
        etag0 = r.headers["etag"]
        assert base["etag"] == etag0  # the body carries the validator the client sends back

        # Operator disables a sub-feature globally (ordinary change, no confirmation needed).
        p = await _publish(c, world, "global", {"schemaVersion": 1, "features": {"feature.tasks.export": {"enabled": False}}}, 0)
        assert p.status_code == 200, p.text
        assert p.json()["version"] == 1 and p.json()["auditId"]

        r = await _client_cfg(c, world.user_a)
        assert r.json()["features"]["feature.tasks.export"] is False
        assert r.json()["configVersion"] == 1
        assert r.headers["etag"] != etag0

        # Conditional retrieval: unchanged -> 304 with no body.
        r2 = await c.get("/config/client", params={"platform": "desktop"}, headers={**world.user_a, "If-None-Match": r.headers["etag"]})
        assert r2.status_code == 304 and r2.content == b""
        # Weak validator syntax and a stale validator.
        r3 = await c.get("/config/client", headers={**world.user_a, "If-None-Match": "W/" + r.headers["etag"]})
        assert r3.status_code == 304
        r4 = await c.get("/config/client", headers={**world.user_a, "If-None-Match": etag0})
        assert r4.status_code == 200

        # Re-enable (remote enable/disable/re-enable cycle).
        p = await _publish(c, world, "global", {"schemaVersion": 1}, 1)
        assert p.status_code == 200
        assert (await _client_cfg(c, world.user_a)).json()["features"]["feature.tasks.export"] is True


async def test_kill_switch_is_global_or_per_org_confirmed_audited_and_reversible(world):
    async with admin_client() as c:
        body = {"scope": "global", "feature": "module.mail", "active": True, "baseVersion": 0, "reason": "incident 42"}
        # High impact: refused until explicitly confirmed, and nothing changed.
        r = await c.post(f"{ADMIN}/kill-switch", json=body, headers=world.admin)
        assert r.status_code == 409 and r.json()["error"]["code"] == "confirmation_required"
        assert (await _client_cfg(c, world.user_a)).json()["features"]["module.mail"] is True

        r = await c.post(f"{ADMIN}/kill-switch", json={**body, "confirmHighImpact": True}, headers=world.admin)
        assert r.status_code == 200 and r.json()["changeType"] == "kill_switch"
        for h in (world.user_a, world.user_b):
            f = (await _client_cfg(c, h)).json()
            assert f["features"]["module.mail"] is False and f["features"]["feature.mail.external"] is False
            assert f["killSwitches"] == ["module.mail"]
            assert f["features"]["module.tasks"] is True  # unrelated functions stay available

        # An organisation override cannot resurrect a globally-killed feature.
        r = await _publish(c, world, "organization", {"schemaVersion": 1, "features": {"module.mail": {"enabled": True}}}, 0, org=ORG_A)
        assert r.status_code == 200
        assert (await _client_cfg(c, world.user_a)).json()["features"]["module.mail"] is False

        # Lift it (needs no confirmation) and the org override then applies.
        r = await c.post(f"{ADMIN}/kill-switch", json={**body, "active": False, "baseVersion": 1}, headers=world.admin)
        assert r.status_code == 200
        assert (await _client_cfg(c, world.user_a)).json()["features"]["module.mail"] is True


async def test_organisation_isolation(world):
    async with admin_client() as c:
        r = await c.post(
            f"{ADMIN}/kill-switch",
            json={"scope": "organization", "orgId": ORG_A, "feature": "module.chats", "active": True, "baseVersion": 0,
                  "reason": "tenant A only", "confirmHighImpact": True},
            headers=world.admin,
        )
        assert r.status_code == 200
        a = (await _client_cfg(c, world.user_a)).json()
        b = (await _client_cfg(c, world.user_b)).json()
        assert a["features"]["module.chats"] is False and b["features"]["module.chats"] is True
        assert a["sources"] == {"global": 0, "organization": 1} and b["sources"] == {"global": 0, "organization": 0}

        # A client cannot name another organisation: the org comes from the verified token only.
        spoof = (await _client_cfg(c, world.user_b, orgId=ORG_A, org_id=ORG_A)).json()
        assert spoof["features"]["module.chats"] is True
        # ... nor via a header.
        spoof = (await c.get("/config/client", headers={**world.user_b, "X-Org-Id": ORG_A})).json()
        assert spoof["features"]["module.chats"] is True


async def test_database_rls_independently_isolates_orgs(world):
    """Even a query with NO org filter, run as the app's role under org B's context, cannot see org A's rows."""
    async with admin_client() as c:
        assert (await _publish(c, world, "organization", {"schemaVersion": 1, "killSwitches": ["module.chats"]}, 0, org=ORG_A, confirm=True)).status_code == 200
        assert (await _publish(c, world, "global", {"schemaVersion": 1, "features": {"module.tasks": {"enabled": False}}}, 0, confirm=True)).status_code == 200
    async with world.engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": ORG_B})
        rows = (await conn.execute(text("SELECT scope_type, org_id FROM feature_config_revisions"))).all()
        assert {r[0] for r in rows} == {"global"}  # org A's revision is invisible
    async with world.engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": ORG_A})
        rows = (await conn.execute(text("SELECT scope_type FROM feature_config_revisions"))).all()
        assert {r[0] for r in rows} == {"global", "organization"}
    async with world.engine.begin() as conn:  # no context at all: only global rows
        rows = (await conn.execute(text("SELECT scope_type FROM feature_config_revisions"))).all()
        assert {r[0] for r in rows} == {"global"}


async def test_database_refuses_writes_without_the_trusted_bypass_and_any_update_or_delete(world):
    async with admin_client() as c:
        assert (await _publish(c, world, "global", {"schemaVersion": 1, "features": {"module.tasks": {"enabled": False}}}, 0, confirm=True)).status_code == 200
    insert = (
        "INSERT INTO feature_config_revisions (id, scope_type, version, schema_version, document, change_type, reason, actor_id) "
        "VALUES (gen_random_uuid(), 'global', 99, 1, '{}', 'publish', 'x', 'x')"
    )
    with pytest.raises(Exception, match="row-level security"):
        async with world.engine.begin() as conn:
            await conn.execute(text(insert))  # app role, no bypass
    for stmt in ("UPDATE feature_config_revisions SET reason = 'tampered'", "DELETE FROM feature_config_revisions"):
        with pytest.raises(Exception, match="append-only"):
            async with world.engine.begin() as conn:
                await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
                await conn.execute(text(stmt))  # even WITH bypass


# ── validation / optimistic concurrency / audit / history / rollback ─────────


@pytest.mark.parametrize("doc", [
    {"schemaVersion": 1, "features": {"module.nope": {"enabled": True}}},
    {"schemaVersion": 1, "features": {"module.mail": {"enabled": "false"}}},
    {"schemaVersion": 9},
    {"schemaVersion": 1, "script": "alert(1)"},
    {"schemaVersion": 1, "ui": {"notice": {"id": "n", "severity": "info", "text": {"en": "<img src=x onerror=alert(1)>"}}}},
    {"schemaVersion": 1, "ui": {"css": "body{display:none}"}},
])
async def test_invalid_documents_are_rejected_with_422_and_never_stored(world, doc):
    async with admin_client() as c:
        r = await _publish(c, world, "global", doc, 0)
        assert r.status_code == 422 and r.json()["error"]["code"] == "invalid_configuration"
        assert "alert(1)" not in r.text and "display:none" not in r.text  # never echoed
        assert (await c.get(f"{ADMIN}/config?scope=global", headers=world.admin)).json()["version"] == 0


async def test_org_scope_rejects_global_only_sections_and_global_rejects_orgid(world):
    async with admin_client() as c:
        r = await _publish(c, world, "organization", {"schemaVersion": 1, "desktop": {"recommendedVersion": "9.9.9"}}, 0, org=ORG_A)
        assert r.status_code == 422
        r = await _publish(c, world, "global", {"schemaVersion": 1}, 0, org=ORG_A)
        assert r.status_code == 400
        r = await _publish(c, world, "organization", {"schemaVersion": 1}, 0)
        assert r.status_code == 400
        r = await _publish(c, world, "organization", {"schemaVersion": 1, "killSwitches": ["module.mail"]}, 0, org=str(uuid.uuid4()), confirm=True)
        assert r.status_code == 404


async def test_stale_base_version_and_noop_are_refused_and_concurrent_writers_cannot_both_win(world):
    doc = lambda enabled: {"schemaVersion": 1, "features": {"feature.tasks.export": {"enabled": enabled}}}
    async with admin_client() as c:
        assert (await _publish(c, world, "global", doc(False), 0)).status_code == 200
        r = await _publish(c, world, "global", doc(True), 0)  # based on a version that is no longer current
        assert r.status_code == 409 and r.json()["error"]["code"] == "stale_base_version"
        assert r.json()["error"]["details"]["currentVersion"] == 1
        r = await _publish(c, world, "global", doc(False), 1)  # identical to current
        assert r.status_code == 409 and r.json()["error"]["code"] == "no_change"

        a, b = await asyncio.gather(
            _publish(c, world, "organization", {"schemaVersion": 1, "features": {"module.chats": {"enabled": False}}}, 0, org=ORG_A, confirm=True),
            _publish(c, world, "organization", {"schemaVersion": 1, "features": {"module.tasks": {"enabled": False}}}, 0, org=ORG_A, confirm=True),
        )
        assert sorted([a.status_code, b.status_code]) == [200, 409]
        h = (await c.get(f"{ADMIN}/history?scope=organization&orgId={ORG_A}", headers=world.admin)).json()["revisions"]
        assert [r["version"] for r in h] == [1]


async def test_preview_describes_without_writing_and_shows_effective_impact(world):
    async with admin_client() as c:
        body = {"scope": "global", "document": {"schemaVersion": 1, "killSwitches": ["module.mail"]}, "previewOrgId": ORG_A}
        r = await c.post(f"{ADMIN}/preview", json=body, headers=world.admin)
        assert r.status_code == 200, r.text
        j = r.json()
        assert j["requiresConfirmation"] and j["highImpact"]
        assert j["effectiveBefore"]["module.mail"] is True and j["effectiveAfter"]["module.mail"] is False
        # feature.mail.external is deferred to V2 (default OFF), so killing module.mail changes only the module itself.
        assert set(j["effectiveChanged"]) == {"module.mail"}
        assert (await c.get(f"{ADMIN}/config?scope=global", headers=world.admin)).json()["version"] == 0
        bad = await c.post(f"{ADMIN}/preview", json={"scope": "global", "document": {"schemaVersion": 1, "x": 1}}, headers=world.admin)
        assert bad.status_code == 422


async def test_history_audit_chain_and_rollback(world):
    from app.admin.audit import verify_chain

    async with admin_client() as c:
        d1 = {"schemaVersion": 1, "features": {"feature.tasks.export": {"enabled": False}}}
        d2 = {"schemaVersion": 1, "features": {"feature.tasks.export": {"enabled": False}}, "killSwitches": ["module.channels"]}
        assert (await _publish(c, world, "global", d1, 0, reason="first")).status_code == 200
        assert (await _publish(c, world, "global", d2, 1, reason="second", confirm=True)).status_code == 200
        assert (await _client_cfg(c, world.user_a)).json()["features"]["module.channels"] is False

        h = (await c.get(f"{ADMIN}/history?scope=global", headers=world.admin)).json()["revisions"]
        assert [r["version"] for r in h] == [2, 1]
        assert h[0]["reason"] == "second" and h[0]["actor"]["id"] and h[0]["createdAt"]
        assert {c_["path"] for c_ in h[0]["changes"]} == {"killSwitches.module.channels"}
        assert all(r["rollbackEligible"] for r in h)

        # Roll back to revision 1: kill switch gone, as a NEW revision 3 that records what it restored.
        r = await c.post(f"{ADMIN}/rollback", json={"scope": "global", "targetVersion": 1, "baseVersion": 2, "reason": "undo"}, headers=world.admin)
        assert r.status_code == 200, r.text
        assert r.json()["version"] == 3 and r.json()["rolledBackTo"] == 1 and r.json()["changeType"] == "rollback"
        f = (await _client_cfg(c, world.user_a)).json()
        assert f["features"]["module.channels"] is True and f["features"]["feature.tasks.export"] is False
        assert f["configVersion"] == 3

        # Rolling back to what is already current is a refused no-op; unknown targets 404; stale base 409.
        r = await c.post(f"{ADMIN}/rollback", json={"scope": "global", "targetVersion": 1, "baseVersion": 3, "reason": "again"}, headers=world.admin)
        assert r.status_code == 409 and r.json()["error"]["code"] == "no_change"
        r = await c.post(f"{ADMIN}/rollback", json={"scope": "global", "targetVersion": 77, "baseVersion": 3, "reason": "x"}, headers=world.admin)
        assert r.status_code == 404
        r = await c.post(f"{ADMIN}/rollback", json={"scope": "global", "targetVersion": 2, "baseVersion": 1, "reason": "x"}, headers=world.admin)
        assert r.status_code == 409

        # Restoring a revision that carries a kill switch is itself high impact.
        r = await c.post(f"{ADMIN}/rollback", json={"scope": "global", "targetVersion": 2, "baseVersion": 3, "reason": "redo"}, headers=world.admin)
        assert r.status_code == 409 and r.json()["error"]["code"] == "confirmation_required"

    # Every committed revision has its audit row, linked, and the platform audit chain still verifies.
    async with world.engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        n = await conn.scalar(
            text("SELECT count(*) FROM feature_config_revisions r JOIN admin_audit_log a ON a.id = r.audit_id "
                 "WHERE a.action LIKE 'feature_control.%' AND a.target_type = 'feature_config'")
        )
        assert n == 3
        actions = {x[0] for x in (await conn.execute(text("SELECT action FROM admin_audit_log WHERE action LIKE 'feature_control.%'"))).all()}
        assert {"feature_control.publish", "feature_control.rollback"} <= actions
        assert (await verify_chain(conn))["valid"] is True


async def test_rollback_refuses_a_revision_the_current_catalogue_no_longer_accepts(world):
    # Simulate "feature id retired from the catalogue after the revision was written" by inserting a legacy-shaped
    # revision directly (as the trusted admin context), then asking to roll back to it.
    conn = await asyncpg.connect(world.dsn)
    try:
        await conn.execute("SELECT set_config('app.bypass_rls', 'on', false)")
        await conn.execute(
            "INSERT INTO feature_config_revisions (id, scope_type, version, schema_version, document, change_type, reason, actor_id) "
            "VALUES ($1, 'global', 1, 1, $2::jsonb, 'publish', 'legacy', 'x')",
            uuid.uuid4(), '{"schemaVersion":1,"features":{"module.retired_id":{"enabled":false}}}',
        )
    finally:
        await conn.close()
    async with admin_client() as c:
        h = (await c.get(f"{ADMIN}/history?scope=global", headers=world.admin)).json()["revisions"]
        assert h[0]["rollbackEligible"] is False
        r = await c.post(f"{ADMIN}/rollback", json={"scope": "global", "targetVersion": 1, "baseVersion": 1, "reason": "x"}, headers=world.admin)
        assert r.status_code == 422 and r.json()["error"]["code"] == "rollback_target_invalid"
        # And the legacy revision is read tolerantly by the client endpoint rather than breaking it.
        assert (await _client_cfg(c, world.user_a)).status_code == 200


# ── served contract ──────────────────────────────────────────────────────────


async def test_version_policy_served_per_client_version_and_org_cannot_override_it(world):
    policy = {"recommendedVersion": "0.4.0", "minimumSupportedVersion": "0.3.0", "enforcement": "restrict",
              "storeUrl": "https://apps.microsoft.com/detail/blisswork", "message": {"en": "Open the Microsoft Store and get updates."}}
    async with admin_client() as c:
        r = await _publish(c, world, "global", {"schemaVersion": 1, "desktop": policy}, 0, confirm=True)
        assert r.status_code == 200, r.text
        st = lambda v: _client_cfg(c, world.user_a, **({"version": v} if v else {}))
        assert (await st("0.4.1")).json()["version"]["state"] == "ok"
        assert (await st("0.3.9")).json()["version"]["state"] == "update_available"
        v = (await st("0.2.0")).json()["version"]
        assert v["state"] == "update_required" and v["storeUrl"].startswith("https://apps.microsoft.com/")
        assert (await st(None)).json()["version"]["state"] == "unknown"
        assert (await st("garbage")).json()["version"]["state"] == "unknown"
        # An organisation cannot carry a competing policy.
        r = await _publish(c, world, "organization", {"schemaVersion": 1, "desktop": {"minimumSupportedVersion": "0.0.1"}}, 0, org=ORG_A)
        assert r.status_code == 422


async def test_unsupported_schema_and_platform_are_controlled_errors(world):
    async with admin_client() as c:
        r = await _client_cfg(c, world.user_a, schema=2)
        assert r.status_code == 400 and r.json()["error"]["code"] == "unsupported_schema"
        assert r.json()["error"]["details"]["supportedSchemas"] == [1]
        assert (await _client_cfg(c, world.user_a, schema=1)).status_code == 200
        assert (await c.get("/config/client", params={"platform": "toaster"}, headers=world.user_a)).status_code == 400
        assert (await c.get("/config/client", params={"schema": "abc"}, headers=world.user_a)).status_code == 422
        assert (await c.get("/config/client", params={"version": "x" * 200}, headers=world.user_a)).status_code == 422


async def test_response_never_carries_internal_or_admin_information(world):
    async with admin_client() as c:
        assert (await _publish(c, world, "global", {"schemaVersion": 1, "features": {"feature.tasks.export": {"enabled": False}}}, 0, reason="secret-operator-reason")).status_code == 200
        raw = (await _client_cfg(c, world.user_a)).text
    for leaked in ("secret-operator-reason", "actor", "auditId", "reason", "document", "orgId", ORG_A, "super", "email"):
        assert leaked not in raw, leaked


async def test_config_read_failure_is_a_safe_503_with_no_internals(world, monkeypatch):
    from app.feature_control import client_routes

    class _Down:
        def begin(self):
            raise OperationalError("SELECT 1", {}, Exception("connection to really-secret-host.internal refused"))

    monkeypatch.setattr(client_routes, "engine", _Down())
    async with admin_client() as c:
        r = await _client_cfg(c, world.user_a)
    assert r.status_code == 503 and r.json()["error"]["code"] == "service_unavailable"
    assert "really-secret-host" not in r.text


async def test_catalogue_and_overrides_listing(world):
    async with admin_client() as c:
        cat = (await c.get(f"{ADMIN}/catalogue", headers=world.admin)).json()
        assert "module.mail" in {f["id"] for f in cat["features"]}
        assert all(f["wiredIn"] for f in cat["features"]) and cat["schemaVersion"] == 1
        assert (await _publish(c, world, "organization", {"schemaVersion": 1, "killSwitches": ["module.chats"]}, 0, org=ORG_A, confirm=True)).status_code == 200
        o = (await c.get(f"{ADMIN}/overrides", headers=world.admin)).json()["organizations"]
        assert [(x["orgId"], x["killSwitches"]) for x in o] == [(ORG_A, 1)]
        eff = (await c.get(f"{ADMIN}/effective?orgId={ORG_A}&version=0.1.0", headers=world.admin)).json()
        assert eff["explain"]["module.chats"] == {"enabled": False, "reason": "kill_switch_organization"}
        assert eff["served"]["features"]["module.chats"] is False
