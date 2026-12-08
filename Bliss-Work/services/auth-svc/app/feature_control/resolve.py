"""Pure resolution: (global document, organisation document, caller facts) -> the effective client configuration.

No I/O, no clock reads except through ``now`` — everything here is unit-tested without a database.

PRECEDENCE, per registered feature (later wins, except a kill switch which wins over everything):
    1. catalogue default
    2. global override                     features.<id>.enabled
    3. global PLATFORM override            platforms.<android|ios>.features.<id>.enabled   (mobile clients only)
    4. organisation override               features.<id>.enabled   (may re-enable what global merely switched OFF)
    5. organisation PLATFORM override      platforms.<android|ios>.features.<id>.enabled   (mobile clients only)
    6. kill switch — global, global platform, organisation, organisation platform -> disabled. A GLOBAL kill cannot be
       re-enabled by an organisation: it is the hard floor.
    7. parent module disabled                                                          -> disabled
The organisation document cannot carry ``desktop``, ``mobile`` or ``refresh`` (schema.OrgDocument forbids it), so an
organisation can never loosen a version policy or the refresh policy. Desktop clients never read the ``platforms``
layers, so a document written for mobile cannot change what a desktop client is served.

Stored documents are read TOLERANTLY: an id that has since left the catalogue is ignored rather than failing the
read, because a config read that 500s is worse than one that skips a stale key.
"""
from __future__ import annotations

import hashlib
import json
from datetime import datetime, timezone
from typing import Any

from . import catalogue as cat
from .versions import compare, parse_version, valid_runtime


def _overrides(doc: dict[str, Any] | None) -> dict[str, bool]:
    out: dict[str, bool] = {}
    for fid, ov in ((doc or {}).get("features") or {}).items():
        if cat.is_registered(fid) and isinstance(ov, dict) and isinstance(ov.get("enabled"), bool):
            out[fid] = ov["enabled"]
    return out


def _kills(doc: dict[str, Any] | None) -> set[str]:
    return {f for f in ((doc or {}).get("killSwitches") or []) if cat.is_registered(f)}


def _layer(doc: dict[str, Any] | None, platform: str) -> dict[str, Any] | None:
    """The per-platform layer of a document — only mobile platforms have one."""
    if platform not in cat.MOBILE_PLATFORMS:
        return None
    layer = ((doc or {}).get("platforms") or {}).get(platform)
    return layer if isinstance(layer, dict) else None


def explain_features(
    global_doc: dict[str, Any] | None, org_doc: dict[str, Any] | None, platform: str
) -> dict[str, dict[str, Any]]:
    """Per feature: ``{"enabled": bool, "reason": str}`` — the admin console's 'why is this off' answer."""
    g, o = _overrides(global_doc), _overrides(org_doc)
    gk, ok = _kills(global_doc), _kills(org_doc)
    gp, op = _overrides(_layer(global_doc, platform)), _overrides(_layer(org_doc, platform))
    gpk, opk = _kills(_layer(global_doc, platform)), _kills(_layer(org_doc, platform))
    result: dict[str, dict[str, Any]] = {}

    def decide(fid: str) -> dict[str, Any]:
        if fid in result:
            return result[fid]
        f = cat.FEATURES_BY_ID[fid]
        enabled, reason = f.default, "default"
        if fid in g:
            enabled, reason = g[fid], "global"
        if fid in gp:
            enabled, reason = gp[fid], "global_platform"
        if fid in o:
            enabled, reason = o[fid], "organization"
        if fid in op:
            enabled, reason = op[fid], "organization_platform"
        if fid in gk:
            enabled, reason = False, "kill_switch_global"
        elif fid in gpk:
            enabled, reason = False, "kill_switch_global_platform"
        elif fid in ok:
            enabled, reason = False, "kill_switch_organization"
        elif fid in opk:
            enabled, reason = False, "kill_switch_organization_platform"
        if enabled and f.parent and not decide(f.parent)["enabled"]:
            enabled, reason = False, "parent_disabled"
        result[fid] = {"enabled": enabled, "reason": reason}
        return result[fid]

    for f in cat.features_for(platform):
        decide(f.id)
    return {f.id: result[f.id] for f in cat.features_for(platform)}


def _widgets(global_doc: dict[str, Any] | None, org_doc: dict[str, Any] | None) -> dict[str, list[str]]:
    """The most specific scope that defines ``dashboardWidgets`` supplies it wholesale; the result is COMPLETE
    (every known widget appears in ``order``) so a client never has to guess where an unlisted widget goes."""
    chosen: dict[str, Any] = {}
    for doc in (global_doc, org_doc):
        dw = ((doc or {}).get("ui") or {}).get("dashboardWidgets")
        if dw:
            chosen = dw
    listed = [w for w in chosen.get("order", []) if w in cat.DASHBOARD_WIDGETS]
    order = listed + [w for w in cat.DASHBOARD_WIDGETS if w not in listed]
    hidden = sorted(w for w in chosen.get("hidden", []) if w in cat.DASHBOARD_WIDGETS)
    return {"order": order, "hidden": hidden}


