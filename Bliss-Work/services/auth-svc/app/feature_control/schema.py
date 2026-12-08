"""Validation, canonical form, diffing and impact classification of configuration documents.

Documents are STRICT: unknown keys, wrong types (``"true"`` is not ``true``), unregistered feature ids and
out-of-range values are rejected with a path-qualified error list that never echoes the offending value.

Stored document shape (schemaVersion 1) — every top-level key except ``schemaVersion`` is optional, and an absent
key means "no override at this scope":

    {
      "schemaVersion": 1,
      "features":     { "<registered id>": { "enabled": true|false } },
      "killSwitches": [ "<registered id>", ... ],
      "ui": {
        "dashboardWidgets": { "order": [<widget>...], "hidden": [<widget>...] },
        "notice": { "id": "...", "severity": "info"|"warning", "text": {"en": "..."}, "expiresAt": "...Z" }
      },
      "platforms": {                      # per-platform layer, android/ios only; either scope
        "android": { "features": {...}, "killSwitches": [...] }, "ios": { ... }
      },
      "desktop": { ... }   # GLOBAL scope only
      "mobile":  { "android": { ...version policy... }, "ios": { ... } }   # GLOBAL scope only
      "refresh": { ... }   # GLOBAL scope only
    }
"""
from __future__ import annotations

import re
from datetime import datetime, timezone
from typing import Any, ClassVar, Literal
from urllib.parse import urlparse

from pydantic import BaseModel, ConfigDict, StrictBool, StrictInt, StrictStr, ValidationError, field_validator, model_validator

from . import catalogue as cat
from .versions import compare, parse_version

_LOCALE_RE = re.compile(r"^[a-z]{2,3}(-[A-Za-z0-9]{2,8})?$")
_NOTICE_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]{0,39}$")
_CONTROL_RE = re.compile(r"[\x00-\x1f\x7f-\x9f]")
_STORE_HOSTS = {"apps.microsoft.com", "www.microsoft.com", "microsoft.com"}
# Where a "get the new build" link may point, per platform. Nothing else is ever opened from a served payload.
_STORE_HOSTS_BY_PLATFORM = {
    "desktop": _STORE_HOSTS,
    "android": {"play.google.com"},
    "ios": {"apps.apple.com", "itunes.apple.com"},
}
_RUNTIME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$")
_MAX_TEXT = 280
_PLATFORM_PATH = re.compile(r"^platforms\.(android|ios)\.(.+)$")


class ConfigValidationError(Exception):
    """``errors`` is a list of ``{"path": "features.module.mail", "message": "..."}`` — never the rejected value."""

    def __init__(self, errors: list[dict[str, str]]):
        super().__init__("; ".join(f"{e['path']}: {e['message']}" for e in errors[:5]))
        self.errors = errors


def _strict() -> ConfigDict:
    return ConfigDict(extra="forbid", strict=True)


def _check_localized(value: dict[str, str] | None, what: str) -> dict[str, str] | None:
    if value is None:
        return None
    if not value or len(value) > 12:
        raise ValueError(f"{what} must carry 1-12 locales")
    if "en" not in value:
        raise ValueError(f"{what} requires an 'en' entry (the fallback)")
    for locale, text in value.items():
        if not _LOCALE_RE.match(locale):
            raise ValueError(f"{what} has an invalid locale key")
        if not isinstance(text, str) or not (1 <= len(text.strip()) <= _MAX_TEXT):
            raise ValueError(f"{what} text must be 1-{_MAX_TEXT} characters")
        if _CONTROL_RE.search(text):
            raise ValueError(f"{what} must not contain control characters")
        if "<" in text or ">" in text:
            raise ValueError(f"{what} is plain text: '<' and '>' are not allowed")
    return {k: v.strip() for k, v in sorted(value.items())}


class FeatureOverride(BaseModel):
    model_config = _strict()
    enabled: StrictBool


class DashboardWidgets(BaseModel):
    model_config = _strict()
    order: list[StrictStr] = []
    hidden: list[StrictStr] = []

    @field_validator("order", "hidden")
    @classmethod
    def _known_unique(cls, v: list[str]) -> list[str]:
        if len(set(v)) != len(v):
            raise ValueError("duplicate widget id")
        unknown = [w for w in v if w not in cat.DASHBOARD_WIDGETS]
        if unknown:
            raise ValueError("unknown widget id")
        return v


