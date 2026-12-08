"""Desktop OTA remote configuration — pure logic (no database, no network).

Covers the catalogue's integrity, strict schema validation, canonicalisation, diffing, high-impact classification,
PRECEDENCE (global / organisation / kill switch / parent), the version-policy verdict matrix and ETag stability.
"""
from __future__ import annotations

import json
import pathlib
from datetime import datetime, timezone

import pytest

pytest.importorskip("pydantic", reason="auth-svc deps not installed locally; CI installs requirements.txt.")

from app.feature_control import catalogue as cat  # noqa: E402
from app.feature_control.resolve import build_client_config, etag_for, explain_features, version_state  # noqa: E402
from app.feature_control.schema import ConfigValidationError, diff, empty_document, high_impact, parse_document  # noqa: E402
from app.feature_control.versions import compare, parse_version  # noqa: E402

NOW = datetime(2026, 12, 7, 12, 0, tzinfo=timezone.utc)


def doc(**kw):
    return {"schemaVersion": 1, **kw}


def cfg(g=None, o=None, *, version=None, platform="desktop", gv=1, ov=0):
    return build_client_config(
        global_doc=g, org_doc=o, global_version=gv, org_version=ov, updated_at=None,
        platform=platform, client_version=version, now=NOW,
    )


# ── catalogue ────────────────────────────────────────────────────────────────


def test_every_catalogue_id_is_well_formed_unique_and_parents_exist():
    ids = [f.id for f in cat.FEATURES]
    assert len(ids) == len(set(ids))
    for f in cat.FEATURES:
        assert cat.FEATURE_ID_RE.match(f.id), f.id
        assert f.kind in {"module", "feature"}
        assert f.wired_in, f"{f.id} must say where the client honours it"
        if f.parent:
            assert f.parent in cat.FEATURES_BY_ID and cat.FEATURES_BY_ID[f.parent].kind == "module"


def test_critical_surfaces_are_not_registrable():
    # Plan: a kill switch must not silently disable authentication, authorization, audit or other security controls.
    for forbidden in ("auth", "login", "session", "mfa", "settings", "org", "billing", "subscription", "audit", "signout"):
        assert not any(forbidden in f.id.split(".") for f in cat.FEATURES), forbidden


# ── schema ───────────────────────────────────────────────────────────────────


def test_valid_global_document_round_trips_to_canonical_form():
    d = parse_document("global", doc(
        features={"module.mail": {"enabled": False}, "feature.tasks.export": {"enabled": True}},
        killSwitches=["module.members", "feature.mail.external"],
        ui={"dashboardWidgets": {"order": ["statusFlow", "kpis"], "hidden": ["activityPulse"]},
            "notice": {"id": "maint-1", "severity": "warning", "text": {"en": "Maintenance tonight", "fr": "Maintenance"}}},
        desktop={"recommendedVersion": "0.4.0", "minimumSupportedVersion": "0.3.0", "enforcement": "notify"},
        refresh={"ttlSeconds": 600},
    ))
    assert d["killSwitches"] == ["feature.mail.external", "module.members"]  # sorted
    assert d["refresh"] == {"ttlSeconds": 600, "maxStaleSeconds": cat.MAX_STALE_DEFAULT}
    assert parse_document("global", d) == d  # idempotent


@pytest.mark.parametrize("bad", [
    doc(features={"module.unknown": {"enabled": True}}),          # unregistered id
    doc(features={"Module.Mail": {"enabled": True}}),              # malformed id
    doc(features={"module.mail": {"enabled": "true"}}),            # wrong type, strict
    doc(features={"module.mail": {"enabled": 1}}),                 # wrong type, strict
    doc(features={"module.mail": {"enabled": True, "x": 1}}),      # unexpected property
    doc(killSwitches=["module.mail", "module.mail"]),              # duplicate
    doc(killSwitches=["auth.login"]),                               # critical control is not registrable
    doc(unexpected=1),                                              # unexpected top-level key
    {"schemaVersion": 2},                                           # unknown schema version
    {"schemaVersion": "1"},                                         # wrong type
    {},                                                             # missing schemaVersion
    doc(ui={"dashboardWidgets": {"order": ["nope"]}}),
    doc(ui={"dashboardWidgets": {"order": ["kpis", "kpis"]}}),
    doc(ui={"notice": {"id": "x", "severity": "critical", "text": {"en": "a"}}}),
    doc(ui={"notice": {"id": "x", "severity": "info", "text": {"en": "<script>alert(1)</script>"}}}),
    doc(ui={"notice": {"id": "x", "severity": "info", "text": {"fr": "pas d'anglais"}}}),
    doc(ui={"notice": {"id": "x", "severity": "info", "text": {"en": "a" * 281}}}),
    doc(ui={"notice": {"id": "x", "severity": "info", "text": {"en": "ok"}, "expiresAt": "2026-12-08T00:00:00"}}),
    doc(desktop={"minimumSupportedVersion": "2.0.0", "recommendedVersion": "1.0.0"}),
    doc(desktop={"enforcement": "restrict"}),                       # restrict needs a minimum
    doc(desktop={"minimumSupportedVersion": "latest"}),
    doc(desktop={"storeUrl": "http://apps.microsoft.com/detail/x"}),        # not https
    doc(desktop={"storeUrl": "https://evil.example/apps.microsoft.com"}),   # not an allowlisted host
    doc(desktop={"storeUrl": "https://apps.microsoft.com@evil.example/x"}),  # userinfo trick
    doc(refresh={"ttlSeconds": 5}),
    doc(refresh={"ttlSeconds": 3600, "maxStaleSeconds": 3700000}),
    doc(refresh={"ttlSeconds": 86400, "maxStaleSeconds": 3600}),    # stale window shorter than ttl
])
def test_invalid_documents_are_rejected(bad):
    with pytest.raises(ConfigValidationError):
        parse_document("global", bad)


