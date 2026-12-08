"""Mobile OTA remote configuration (android / ios) — pure logic, no database, no network.

The desktop behaviour is pinned by test_feature_control_logic.py (including the byte-exact golden fixture); this file
covers what the mobile extension ADDS: per-platform layers, native-build + runtime version policy, store-host
allow-lists, notice targeting, and the guarantee that a mobile document cannot change what desktop is served.
"""
from __future__ import annotations

import json
import pathlib
from datetime import datetime, timezone

import pytest

pytest.importorskip("pydantic", reason="auth-svc deps not installed locally; CI installs requirements.txt.")

from app.feature_control import catalogue as cat  # noqa: E402
from app.feature_control.resolve import build_client_config, etag_for, explain_features, version_state  # noqa: E402
from app.feature_control.schema import ConfigValidationError, diff, high_impact, parse_document  # noqa: E402
from app.feature_control.versions import valid_runtime  # noqa: E402

NOW = datetime(2026, 12, 7, 12, 0, tzinfo=timezone.utc)
CONTRACTS = pathlib.Path(__file__).resolve().parents[3] / "contracts" / "mobile-ota"
MOBILE = ("android", "ios")


def doc(**kw):
    return {"schemaVersion": 1, **kw}


def cfg(g=None, o=None, *, platform="android", version=None, runtime=None, gv=1, ov=0):
    return build_client_config(
        global_doc=g, org_doc=o, global_version=gv, org_version=ov, updated_at=None,
        platform=platform, client_version=version, client_runtime=runtime, now=NOW,
    )


def feats(g=None, o=None, platform="android"):
    return {k: v["enabled"] for k, v in explain_features(g, o, platform).items()}


def why(g, o, fid, platform="android"):
    return explain_features(g, o, platform)[fid]["reason"]


# ── catalogue ────────────────────────────────────────────────────────────────


def test_mobile_platforms_are_registered_and_reuse_existing_ids_only():
    assert {"android", "ios"} <= set(cat.PLATFORMS)
    mobile_ids = {f.id for f in cat.features_for("android")}
    assert mobile_ids == {f.id for f in cat.features_for("ios")}
    assert mobile_ids == {"module.mail", "module.meetings", "module.chats", "module.tasks", "module.channels", "module.members"}
    # Desktop-only: the analytics dashboard and every sub-feature (mobile Home is a fixed overview).
    assert "module.analytics" not in mobile_ids
    assert not any(f.parent for f in cat.features_for("android"))


def test_every_mobile_feature_says_where_the_mobile_client_honours_it():
    for f in cat.FEATURES:
        if "android" in f.platforms or "ios" in f.platforms:
            assert f.wired_in_mobile, f"{f.id} is registered for mobile but names no mobile surface"
            assert ("android" in f.platforms) == ("ios" in f.platforms), "mobile platforms move together"
        else:
            assert not f.wired_in_mobile


def test_reserved_platforms_still_return_nothing():
    assert explain_features(doc(features={"module.mail": {"enabled": False}}), None, "web") == {}
    assert explain_features(None, None, "mobile") == {}
    assert cfg(platform="mobile")["version"] is None


# ── schema ───────────────────────────────────────────────────────────────────


def test_platform_layers_and_mobile_policy_round_trip_to_canonical_form():
    d = parse_document("global", doc(
        platforms={"ios": {"killSwitches": ["module.chats"]}, "android": {"features": {"module.mail": {"enabled": False}}}},
        mobile={
            "android": {"minimumSupportedVersion": "1.2.0", "recommendedVersion": "1.3.0", "enforcement": "restrict",
                        "storeUrl": "https://play.google.com/store/apps/details?id=com.example", "supportedRuntimeVersions": ["2", "1"]},
            "ios": {"recommendedVersion": "1.3.0", "storeUrl": "https://apps.apple.com/app/id1"},
        },
    ))
    assert list(d["platforms"]) == ["android", "ios"]
    assert d["mobile"]["android"]["supportedRuntimeVersions"] == ["1", "2"]
    assert d["mobile"]["ios"]["enforcement"] == "notify"
    assert parse_document("global", d) == d  # canonical form is a fixed point