class Notice(BaseModel):
    model_config = _strict()
    id: StrictStr
    severity: Literal["info", "warning"]
    text: dict[StrictStr, StrictStr]
    expiresAt: StrictStr | None = None
    # Optional targeting: absent = every platform. Lets an operator announce a Play-Store-only outage without
    # showing it to desktop users.
    platforms: list[StrictStr] | None = None

    @field_validator("platforms")
    @classmethod
    def _platforms(cls, v: list[str] | None) -> list[str] | None:
        if v is None:
            return None
        if not v or len(set(v)) != len(v) or any(p not in cat.TARGET_PLATFORMS for p in v):
            raise ValueError(f"platforms must be a non-empty, duplicate-free subset of {list(cat.TARGET_PLATFORMS)}")
        return v

    @field_validator("id")
    @classmethod
    def _id(cls, v: str) -> str:
        if not _NOTICE_ID_RE.match(v):
            raise ValueError("notice id must be 1-40 chars of a-z 0-9 _ -")
        return v

    @field_validator("text")
    @classmethod
    def _text(cls, v: dict[str, str]) -> dict[str, str]:
        return _check_localized(v, "notice text") or {}

    @field_validator("expiresAt")
    @classmethod
    def _expires(cls, v: str | None) -> str | None:
        if v is None:
            return None
        return normalize_instant(v)


class Ui(BaseModel):
    model_config = _strict()
    dashboardWidgets: DashboardWidgets | None = None
    notice: Notice | None = None


class DesktopPolicy(BaseModel):
    model_config = _strict()
    # Which store hosts `storeUrl` may name. Subclasses override it (a ClassVar is not a model field).
    _platform_key: ClassVar[str] = "desktop"
    recommendedVersion: StrictStr | None = None
    minimumSupportedVersion: StrictStr | None = None
    enforcement: Literal["notify", "restrict"] = "notify"
    storeUrl: StrictStr | None = None
    message: dict[StrictStr, StrictStr] | None = None

    @field_validator("recommendedVersion", "minimumSupportedVersion")
    @classmethod
    def _version(cls, v: str | None) -> str | None:
        if v is None:
            return None
        if parse_version(v) is None:
            raise ValueError("must look like 1.2.3 (or 1.2.3.0)")
        return v.strip()

    @field_validator("storeUrl")
    @classmethod
    def _store(cls, v: str | None) -> str | None:
        if v is None:
            return None
        if len(v) > 200:
            raise ValueError("too long")
        u = urlparse(v)
        hosts = _STORE_HOSTS_BY_PLATFORM[cls._platform_key]
        if u.scheme != "https" or u.hostname not in hosts or u.username or u.password or u.port:
            raise ValueError("must be an https link to " + " or ".join(sorted(hosts)))
        return v

    @field_validator("message")
    @classmethod
    def _message(cls, v: dict[str, str] | None) -> dict[str, str] | None:
        return _check_localized(v, "message")

    @model_validator(mode="after")
    def _consistent(self) -> "DesktopPolicy":
        rec = parse_version(self.recommendedVersion) if self.recommendedVersion else None
        mn = parse_version(self.minimumSupportedVersion) if self.minimumSupportedVersion else None
        if rec and mn and compare(mn, rec) > 0:
            raise ValueError("minimumSupportedVersion must not exceed recommendedVersion")
        if self.enforcement == "restrict" and not mn:
            raise ValueError("enforcement 'restrict' requires minimumSupportedVersion")
        return self


class _MobilePolicy(DesktopPolicy):
    """Native-build policy for one mobile platform. ``minimumSupportedVersion`` / ``recommendedVersion`` are NATIVE
    application versions (Android versionName / iOS CFBundleShortVersionString), never the EAS update id.
    ``supportedRuntimeVersions`` is an optional allow-list of Expo runtime versions: a binary whose runtime is not
    listed is treated like one below the minimum. Absent = every runtime is acceptable (the common case)."""

    supportedRuntimeVersions: list[StrictStr] | None = None

    @field_validator("supportedRuntimeVersions")
    @classmethod
    def _runtimes(cls, v: list[str] | None) -> list[str] | None:
        if v is None:
            return None
        if not v or len(v) > 20 or len(set(v)) != len(v) or any(not _RUNTIME_RE.match(r) for r in v):
            raise ValueError("supportedRuntimeVersions must be 1-20 distinct runtime version strings")
        return v