def _notice(
    global_doc: dict[str, Any] | None, org_doc: dict[str, Any] | None, now: datetime, platform: str = "desktop"
) -> dict[str, Any] | None:
    notice = None
    for doc in (global_doc, org_doc):
        n = ((doc or {}).get("ui") or {}).get("notice")
        if n:
            notice = n
    if not notice:
        return None
    targets = notice.get("platforms")
    if targets and platform not in targets:
        return None  # addressed to other platforms; the `platforms` key itself is never sent to a client
    exp = notice.get("expiresAt")
    if exp:
        try:
            if datetime.fromisoformat(exp.replace("Z", "+00:00")) <= now:
                return None
        except ValueError:
            return None
    out = {"id": notice["id"], "severity": notice["severity"], "text": dict(notice["text"])}
    if exp:
        out["expiresAt"] = exp
    return out


def version_state(
    policy: dict[str, Any] | None, client_version: str | None, client_runtime: str | None = None, *, mobile: bool = False
) -> dict[str, Any]:
    """The version verdict (desktop, or a mobile platform when ``mobile``).

    state:  "unknown"          the client sent no/unparseable version — NEVER restricted (a mass-lockout guard)
            "ok"               at or above recommended (or no policy)
            "update_available" below recommended, or below minimum while enforcement is 'notify'
            "update_required"  below minimum AND enforcement is 'restrict'

    Mobile adds an optional runtime allow-list (``supportedRuntimeVersions``): a binary whose Expo runtime is NOT on
    it is judged exactly like one below the minimum. A runtime the client did not report is "unknown" and never
    restricts, for the same mass-lockout reason as an unparseable version.
    """
    policy = policy or {}
    rec_s, min_s = policy.get("recommendedVersion"), policy.get("minimumSupportedVersion")
    enforcement = policy.get("enforcement", "notify")
    block: dict[str, Any] = {
        "state": "ok",
        "recommended": rec_s,
        "minimum": min_s,
        "enforcement": enforcement,
        "message": policy.get("message"),
        "storeUrl": policy.get("storeUrl"),
    }
    runtime_ok: bool | None = None
    if mobile:
        allowed = policy.get("supportedRuntimeVersions")
        block["supportedRuntimeVersions"] = list(allowed) if allowed else None
        runtime = valid_runtime(client_runtime)
        if allowed and runtime:
            runtime_ok = runtime in allowed
        block["runtimeSupported"] = runtime_ok
    client = parse_version(client_version)
    if client is None:
        block["state"] = "unknown"
        return block
    rec, mn = parse_version(rec_s), parse_version(min_s)
    if (mn and compare(client, mn) < 0) or runtime_ok is False:
        block["state"] = "update_required" if enforcement == "restrict" else "update_available"
    elif rec and compare(client, rec) < 0:
        block["state"] = "update_available"
    return block


def build_client_config(
    *,
    global_doc: dict[str, Any] | None,
    org_doc: dict[str, Any] | None,
    global_version: int,
    org_version: int,
    updated_at: str | None,
    platform: str,
    client_version: str | None,
    client_runtime: str | None = None,
    now: datetime | None = None,
) -> dict[str, Any]:
    """The schemaVersion-1 body served by GET /config/client. Booleans only for features; see DESKTOP_OTA_API_CONTRACT."""
    now = now or datetime.now(timezone.utc)
    detail = explain_features(global_doc, org_doc, platform)
    refresh = (global_doc or {}).get("refresh") or {}
    kills = sorted(
        (
            _kills(global_doc)
            | _kills(org_doc)
            | _kills(_layer(global_doc, platform))
            | _kills(_layer(org_doc, platform))
        )
        & set(detail)
    )
    mobile = platform in cat.MOBILE_PLATFORMS
    if platform == "desktop":
        version = version_state((global_doc or {}).get("desktop"), client_version)
    elif mobile:
        version = version_state(((global_doc or {}).get("mobile") or {}).get(platform), client_version, client_runtime, mobile=True)
    else:
        version = None
    body = {
        "schemaVersion": cat.SCHEMA_VERSION,
        # Strictly increases on ANY publish that affects this caller (each publish bumps exactly one scope), so a
        # client can order two payloads for the same organisation by this number alone.
        "configVersion": global_version + org_version,
        "sources": {"global": global_version, "organization": org_version},
        "updatedAt": updated_at,
        "ttlSeconds": refresh.get("ttlSeconds", cat.TTL_DEFAULT),
        "maxStaleSeconds": refresh.get("maxStaleSeconds", cat.MAX_STALE_DEFAULT),
        "features": {fid: d["enabled"] for fid, d in detail.items()},
        "killSwitches": kills,
        "ui": {"dashboardWidgets": _widgets(global_doc, org_doc), "notice": _notice(global_doc, org_doc, now, platform)},
        "version": version,
    }
    if mobile:
        # Only mobile bodies carry this, so the desktop body (and its ETag) is byte-identical to before.
        body["platform"] = platform
    return body


def etag_for(body: dict[str, Any]) -> str:
    """Strong validator over the exact body. Changes iff the content a client would act on changes."""
    raw = json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()
    return '"fc1-' + hashlib.sha256(raw).hexdigest()[:32] + '"'