@pytest.mark.parametrize("raw,why_", [
    (doc(platforms={"android": {"features": {"module.analytics": {"enabled": False}}}}), "desktop-only id on android"),
    (doc(platforms={"ios": {"killSwitches": ["feature.tasks.export"]}}), "desktop-only sub-feature kill on ios"),
    (doc(platforms={"android": {"features": {"module.nope": {"enabled": False}}}}), "unregistered id"),
    (doc(platforms={"desktop": {"killSwitches": ["module.mail"]}}), "desktop is not a platform layer"),
    (doc(platforms={"web": {}}), "web is not a platform layer"),
    (doc(platforms={"android": {"features": {"module.mail": {"enabled": "no"}}}}), "non-boolean"),
    (doc(platforms={"android": {"mystery": 1}}), "unknown key in layer"),
    (doc(mobile={"android": {"storeUrl": "https://apps.microsoft.com/detail/x"}}), "Microsoft Store link on android"),
    (doc(mobile={"android": {"storeUrl": "https://apps.apple.com/app/id1"}}), "App Store link on android"),
    (doc(mobile={"ios": {"storeUrl": "https://play.google.com/store/apps/details?id=x"}}), "Play link on ios"),
    (doc(mobile={"ios": {"storeUrl": "http://apps.apple.com/app/id1"}}), "plain http"),
    (doc(mobile={"ios": {"storeUrl": "https://user@apps.apple.com/app/id1"}}), "userinfo"),
    (doc(mobile={"ios": {"storeUrl": "https://apps.apple.com.evil.example/app/id1"}}), "look-alike host"),
    (doc(mobile={"android": {"enforcement": "restrict"}}), "restrict without a minimum"),
    (doc(mobile={"android": {"minimumSupportedVersion": "2.0.0", "recommendedVersion": "1.0.0"}}), "minimum above recommended"),
    (doc(mobile={"android": {"supportedRuntimeVersions": []}}), "empty runtime allow-list"),
    (doc(mobile={"android": {"supportedRuntimeVersions": ["1", "1"]}}), "duplicate runtime"),
    (doc(mobile={"android": {"supportedRuntimeVersions": ["bad runtime!"]}}), "runtime outside the alphabet"),
    (doc(mobile={"web": {}}), "unknown mobile platform"),
    (doc(ui={"notice": {"id": "n", "severity": "info", "text": {"en": "x"}, "platforms": []}}), "empty notice targeting"),
    (doc(ui={"notice": {"id": "n", "severity": "info", "text": {"en": "x"}, "platforms": ["tv"]}}), "unknown notice platform"),
])
def test_invalid_mobile_documents_are_rejected_with_a_path_and_no_echoed_value(raw, why_):
    with pytest.raises(ConfigValidationError) as e:
        parse_document("global", raw)
    assert e.value.errors, why_
    assert all("path" in x and "message" in x for x in e.value.errors)
    assert "evil.example" not in json.dumps(e.value.errors)


def test_the_desktop_store_check_still_only_allows_microsoft_hosts():
    parse_document("global", doc(desktop={"storeUrl": "https://apps.microsoft.com/detail/x"}))
    for bad in ("https://play.google.com/store/apps/details?id=x", "https://apps.apple.com/app/id1"):
        with pytest.raises(ConfigValidationError):
            parse_document("global", doc(desktop={"storeUrl": bad}))


def test_an_organisation_cannot_carry_a_mobile_policy_or_loosen_it():
    with pytest.raises(ConfigValidationError):
        parse_document("organization", doc(mobile={"android": {"enforcement": "notify"}}))
    # ...but it may carry platform feature layers.
    parse_document("organization", doc(platforms={"ios": {"features": {"module.mail": {"enabled": True}}}}))


def test_notice_targeting_is_canonicalised_sorted():
    d = parse_document("global", doc(ui={"notice": {"id": "n", "severity": "info", "text": {"en": "x"}, "platforms": ["ios", "android"]}}))
    assert d["ui"]["notice"]["platforms"] == ["android", "ios"]


# ── precedence ───────────────────────────────────────────────────────────────


def test_defaults_are_everything_on():
    assert all(feats().values()) and len(feats()) == 6


def test_full_precedence_ladder_for_one_platform():
    g = doc(features={"module.mail": {"enabled": False}})
    assert (feats(g)["module.mail"], why(g, None, "module.mail")) == (False, "global")
    g = doc(features={"module.mail": {"enabled": False}}, platforms={"android": {"features": {"module.mail": {"enabled": True}}}})
    assert (feats(g)["module.mail"], why(g, None, "module.mail")) == (True, "global_platform")  # platform beats general global
    o = doc(features={"module.mail": {"enabled": False}})
    assert (feats(g, o)["module.mail"], why(g, o, "module.mail")) == (False, "organization")  # organisation beats global platform
    o = doc(features={"module.mail": {"enabled": False}}, platforms={"android": {"features": {"module.mail": {"enabled": True}}}})
    assert (feats(g, o)["module.mail"], why(g, o, "module.mail")) == (True, "organization_platform")  # most specific wins


