"""Mobile OTA remote configuration (android / ios) — real Postgres, real ASGI app, RLS-scoped app role.

Re-uses the `world` fixture of the desktop suite (two orgs, super-admin + org users, RLS role). What is exercised here is
what the mobile extension adds: platform-aware serving, platform layers, native-build/runtime version policy,
tenant isolation across platforms, per-platform kill switches, audit + rollback of platform documents, and the
guarantee that the desktop response is unaffected by mobile documents.
"""
from __future__ import annotations

import uuid

import pytest
from sqlalchemy import text

from conftest import admin_client
from test_feature_control import ADMIN, ORG_A, ORG_B, _publish, world  # noqa: F401  (world is a fixture)

pytestmark = pytest.mark.asyncio

PLAY = "https://play.google.com/store/apps/details?id=com.mayank2109.blissworkmobile"
APPSTORE = "https://apps.apple.com/app/id0000000000"


async def _mobile(c, headers, platform, **params):
    return await c.get("/config/client", params={"platform": platform, **params}, headers=headers)


async def test_mobile_platforms_are_served_with_their_own_feature_set_and_platform_echo(world):
    async with admin_client() as c:
        for plat in ("android", "ios"):
            r = await _mobile(c, world.user_a, plat, version="1.0.0", runtime="1")
            assert r.status_code == 200, r.text
            b = r.json()
            assert b["platform"] == plat and b["configVersion"] == 0
            assert set(b["features"]) == {"module.mail", "module.meetings", "module.chats", "module.tasks", "module.channels", "module.members"}
            assert all(b["features"].values()) and b["killSwitches"] == []
            assert b["version"]["state"] == "ok" and b["version"]["runtimeSupported"] is None
        d = (await _mobile(c, world.user_a, "desktop", version="0.3.0")).json()
        assert "platform" not in d and "module.analytics" in d["features"]
        # reserved platforms keep answering with the empty configuration
        for reserved in ("web", "mobile"):
            r = await _mobile(c, world.user_a, reserved)
            assert r.status_code == 200 and r.json()["features"] == {} and r.json()["version"] is None
        assert (await _mobile(c, world.user_a, "windows-phone")).status_code == 400


async def test_a_platform_kill_switch_reaches_only_that_platform(world):
    async with admin_client() as c:
        doc = {"schemaVersion": 1, "platforms": {"android": {"killSwitches": ["module.chats"]}}}
        r = await _publish(c, world, "global", doc, 0)
        assert r.status_code == 409 and r.json()["error"]["code"] == "confirmation_required"
        assert "(global, android)" in r.json()["error"]["details"]["highImpact"][0]
        assert (await _publish(c, world, "global", doc, 0, confirm=True)).status_code == 200
        android = (await _mobile(c, world.user_a, "android")).json()
        ios = (await _mobile(c, world.user_a, "ios")).json()
        desktop = (await _mobile(c, world.user_a, "desktop")).json()
        assert android["features"]["module.chats"] is False and android["killSwitches"] == ["module.chats"]
        assert ios["features"]["module.chats"] is True and desktop["features"]["module.chats"] is True
        assert android["features"]["module.tasks"] is True  # unrelated functions stay available


async def test_precedence_is_enforced_end_to_end_across_scopes_and_layers(world):
    async with admin_client() as c:
        g = {"schemaVersion": 1, "features": {"module.mail": {"enabled": False}},
             "platforms": {"ios": {"features": {"module.mail": {"enabled": True}}}}}
        assert (await _publish(c, world, "global", g, 0, confirm=True)).status_code == 200
        assert (await _mobile(c, world.user_a, "android")).json()["features"]["module.mail"] is False
        assert (await _mobile(c, world.user_a, "ios")).json()["features"]["module.mail"] is True  # global platform > global
        o = {"schemaVersion": 1, "platforms": {"ios": {"features": {"module.mail": {"enabled": False}}}}}
        assert (await _publish(c, world, "organization", o, 0, org=ORG_A, confirm=True)).status_code == 200
        assert (await _mobile(c, world.user_a, "ios")).json()["features"]["module.mail"] is False  # org platform wins
        assert (await _mobile(c, world.user_b, "ios")).json()["features"]["module.mail"] is True  # other org unaffected
        eff = (await c.get(f"{ADMIN}/effective", params={"orgId": ORG_A, "platform": "ios"}, headers=world.admin)).json()
        assert eff["explain"]["module.mail"] == {"enabled": False, "reason": "organization_platform"}
        assert eff["served"]["platform"] == "ios"