class AndroidPolicy(_MobilePolicy):
    _platform_key: ClassVar[str] = "android"


class IosPolicy(_MobilePolicy):
    _platform_key: ClassVar[str] = "ios"


class MobilePolicies(BaseModel):
    model_config = _strict()
    android: AndroidPolicy | None = None
    ios: IosPolicy | None = None


class Refresh(BaseModel):
    model_config = _strict()
    ttlSeconds: StrictInt = cat.TTL_DEFAULT
    maxStaleSeconds: StrictInt = cat.MAX_STALE_DEFAULT

    @model_validator(mode="after")
    def _bounds(self) -> "Refresh":
        if not cat.TTL_MIN <= self.ttlSeconds <= cat.TTL_MAX:
            raise ValueError(f"ttlSeconds must be {cat.TTL_MIN}-{cat.TTL_MAX}")
        if not cat.MAX_STALE_MIN <= self.maxStaleSeconds <= cat.MAX_STALE_MAX:
            raise ValueError(f"maxStaleSeconds must be {cat.MAX_STALE_MIN}-{cat.MAX_STALE_MAX}")
        if self.maxStaleSeconds < self.ttlSeconds:
            raise ValueError("maxStaleSeconds must be >= ttlSeconds")
        return self


class _FeatureSet(BaseModel):
    model_config = _strict()
    features: dict[StrictStr, FeatureOverride] = {}
    killSwitches: list[StrictStr] = []

    @field_validator("features")
    @classmethod
    def _features(cls, v: dict[str, FeatureOverride]) -> dict[str, FeatureOverride]:
        for fid in v:
            if not cat.FEATURE_ID_RE.match(fid) or not cat.is_registered(fid):
                raise ValueError("unregistered feature id")
        return v

    @field_validator("killSwitches")
    @classmethod
    def _kills(cls, v: list[str]) -> list[str]:
        if len(set(v)) != len(v):
            raise ValueError("duplicate kill switch")
        for fid in v:
            if not cat.FEATURE_ID_RE.match(fid) or not cat.is_registered(fid):
                raise ValueError("unregistered feature id")
        return v


class PlatformLayer(_FeatureSet):
    """Features / kill switches that apply to ONE platform only, on top of the scope's general ones."""


class PlatformLayers(BaseModel):
    model_config = _strict()
    android: PlatformLayer | None = None
    ios: PlatformLayer | None = None

    @model_validator(mode="after")
    def _ids_exist_on_platform(self) -> "PlatformLayers":
        # A feature that is not registered for a platform is a control that does nothing there: refuse it, so the
        # admin console cannot publish a no-op that looks like a safety measure.
        for plat in cat.MOBILE_PLATFORMS:
            layer = getattr(self, plat)
            if layer is None:
                continue
            ids = set(layer.features) | set(layer.killSwitches)
            if any(plat not in cat.FEATURES_BY_ID[f].platforms for f in ids):
                raise ValueError(f"feature id is not registered for {plat}")
        return self


class OrgDocument(_FeatureSet):
    schemaVersion: StrictInt
    ui: Ui | None = None
    platforms: PlatformLayers | None = None

    @field_validator("schemaVersion")
    @classmethod
    def _schema(cls, v: int) -> int:
        if v not in cat.SUPPORTED_SCHEMAS:
            raise ValueError(f"unsupported schemaVersion (supported: {list(cat.SUPPORTED_SCHEMAS)})")
        return v


class GlobalDocument(OrgDocument):
    desktop: DesktopPolicy | None = None
    mobile: MobilePolicies | None = None
    refresh: Refresh | None = None