@pytest.mark.parametrize("scope,where,reason", [
    ("g", "general", "kill_switch_global"),
    ("g", "platform", "kill_switch_global_platform"),
    ("o", "general", "kill_switch_organization"),
    ("o", "platform", "kill_switch_organization_platform"),
])
def test_every_kill_switch_level_disables_and_nothing_re_enables_it(scope, where, reason):
    kill = doc(killSwitches=["module.tasks"]) if where == "general" else doc(platforms={"android": {"killSwitches": ["module.tasks"]}})
    g, o = (kill, None) if scope == "g" else (None, kill)
    assert (feats(g, o)["module.tasks"], why(g, o, "module.tasks")) == (False, reason)
    # an explicit enable at the most specific layer of the OTHER scope cannot undo it
    enable = doc(features={"module.tasks": {"enabled": True}}, platforms={"android": {"features": {"module.tasks": {"enabled": True}}}})
    g2, o2 = (kill, enable) if scope == "g" else (enable, kill)
    assert feats(g2, o2)["module.tasks"] is False


def test_a_platform_layer_never_leaks_to_another_platform_or_to_desktop():
    g = doc(platforms={"android": {"killSwitches": ["module.chats"], "features": {"module.mail": {"enabled": False}}}})
    assert feats(g, platform="android")["module.chats"] is False and feats(g, platform="android")["module.mail"] is False
    assert feats(g, platform="ios") == {k: True for k in feats(platform="ios")}
    desktop = feats(g, platform="desktop")
    assert desktop["module.chats"] is True and desktop["module.mail"] is True
    assert cfg(g, platform="desktop")["killSwitches"] == []
    assert cfg(g, platform="android")["killSwitches"] == ["module.chats"]


def test_a_mobile_document_cannot_change_the_desktop_payload_at_all():
    base = cfg(doc(features={"module.mail": {"enabled": False}}), platform="desktop")
    with_mobile = cfg(
        doc(features={"module.mail": {"enabled": False}}, platforms={"android": {"killSwitches": ["module.tasks"]}},
            mobile={"android": {"minimumSupportedVersion": "9.0.0", "enforcement": "restrict"}}),
        platform="desktop",
    )
    assert with_mobile == base and etag_for(with_mobile) == etag_for(base)
    assert "platform" not in base  # the desktop body is unchanged by this feature


def test_org_pilot_can_re_enable_what_global_platform_switched_off():
    g = doc(platforms={"ios": {"features": {"module.members": {"enabled": False}}}})
    o = doc(platforms={"ios": {"features": {"module.members": {"enabled": True}}}})
    assert feats(g, o, "ios")["module.members"] is True and feats(g, None, "ios")["module.members"] is False


# ── version / runtime verdicts ───────────────────────────────────────────────

POLICY = {"minimumSupportedVersion": "1.2.0", "recommendedVersion": "1.4.0", "enforcement": "restrict",
          "storeUrl": "https://apps.apple.com/app/id1", "message": {"en": "Please update"}}


@pytest.mark.parametrize("version,state", [
    ("1.1.9", "update_required"), ("1.2.0", "update_available"), ("1.3.9", "update_available"),
    ("1.4.0", "ok"), ("2.0.0", "ok"), (None, "unknown"), ("latest", "unknown"), ("", "unknown"),
])
def test_native_version_matrix_matches_the_desktop_rules(version, state):
    assert version_state(POLICY, version, mobile=True)["state"] == state


def test_notify_never_requires_an_update():
    assert version_state({**POLICY, "enforcement": "notify"}, "1.0.0", mobile=True)["state"] == "update_available"


def test_runtime_allow_list_judges_an_unlisted_runtime_like_an_old_build():
    p = {**POLICY, "supportedRuntimeVersions": ["2", "3"]}
    assert version_state(p, "1.4.0", "1", mobile=True) | {} == version_state(p, "1.4.0", "1", mobile=True)
    v = version_state(p, "1.4.0", "1", mobile=True)
    assert (v["state"], v["runtimeSupported"]) == ("update_required", False)
    v = version_state(p, "1.4.0", "2", mobile=True)
    assert (v["state"], v["runtimeSupported"]) == ("ok", True)
    v = version_state({**p, "enforcement": "notify"}, "1.4.0", "1", mobile=True)
    assert v["state"] == "update_available"


@pytest.mark.parametrize("runtime", [None, "", "bad runtime!", "x" * 60])
def test_unreported_or_malformed_runtime_never_restricts(runtime):
    p = {**POLICY, "supportedRuntimeVersions": ["2"]}
    v = version_state(p, "1.4.0", runtime, mobile=True)
    assert v["state"] == "ok" and v["runtimeSupported"] is None


def test_unknown_native_version_is_never_restricted_even_with_a_bad_runtime():
    v = version_state({**POLICY, "supportedRuntimeVersions": ["2"]}, None, "1", mobile=True)
    assert v["state"] == "unknown"


def test_no_policy_means_ok_and_no_runtime_opinion():
    v = version_state(None, "0.0.1", "9", mobile=True)
    assert v["state"] == "ok" and v["supportedRuntimeVersions"] is None and v["runtimeSupported"] is None