async def test_tenant_isolation_holds_for_platform_layers(world):
    async with admin_client() as c:
        o = {"schemaVersion": 1, "platforms": {"android": {"killSwitches": ["module.tasks"]}}}
        assert (await _publish(c, world, "organization", o, 0, org=ORG_A, confirm=True)).status_code == 200
        a = (await _mobile(c, world.user_a, "android")).json()
        b = (await _mobile(c, world.user_b, "android")).json()
        assert a["features"]["module.tasks"] is False and b["features"]["module.tasks"] is True
        assert b["sources"] == {"global": 0, "organization": 0}
        spoof = (await _mobile(c, world.user_b, "android", orgId=ORG_A)).json()
        assert spoof["features"]["module.tasks"] is True
        # RLS independently: org B's context cannot read org A's platform document.
        async with world.engine.begin() as conn:
            await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": ORG_B})
            rows = (await conn.execute(text("SELECT org_id FROM feature_config_revisions"))).all()
            assert rows == []


async def test_native_version_and_runtime_policy_per_platform(world):
    async with admin_client() as c:
        g = {"schemaVersion": 1, "mobile": {
            "android": {"minimumSupportedVersion": "1.2.0", "recommendedVersion": "1.4.0", "enforcement": "restrict",
                        "storeUrl": PLAY, "message": {"en": "Update from Google Play"}, "supportedRuntimeVersions": ["2", "3"]},
            "ios": {"recommendedVersion": "1.4.0", "storeUrl": APPSTORE}}}
        r = await _publish(c, world, "global", g, 0)
        assert r.status_code == 409 and "android version restriction enabled" in r.json()["error"]["details"]["highImpact"][0]
        assert (await _publish(c, world, "global", g, 0, confirm=True)).status_code == 200

        v = (await _mobile(c, world.user_a, "android", version="1.1.0", runtime="2")).json()["version"]
        assert v["state"] == "update_required" and v["storeUrl"] == PLAY and v["minimum"] == "1.2.0"
        v = (await _mobile(c, world.user_a, "android", version="1.5.0", runtime="1")).json()["version"]
        assert (v["state"], v["runtimeSupported"]) == ("update_required", False)  # supported build, unlisted runtime
        v = (await _mobile(c, world.user_a, "android", version="1.5.0", runtime="3")).json()["version"]
        assert (v["state"], v["runtimeSupported"]) == ("ok", True)
        assert (await _mobile(c, world.user_a, "android", version="1.5.0")).json()["version"]["state"] == "ok"  # runtime unreported
        assert (await _mobile(c, world.user_a, "android")).json()["version"]["state"] == "unknown"  # version unreported: never restricted
        v = (await _mobile(c, world.user_a, "ios", version="1.0.0")).json()["version"]
        assert v["state"] == "update_available" and v["enforcement"] == "notify"  # ios only notifies
        # desktop is untouched by the mobile policy
        assert (await _mobile(c, world.user_a, "desktop", version="0.0.1")).json()["version"]["state"] == "ok"
        # the admin effective view shows the same verdict for support
        eff = (await c.get(f"{ADMIN}/effective", params={"orgId": ORG_A, "platform": "android", "version": "1.1.0", "runtime": "2"}, headers=world.admin)).json()
        assert eff["served"]["version"]["state"] == "update_required"


async def test_org_cannot_carry_or_loosen_a_mobile_policy(world):
    async with admin_client() as c:
        r = await _publish(c, world, "organization", {"schemaVersion": 1, "mobile": {"android": {"enforcement": "notify"}}}, 0, org=ORG_A)
        assert r.status_code == 422
        # nor can a platform layer name a desktop-only feature
        r = await _publish(c, world, "global", {"schemaVersion": 1, "platforms": {"android": {"killSwitches": ["module.analytics"]}}}, 0, confirm=True)
        assert r.status_code == 422 and "module.analytics" not in r.text


async def test_store_hosts_are_validated_per_platform_on_write(world):
    async with admin_client() as c:
        for plat, bad in (("android", APPSTORE), ("ios", PLAY), ("android", "https://apps.microsoft.com/detail/x")):
            r = await _publish(c, world, "global", {"schemaVersion": 1, "mobile": {plat: {"storeUrl": bad}}}, 0)
            assert r.status_code == 422, (plat, bad)
        assert (await c.get(f"{ADMIN}/config?scope=global", headers=world.admin)).json()["version"] == 0