def test_errors_never_echo_the_rejected_value():
    secret = "S3CRET-VALUE-XYZ"
    with pytest.raises(ConfigValidationError) as e:
        parse_document("global", doc(features={"module.mail": {"enabled": secret}}))
    assert secret not in repr(e.value.errors) and secret not in str(e.value)


def test_non_object_documents_rejected():
    for bad in (None, [], "x", 3):
        with pytest.raises(ConfigValidationError):
            parse_document("global", bad)


@pytest.mark.parametrize("key", ["desktop", "refresh"])
def test_organisation_scope_cannot_set_version_or_refresh_policy(key):
    payload = doc(**{key: {"ttlSeconds": 600} if key == "refresh" else {"recommendedVersion": "1.0.0"}})
    with pytest.raises(ConfigValidationError):
        parse_document("organization", payload)
    parse_document("global", payload)  # the same payload is fine at global scope


# ── diff / impact ────────────────────────────────────────────────────────────


def test_diff_reports_added_changed_and_removed_paths():
    old = parse_document("global", doc(features={"module.mail": {"enabled": False}}, killSwitches=["module.tasks"]))
    new = parse_document("global", doc(features={"module.mail": {"enabled": True}, "module.chats": {"enabled": False}}))
    paths = {c["path"]: (c["old"], c["new"]) for c in diff(old, new)}
    assert paths == {
        "features.module.mail": (False, True),
        "features.module.chats": (None, False),
        "killSwitches.module.tasks": (True, None),
    }
    assert diff(old, old) == []
    assert diff(None, empty_document()) == []


def test_high_impact_classification():
    base = empty_document()
    kill = parse_document("global", doc(killSwitches=["module.mail"]))
    assert high_impact("global", diff(base, kill), kill)
    off = parse_document("global", doc(features={"module.mail": {"enabled": False}}))
    assert high_impact("global", diff(base, off), off)
    sub_off = parse_document("global", doc(features={"feature.tasks.export": {"enabled": False}}))
    assert not high_impact("global", diff(base, sub_off), sub_off)  # sub-feature disable is ordinary
    restrict = parse_document("global", doc(desktop={"minimumSupportedVersion": "1.0.0", "enforcement": "restrict"}))
    assert high_impact("global", diff(base, restrict), restrict)
    notify = parse_document("global", doc(desktop={"minimumSupportedVersion": "1.0.0", "enforcement": "notify"}))
    assert not high_impact("global", diff(base, notify), notify)
    lifted = parse_document("global", base)
    assert not high_impact("global", diff(kill, lifted), lifted)  # LIFTING a kill switch needs no confirmation


# ── precedence ───────────────────────────────────────────────────────────────


def enabled(g=None, o=None):
    return {k: v["enabled"] for k, v in explain_features(g, o, "desktop").items()}


def test_defaults_when_no_configuration_exists():
    assert enabled() == {f.id: f.default for f in cat.FEATURES}


def test_global_override_then_organisation_override():
    g = doc(features={"module.mail": {"enabled": False}})
    assert enabled(g)["module.mail"] is False
    # organisation re-enables what global merely switched OFF (a pilot) ...
    assert enabled(g, doc(features={"module.mail": {"enabled": True}}))["module.mail"] is True
    # ... and can disable what global left on.
    assert enabled(None, doc(features={"module.chats": {"enabled": False}}))["module.chats"] is False


def test_global_kill_switch_cannot_be_overridden_by_an_organisation():
    g = doc(killSwitches=["module.mail"])
    o = doc(features={"module.mail": {"enabled": True}})
    res = explain_features(g, o, "desktop")
    assert res["module.mail"] == {"enabled": False, "reason": "kill_switch_global"}