def test_valid_runtime_alphabet():
    assert valid_runtime("1.0.0") == "1.0.0" and valid_runtime(" 7 ") == "7"
    assert all(valid_runtime(x) is None for x in (None, 5, "", "a b", "a:b", "-x", "x" * 41))


# ── payload ──────────────────────────────────────────────────────────────────


def test_mobile_payload_shape_and_platform_echo():
    g = doc(mobile={"android": POLICY | {"storeUrl": "https://play.google.com/store/apps/details?id=x"}})
    a = cfg(g, platform="android", version="1.0.0", runtime="1")
    assert a["platform"] == "android" and a["version"]["state"] == "update_required"
    assert set(a["features"]) == {f.id for f in cat.features_for("android")}
    assert cfg(g, platform="ios", version="1.0.0")["version"]["state"] == "ok"  # ios has no policy
    assert cfg(g, platform="ios")["platform"] == "ios"
    assert a["ui"]["notice"] is None


def test_etag_differs_by_platform_and_by_runtime_verdict():
    g = doc(mobile={"android": {"supportedRuntimeVersions": ["2"]}, "ios": {"supportedRuntimeVersions": ["2"]}})
    assert etag_for(cfg(g, platform="android")) != etag_for(cfg(g, platform="ios"))
    assert etag_for(cfg(g, platform="android", runtime="2")) != etag_for(cfg(g, platform="android", runtime="1"))
    assert etag_for(cfg(g, platform="android", runtime="2")) == etag_for(cfg(g, platform="android", runtime="2"))


def test_notice_targeting_filters_per_platform_and_never_leaks_the_targeting_key():
    n = {"id": "maint", "severity": "warning", "text": {"en": "Play Store outage"}, "platforms": ["android"]}
    g = doc(ui={"notice": n})
    assert cfg(g, platform="android")["ui"]["notice"] == {"id": "maint", "severity": "warning", "text": {"en": "Play Store outage"}}
    assert cfg(g, platform="ios")["ui"]["notice"] is None
    assert cfg(g, platform="desktop")["ui"]["notice"] is None
    untargeted = doc(ui={"notice": {k: v for k, v in n.items() if k != "platforms"}})
    assert all(cfg(untargeted, platform=p)["ui"]["notice"] for p in ("desktop", "android", "ios"))


# ── diff / impact ────────────────────────────────────────────────────────────


def test_diff_names_platform_and_policy_paths():
    old = parse_document("global", doc())
    new = parse_document("global", doc(
        platforms={"ios": {"killSwitches": ["module.mail"]}},
        mobile={"android": {"minimumSupportedVersion": "1.0.0", "enforcement": "restrict"}},
    ))
    paths = {c["path"] for c in diff(old, new)}
    assert {"platforms.ios.killSwitches.module.mail", "mobile.android.enforcement", "mobile.android.minimumSupportedVersion"} <= paths


def test_high_impact_covers_platform_kills_module_disables_and_mobile_restriction():
    old = parse_document("global", doc())
    new = parse_document("global", doc(
        platforms={"ios": {"killSwitches": ["module.mail"], "features": {"module.chats": {"enabled": False}}}},
        mobile={"android": {"minimumSupportedVersion": "1.0.0", "enforcement": "restrict"}},
    ))
    reasons = high_impact("global", diff(old, new), new)
    joined = " | ".join(reasons)
    assert "emergency kill switch activated: module.mail (global, ios)" in joined
    assert "module disabled: module.chats (global, ios)" in joined
    assert "android version restriction enabled" in joined
    assert "minimum supported android version changed while restriction is enabled" in joined


def test_ordinary_mobile_changes_need_no_confirmation():
    old = parse_document("global", doc())
    new = parse_document("global", doc(
        platforms={"ios": {"features": {"module.chats": {"enabled": True}}}},
        mobile={"ios": {"recommendedVersion": "1.5.0"}},
    ))
    assert high_impact("global", diff(old, new), new) == []


# ── shared golden fixture (also asserted by the TypeScript client) ───────────


def _golden(name):
    return json.loads((CONTRACTS / name).read_text())


@pytest.mark.parametrize("name", ["client-config.android.v1.golden.json", "client-config.ios.v1.golden.json"])
def test_golden_fixture_is_exactly_what_the_server_produces(name):
    g = _golden(name)
    i = g["inputs"]
    body = build_client_config(
        global_doc=i["global"], org_doc=i["organization"], global_version=i["globalVersion"], org_version=i["orgVersion"],
        updated_at=i["updatedAt"], platform=i["platform"], client_version=i["clientVersion"], client_runtime=i["clientRuntime"], now=NOW,
    )
    assert body == g["expected"]["body"]
    assert etag_for(body) == g["expected"]["etag"]