def normalize_instant(value: str) -> str:
    """ISO-8601 with an explicit offset -> ``YYYY-MM-DDTHH:MM:SSZ`` (UTC). A naive time is ambiguous, so refused."""
    try:
        dt = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError as exc:
        raise ValueError("must be an ISO-8601 timestamp") from exc
    if dt.tzinfo is None:
        raise ValueError("must include a time zone offset (use Z for UTC)")
    return dt.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _path(loc: tuple[Any, ...]) -> str:
    return ".".join(str(p) for p in loc) or "(document)"


def empty_document() -> dict[str, Any]:
    return {"schemaVersion": cat.SCHEMA_VERSION}


def parse_document(scope_type: str, raw: object) -> dict[str, Any]:
    """Validate ``raw`` for ``scope_type`` ('global'|'organization') and return its CANONICAL dict.

    Raises ConfigValidationError. Canonical = exactly what is stored and diffed: defaults dropped, lists sorted
    where order carries no meaning, keys ordered, no ``None`` values.
    """
    if not isinstance(raw, dict):
        raise ConfigValidationError([{"path": "(document)", "message": "must be a JSON object"}])
    model_cls = GlobalDocument if scope_type == "global" else OrgDocument
    try:
        model = model_cls.model_validate(raw)
    except ValidationError as exc:
        errs = []
        for e in exc.errors():
            msg = str(e.get("msg", "invalid")).removeprefix("Value error, ")
            errs.append({"path": _path(e["loc"]), "message": msg})
        raise ConfigValidationError(errs) from None
    return canonicalize(model)


def canonicalize(model: OrgDocument) -> dict[str, Any]:
    out: dict[str, Any] = {"schemaVersion": model.schemaVersion}
    if model.features:
        out["features"] = {fid: {"enabled": model.features[fid].enabled} for fid in sorted(model.features)}
    if model.killSwitches:
        out["killSwitches"] = sorted(model.killSwitches)
    if model.ui:
        ui: dict[str, Any] = {}
        w = model.ui.dashboardWidgets
        if w and (w.order or w.hidden):
            dw: dict[str, Any] = {}
            if w.order:
                dw["order"] = list(w.order)
            if w.hidden:
                dw["hidden"] = sorted(w.hidden)
            ui["dashboardWidgets"] = dw
        if model.ui.notice:
            n = model.ui.notice
            notice: dict[str, Any] = {"id": n.id, "severity": n.severity, "text": dict(sorted(n.text.items()))}
            if n.expiresAt:
                notice["expiresAt"] = n.expiresAt
            if n.platforms:
                notice["platforms"] = sorted(n.platforms)
            ui["notice"] = notice
        if ui:
            out["ui"] = ui
    if model.platforms:
        layers: dict[str, Any] = {}
        for plat in cat.MOBILE_PLATFORMS:
            layer = getattr(model.platforms, plat)
            if layer is None:
                continue
            entry: dict[str, Any] = {}
            if layer.features:
                entry["features"] = {fid: {"enabled": layer.features[fid].enabled} for fid in sorted(layer.features)}
            if layer.killSwitches:
                entry["killSwitches"] = sorted(layer.killSwitches)
            if entry:
                layers[plat] = entry
        if layers:
            out["platforms"] = layers
    if isinstance(model, GlobalDocument):
        if model.mobile:
            mob: dict[str, Any] = {}
            for plat in cat.MOBILE_PLATFORMS:
                pol = getattr(model.mobile, plat)
                if pol is None:
                    continue
                entry = {"enforcement": pol.enforcement}
                for key in ("recommendedVersion", "minimumSupportedVersion", "storeUrl"):
                    val = getattr(pol, key)
                    if val:
                        entry[key] = val
                if pol.message:
                    entry["message"] = dict(sorted(pol.message.items()))
                if pol.supportedRuntimeVersions:
                    entry["supportedRuntimeVersions"] = sorted(pol.supportedRuntimeVersions)
                mob[plat] = entry
            if mob:
                out["mobile"] = mob
        if model.desktop:
            d = model.desktop
            desktop: dict[str, Any] = {"enforcement": d.enforcement}
            for key in ("recommendedVersion", "minimumSupportedVersion", "storeUrl"):
                val = getattr(d, key)
                if val:
                    desktop[key] = val
            if d.message:
                desktop["message"] = dict(sorted(d.message.items()))
            out["desktop"] = desktop
        if model.refresh:
            out["refresh"] = {"ttlSeconds": model.refresh.ttlSeconds, "maxStaleSeconds": model.refresh.maxStaleSeconds}
    return out