async def test_notice_targeting_end_to_end(world):
    async with admin_client() as c:
        n = {"id": "play-outage", "severity": "warning", "text": {"en": "Play Store delay"}, "platforms": ["android"]}
        assert (await _publish(c, world, "global", {"schemaVersion": 1, "ui": {"notice": n}}, 0)).status_code == 200
        assert (await _mobile(c, world.user_a, "android")).json()["ui"]["notice"]["id"] == "play-outage"
        assert "platforms" not in (await _mobile(c, world.user_a, "android")).json()["ui"]["notice"]
        assert (await _mobile(c, world.user_a, "ios")).json()["ui"]["notice"] is None
        assert (await _mobile(c, world.user_a, "desktop")).json()["ui"]["notice"] is None


async def test_platform_documents_are_audited_versioned_and_roll_back(world):
    async with admin_client() as c:
        d1 = {"schemaVersion": 1, "platforms": {"ios": {"features": {"module.members": {"enabled": False}}}}}
        d2 = {"schemaVersion": 1, "platforms": {"ios": {"features": {"module.members": {"enabled": False}}, "killSwitches": ["module.chats"]}}}
        assert (await _publish(c, world, "global", d1, 0, confirm=True)).status_code == 200
        p2 = await _publish(c, world, "global", d2, 1, confirm=True)
        assert p2.status_code == 200 and p2.json()["auditId"]
        changes = {x["path"] for x in p2.json()["changes"]}
        assert changes == {"platforms.ios.killSwitches.module.chats"}
        assert (await _mobile(c, world.user_a, "ios")).json()["features"]["module.chats"] is False
        # roll back to v1 (kill lifted), as a NEW revision
        r = await c.post(f"{ADMIN}/rollback", json={"scope": "global", "targetVersion": 1, "baseVersion": 2, "reason": "bad kill"}, headers=world.admin)
        assert r.status_code == 200 and r.json()["version"] == 3 and r.json()["rolledBackTo"] == 1
        ios = (await _mobile(c, world.user_a, "ios")).json()
        assert ios["features"]["module.chats"] is True and ios["features"]["module.members"] is False
        hist = (await c.get(f"{ADMIN}/history?scope=global", headers=world.admin)).json()["revisions"]
        assert [h["version"] for h in hist] == [3, 2, 1] and all(h["auditId"] for h in hist)


async def test_preview_reports_effective_changes_per_platform(world):
    async with admin_client() as c:
        doc = {"schemaVersion": 1, "platforms": {"android": {"features": {"module.mail": {"enabled": False}}}}}
        r = await c.post(f"{ADMIN}/preview", json={"scope": "global", "document": doc, "previewOrgId": ORG_A}, headers=world.admin)
        assert r.status_code == 200, r.text
        by = r.json()["effectiveChangedByPlatform"]
        assert by["android"] == ["module.mail"] and by["ios"] == [] and by["desktop"] == []
        assert r.json()["effectiveChanged"] == []  # the legacy (desktop) field is unchanged by a mobile-only edit
        assert (await c.get(f"{ADMIN}/config?scope=global", headers=world.admin)).json()["version"] == 0  # nothing written


async def test_catalogue_exposes_mobile_surfaces_and_platforms(world):
    async with admin_client() as c:
        cat = (await c.get(f"{ADMIN}/catalogue", headers=world.admin)).json()
        assert {"android", "ios"} <= set(cat["platforms"])
        mail = next(f for f in cat["features"] if f["id"] == "module.mail")
        assert set(mail["platforms"]) == {"desktop", "android", "ios"} and mail["wiredInMobile"]
        analytics = next(f for f in cat["features"] if f["id"] == "module.analytics")
        assert analytics["platforms"] == ["desktop"] and analytics["wiredInMobile"] == ""


async def test_mobile_requests_follow_the_same_auth_rules_as_desktop(world):
    async with admin_client() as c:
        assert (await c.get("/config/client", params={"platform": "android"})).status_code == 401
        assert (await _mobile(c, world.admin, "android")).status_code == 403  # operator credential has no organisation
        assert (await c.get("/config/client", params={"platform": "android", "schema": 9}, headers=world.user_a)).status_code == 400
        r = await _mobile(c, world.user_a, "ios", version="1.0.0")
        r2 = await c.get("/config/client", params={"platform": "ios", "version": "1.0.0"}, headers={**world.user_a, "If-None-Match": r.headers["etag"]})
        assert r2.status_code == 304
        # an etag minted for android is not valid for ios
        a = await _mobile(c, world.user_a, "android")
        r3 = await c.get("/config/client", params={"platform": "ios"}, headers={**world.user_a, "If-None-Match": a.headers["etag"]})
        assert r3.status_code == 200