def test_organisation_kill_switch_affects_only_that_organisation():
    o = doc(killSwitches=["module.chats"])
    assert explain_features(None, o, "desktop")["module.chats"] == {"enabled": False, "reason": "kill_switch_organization"}
    assert explain_features(None, None, "desktop")["module.chats"]["enabled"] is True


def test_disabling_a_module_disables_its_subfeatures():
    # feature.mail.external is DEFERRED to V2 (default OFF), so it has to be switched on explicitly for the parent's
    # kill switch to be the thing that turns it off.
    on = {"feature.mail.external": {"enabled": True}}
    res = explain_features(doc(killSwitches=["module.mail"], features=on), None, "desktop")
    assert res["feature.mail.external"] == {"enabled": False, "reason": "parent_disabled"}
    # and the reverse does not hold
    res = explain_features(doc(killSwitches=["feature.mail.external"]), None, "desktop")
    assert res["module.mail"]["enabled"] is True


def test_external_mail_is_deferred_to_v2_off_by_default_and_on_only_when_explicitly_enabled():
    # DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2: registered (so it can be re-enabled without a code change) but OFF.
    assert cat.FEATURES_BY_ID["feature.mail.external"].default is False
    for g, o in ((None, None), (doc(), None), (None, doc())):
        assert explain_features(g, o, "desktop")["feature.mail.external"] == {"enabled": False, "reason": "default"}
    on = doc(features={"feature.mail.external": {"enabled": True}})
    assert explain_features(on, None, "desktop")["feature.mail.external"] == {"enabled": True, "reason": "global"}
    # internal mail (the parent module) is unaffected by the deferral
    assert explain_features(None, None, "desktop")["module.mail"]["enabled"] is True


def test_stored_documents_with_retired_ids_are_read_tolerantly():
    stale = doc(features={"module.removed_long_ago": {"enabled": False}}, killSwitches=["module.also_gone"])
    assert enabled(stale) == {f.id: f.default for f in cat.FEATURES}


def test_unconfigured_platform_gets_no_features():
    assert explain_features(None, None, "web") == {}


def test_critical_failure_isolation_one_bad_value_cannot_flip_others():
    g = doc(features={"module.mail": {"enabled": "yes"}})  # type-invalid stored value: ignored, not trusted
    assert enabled(g)["module.mail"] is True


# ── served payload ───────────────────────────────────────────────────────────


def test_payload_shape_versions_and_defaults():
    body = cfg(None, None, gv=0, ov=0)
    assert body["schemaVersion"] == 1 and body["configVersion"] == 0
    assert body["ttlSeconds"] == cat.TTL_DEFAULT and body["maxStaleSeconds"] == cat.MAX_STALE_DEFAULT
    assert set(body) == {"schemaVersion", "configVersion", "sources", "updatedAt", "ttlSeconds", "maxStaleSeconds",
                         "features", "killSwitches", "ui", "version"}
    assert all(isinstance(v, bool) for v in body["features"].values())
    assert body["ui"]["dashboardWidgets"] == {"order": list(cat.DASHBOARD_WIDGETS), "hidden": []}


def test_config_version_increases_with_any_scope_publish():
    assert cfg(gv=3, ov=0)["configVersion"] == 3
    assert cfg(gv=3, ov=2)["configVersion"] == 5
    assert cfg(gv=4, ov=2)["configVersion"] == 6


def test_kill_switch_list_reports_effective_union():
    body = cfg(doc(killSwitches=["module.mail"]), doc(killSwitches=["module.chats"]))
    assert body["killSwitches"] == ["module.chats", "module.mail"]


def test_widgets_are_complete_and_most_specific_scope_wins():
    g = doc(ui={"dashboardWidgets": {"order": ["statusFlow"], "hidden": ["kpis"]}})
    body = cfg(g)
    assert body["ui"]["dashboardWidgets"]["order"][0] == "statusFlow"
    assert sorted(body["ui"]["dashboardWidgets"]["order"]) == sorted(cat.DASHBOARD_WIDGETS)
    assert body["ui"]["dashboardWidgets"]["hidden"] == ["kpis"]
    o = doc(ui={"dashboardWidgets": {"hidden": ["activityPulse"]}})
    assert cfg(g, o)["ui"]["dashboardWidgets"] == {"order": list(cat.DASHBOARD_WIDGETS), "hidden": ["activityPulse"]}


def test_notice_expires_and_org_notice_overrides_global():
    n = lambda i, exp=None: {"id": i, "severity": "info", "text": {"en": i}, **({"expiresAt": exp} if exp else {})}
    assert cfg(doc(ui={"notice": n("g")}))["ui"]["notice"]["id"] == "g"
    assert cfg(doc(ui={"notice": n("g")}), doc(ui={"notice": n("o")}))["ui"]["notice"]["id"] == "o"
    assert cfg(doc(ui={"notice": n("old", "2026-12-01T00:00:00Z")}))["ui"]["notice"] is None
    assert cfg(doc(ui={"notice": n("new", "2026-12-31T00:00:00Z")}))["ui"]["notice"]["id"] == "new"