# ── diff + impact ────────────────────────────────────────────────────────────


def flatten(doc: dict[str, Any] | None) -> dict[str, Any]:
    """Path -> value, one entry per independently-changeable setting."""
    flat: dict[str, Any] = {}
    doc = doc or {}
    for fid, ov in (doc.get("features") or {}).items():
        flat[f"features.{fid}"] = ov.get("enabled")
    for fid in doc.get("killSwitches") or []:
        flat[f"killSwitches.{fid}"] = True
    ui = doc.get("ui") or {}
    dw = ui.get("dashboardWidgets") or {}
    if "order" in dw:
        flat["ui.dashboardWidgets.order"] = list(dw["order"])
    if "hidden" in dw:
        flat["ui.dashboardWidgets.hidden"] = list(dw["hidden"])
    if "notice" in ui:
        flat["ui.notice"] = ui["notice"]
    for plat, layer in (doc.get("platforms") or {}).items():
        for fid, ov in (layer.get("features") or {}).items():
            flat[f"platforms.{plat}.features.{fid}"] = ov.get("enabled")
        for fid in layer.get("killSwitches") or []:
            flat[f"platforms.{plat}.killSwitches.{fid}"] = True
    for key, val in (doc.get("desktop") or {}).items():
        flat[f"desktop.{key}"] = val
    for plat, pol in (doc.get("mobile") or {}).items():
        for key, val in pol.items():
            flat[f"mobile.{plat}.{key}"] = val
    for key, val in (doc.get("refresh") or {}).items():
        flat[f"refresh.{key}"] = val
    return flat


def diff(old: dict[str, Any] | None, new: dict[str, Any] | None) -> list[dict[str, Any]]:
    a, b = flatten(old), flatten(new)
    changes = []
    for path in sorted(set(a) | set(b)):
        if a.get(path) != b.get(path) or (path in a) != (path in b):
            changes.append({"path": path, "old": a.get(path), "new": b.get(path)})
    return changes


def high_impact(scope_type: str, changes: list[dict[str, Any]], new_doc: dict[str, Any]) -> list[str]:
    """Reasons a change needs explicit confirmation (``confirmHighImpact``). Empty = ordinary change."""
    reasons: list[str] = []
    enforcement = (new_doc.get("desktop") or {}).get("enforcement")
    for c in changes:
        path, old, new = c["path"], c["old"], c["new"]
        plat = ""
        m = _PLATFORM_PATH.match(path)
        if m:  # platforms.<p>.<rest>  ->  judge <rest>, remember where it applies
            plat, path = m.group(1), m.group(2)
        label = f"{scope_type}, {plat}" if plat else scope_type
        if path.startswith("killSwitches.") and new is True and old is None:
            reasons.append(f"emergency kill switch activated: {path.removeprefix('killSwitches.')} ({label})")
        elif path.startswith("features.module.") and new is False and old is not False:
            reasons.append(f"module disabled: {path.removeprefix('features.')} ({label})")
        elif path == "desktop.enforcement" and new == "restrict" and old != "restrict":
            reasons.append("desktop version restriction enabled (clients below the minimum are blocked)")
        elif path == "desktop.minimumSupportedVersion" and enforcement == "restrict":
            reasons.append("minimum supported desktop version changed while restriction is enabled")
        else:
            mm = re.match(r"^mobile\.(android|ios)\.(\w+)$", c["path"])
            if not mm:
                continue
            mplat, key = mm.groups()
            menf = ((new_doc.get("mobile") or {}).get(mplat) or {}).get("enforcement")
            if key == "enforcement" and new == "restrict" and old != "restrict":
                reasons.append(f"{mplat} version restriction enabled (builds below the minimum are blocked)")
            elif key == "minimumSupportedVersion" and menf == "restrict":
                reasons.append(f"minimum supported {mplat} version changed while restriction is enabled")
            elif key == "supportedRuntimeVersions" and menf == "restrict":
                reasons.append(f"supported {mplat} runtime versions changed while restriction is enabled")
    return reasons