def test_etag_is_stable_and_changes_with_content():
    a, b = cfg(None, None), cfg(None, None)
    assert etag_for(a) == etag_for(b)
    assert etag_for(cfg(doc(killSwitches=["module.mail"]))) != etag_for(a)
    assert etag_for(cfg(version="0.1.0")) == etag_for(cfg(version="0.1.0"))
    assert etag_for(a).startswith('"fc1-') and etag_for(a).endswith('"')


# ── version policy ───────────────────────────────────────────────────────────

POLICY = {"recommendedVersion": "0.4.0", "minimumSupportedVersion": "0.3.0", "enforcement": "restrict"}


@pytest.mark.parametrize("client,state", [
    ("0.4.0", "ok"), ("0.4.1", "ok"), ("1.0.0", "ok"), ("0.4.0.0", "ok"),
    ("0.3.27", "update_available"),           # supported but behind recommended: notice only
    ("0.3.0", "update_available"),
    ("0.2.9", "update_required"),             # below minimum under 'restrict'
    ("0.2.9.0", "update_required"),
    (None, "unknown"), ("", "unknown"), ("latest", "unknown"), ("1.2", "unknown"), ("abc.def.ghi", "unknown"),
])
def test_version_verdict_matrix(client, state):
    assert version_state(POLICY, client)["state"] == state


def test_notify_mode_never_restricts_even_below_minimum():
    assert version_state({**POLICY, "enforcement": "notify"}, "0.1.0")["state"] == "update_available"


def test_unknown_version_is_never_restricted_and_no_policy_means_ok():
    assert version_state(POLICY, None)["state"] == "unknown"
    assert version_state(None, "0.0.1")["state"] == "ok"
    assert version_state({}, "0.0.1")["state"] == "ok"


def test_version_block_only_for_desktop_platform():
    assert cfg(doc(desktop=POLICY), version="0.1.0", platform="desktop")["version"]["state"] == "update_required"
    assert cfg(doc(desktop=POLICY), version="0.1.0", platform="web")["version"] is None


def test_org_document_cannot_loosen_version_policy_in_the_served_payload():
    # Even if a malformed stored org document carried `desktop`, resolution only ever reads the GLOBAL one.
    body = cfg(doc(desktop=POLICY), {"schemaVersion": 1, "desktop": {"minimumSupportedVersion": "0.0.1"}}, version="0.2.0")
    assert body["version"]["state"] == "update_required"


def test_version_parsing_and_ordering():
    assert parse_version("0.3.27") == (0, 3, 27, 0)
    assert parse_version("1.2.3.4") == (1, 2, 3, 4)
    assert parse_version("1.2.3-beta.1") == (1, 2, 3, 0)
    for bad in (None, 5, "", "1", "1.2", "v1.2.3", "1.2.3.4.5", "1.2.x", "1..3"):
        assert parse_version(bad) is None, bad
    assert compare(parse_version("0.10.0"), parse_version("0.9.9")) == 1  # numeric, not lexical


# ── contract fixtures shared with the desktop client's tests ────────────────

_CONTRACTS = pathlib.Path(__file__).resolve().parents[3] / "contracts" / "desktop-ota"


def _fixture(name):
    return json.loads((_CONTRACTS / name).read_text())


def test_version_matrix_shared_with_the_client():
    m = _fixture("version-policy.matrix.json")
    for c in m["cases"]:
        assert version_state(m["policy"], c["client"])["state"] == c["state"], c
    for c in m["notifyCases"]:
        assert version_state(m["notifyPolicy"], c["client"])["state"] == c["state"], c
    for c in m["emptyPolicyCases"]:
        assert version_state({}, c["client"])["state"] == c["state"], c


def test_served_payload_matches_the_golden_fixture_the_client_parses():
    f = _fixture("client-config.v1.golden.json")
    i = f["inputs"]
    body = build_client_config(
        global_doc=i["global"], org_doc=i["organization"], global_version=i["globalVersion"], org_version=i["orgVersion"],
        updated_at=i["updatedAt"], platform="desktop", client_version=i["clientVersion"],
        now=datetime.fromisoformat(i["now"].replace("Z", "+00:00")),
    )
    body["etag"] = etag_for(dict((k, v) for k, v in body.items() if k != "etag"))
    assert body == f["expected"]
    # the documents the fixture feeds in are themselves valid under the strict schema
    parse_document("global", i["global"])
    parse_document("organization", i["organization"])
