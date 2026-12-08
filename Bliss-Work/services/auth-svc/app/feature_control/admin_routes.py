"""Platform-admin API for remote configuration: /admin/v1/feature-control/*.

AUTHORIZATION: every route needs a verified ``super_admin`` token (the operator credential minted only by
routes/super_admin.py) AND a role permission — ``features:view`` for reads, ``features:manage`` for writes. An
ordinary organisation administrator, owner or member is refused by the same verified-JWT path as an anonymous
caller; organisation scope is something the PLATFORM operator edits for an org, never something an org admin edits
for themselves.

AUDIT: every successful write appends to the hash-chained ``admin_audit_log`` in the same transaction as the revision
(store.publish) and the revision row keeps the audit id. Rejected attempts (validation, stale base, missing
confirmation) write nothing but are logged with the actor.
"""
from __future__ import annotations

import uuid
from typing import Annotated, Any, Literal

from fastapi import APIRouter, Depends, HTTPException, Query, status
from pydantic import BaseModel, ConfigDict, Field
from sqlalchemy import text

from ..admin.routes import auth_db, require_permission
from ..logging_config import log
from ..security.auth_dep import Principal
from . import catalogue as cat
from . import store
from .resolve import build_client_config, explain_features
from .schema import ConfigValidationError, empty_document, parse_document
from .versions import parse_version

router = APIRouter(prefix="/admin/v1/feature-control", tags=["admin-feature-control"])

ViewDep = Annotated[Principal, Depends(require_permission("features:view"))]
ManageDep = Annotated[Principal, Depends(require_permission("features:manage"))]

Scope = Literal["global", "organization"]


class _Body(BaseModel):
    model_config = ConfigDict(extra="forbid")


class PreviewBody(_Body):
    scope: Scope
    orgId: str | None = None
    document: dict[str, Any]
    # Organisation whose EFFECTIVE configuration the preview should also show (global scope only).
    previewOrgId: str | None = None


class PublishBody(_Body):
    scope: Scope
    orgId: str | None = None
    document: dict[str, Any]
    baseVersion: int = Field(ge=0)
    reason: str = Field(min_length=1, max_length=500)
    confirmHighImpact: bool = False


class KillSwitchBody(_Body):
    scope: Scope
    orgId: str | None = None
    feature: str = Field(min_length=3, max_length=64)
    active: bool
    baseVersion: int = Field(ge=0)
    reason: str = Field(min_length=1, max_length=500)
    confirmHighImpact: bool = False


class RollbackBody(_Body):
    scope: Scope
    orgId: str | None = None
    targetVersion: int = Field(ge=1)
    baseVersion: int = Field(ge=0)
    reason: str = Field(min_length=1, max_length=500)
    confirmHighImpact: bool = False


def _org(scope: str, org_id: str | None) -> str | None:
    """Normalise/validate the (scope, orgId) pair. Global must NOT carry an org; organization MUST."""
    if scope == "global":
        if org_id:
            raise HTTPException(status.HTTP_400_BAD_REQUEST, "orgId must be omitted for global scope")
        return None
    if not org_id:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "orgId is required for organization scope")
    try:
        return str(uuid.UUID(org_id))
    except ValueError:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "orgId must be a UUID") from None


def _fail(exc: Exception, principal: Principal, op: str) -> HTTPException:
    """Map a domain error to the canonical HTTP shape, and log the rejected attempt with the actor."""
    log.info("feature_control_rejected", op=op, actor=principal.user_id, error=type(exc).__name__)
    if isinstance(exc, ConfigValidationError):
        return HTTPException(
            422,
            {"code": "invalid_configuration", "message": "configuration rejected", "errors": exc.errors},
        )
    if isinstance(exc, store.StaleBaseVersion):
        return HTTPException(
            status.HTTP_409_CONFLICT,
            {
                "code": "stale_base_version",
                "message": "the configuration changed since you loaded it; reload and re-apply",
                "currentVersion": exc.current,
            },
        )
    if isinstance(exc, store.ConfirmationRequired):
        return HTTPException(
            status.HTTP_409_CONFLICT,
            {
                "code": "confirmation_required",
                "message": "this is a high-impact change; resend with confirmHighImpact=true",
                "highImpact": exc.reasons,
            },
        )
    if isinstance(exc, store.NoChange):
        return HTTPException(
            status.HTTP_409_CONFLICT, {"code": "no_change", "message": "the document is identical to the current one"}
        )
    if isinstance(exc, store.OrgNotFound):
        return HTTPException(status.HTTP_404_NOT_FOUND, "organization not found")
    if isinstance(exc, store.RevisionNotFound):
        return HTTPException(status.HTTP_404_NOT_FOUND, "revision not found")
    raise exc


@router.get("/catalogue")
async def get_catalogue(_: ViewDep) -> dict[str, Any]:
    """What may be configured, and the limits writes are validated against."""
    return {
        "schemaVersion": cat.SCHEMA_VERSION,
        "platforms": list(cat.PLATFORMS),
        "features": [
            {
                "id": f.id,
                "kind": f.kind,
                "description": f.description,
                "default": f.default,
                "failClosed": f.fail_closed,
                "parent": f.parent,
                "platforms": list(f.platforms),
                "wiredIn": f.wired_in,
                "wiredInMobile": f.wired_in_mobile,
            }
            for f in cat.FEATURES
        ],
        "dashboardWidgets": list(cat.DASHBOARD_WIDGETS),
        "limits": {
            "ttlSeconds": [cat.TTL_MIN, cat.TTL_MAX],
            "maxStaleSeconds": [cat.MAX_STALE_MIN, cat.MAX_STALE_MAX],
            "noticeSeverities": list(cat.NOTICE_SEVERITIES),
            "enforcementModes": list(cat.ENFORCEMENT_MODES),
        },
    }


@router.get("/config")
async def get_config(
    principal: ViewDep, scope: Scope = Query(...), orgId: str | None = Query(None)
) -> dict[str, Any]:
    org_id = _org(scope, orgId)
    async with auth_db() as conn:
        if scope == "organization":
            try:
                await store.require_org(conn, org_id)  # type: ignore[arg-type]
            except store.OrgNotFound as exc:
                raise _fail(exc, principal, "config") from None
        head = await store.latest(conn, scope, org_id)
    return {
        "scope": scope,
        "orgId": org_id,
        "version": head.version if head else 0,
        "document": head.document if head else empty_document(),
        "updatedAt": head.created_at.isoformat() if head else None,
        "lastChange": head.public() if head else None,
    }


@router.get("/effective")
async def get_effective(
    _: ViewDep,
    orgId: str = Query(...),
    platform: str = Query("desktop"),
    version: str | None = Query(None, max_length=40),
    runtime: str | None = Query(None, max_length=40),
) -> dict[str, Any]:
    """Exactly what that organisation's desktop clients are served, plus WHY each feature has its value."""
    org_id = _org("organization", orgId)
    if platform not in cat.PLATFORMS:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "unknown platform")
    async with auth_db() as conn:
        await store.require_org(conn, org_id)  # type: ignore[arg-type]
        g, o = await store.current_pair(conn, org_id)  # type: ignore[arg-type]
    gd, od = (g.document if g else None), (o.document if o else None)
    served = build_client_config(
        global_doc=gd,
        org_doc=od,
        global_version=g.version if g else 0,
        org_version=o.version if o else 0,
        updated_at=max((r.created_at for r in (g, o) if r), default=None).isoformat() if (g or o) else None,
        platform=platform,
        client_version=version,
        client_runtime=runtime,
    )
    return {"served": served, "explain": explain_features(gd, od, platform)}


@router.get("/history")
async def get_history(
    principal: ViewDep,
    scope: Scope = Query(...),
    orgId: str | None = Query(None),
    limit: int = Query(50, ge=1, le=200),
    before: int | None = Query(None, ge=1),
) -> dict[str, Any]:
    org_id = _org(scope, orgId)
    async with auth_db() as conn:
        revs = await store.history(conn, scope, org_id, limit=limit, before=before)
    return {
        "scope": scope,
        "orgId": org_id,
        "revisions": [r.public(valid=store.rollback_eligible(scope, r)) for r in revs],
    }


@router.get("/overrides")
async def list_overrides(_: ViewDep) -> dict[str, Any]:
    """Organisations that have at least one revision, with the head version and whether it carries kill switches."""
    async with auth_db() as conn:
        rows = (
            await conn.execute(
                text(
                    "SELECT DISTINCT ON (r.org_id) r.org_id, o.name, r.version, r.created_at, "
                    "       COALESCE(jsonb_array_length(r.document->'killSwitches'), 0) AS kills "
                    "FROM feature_config_revisions r LEFT JOIN orgs o ON o.id = r.org_id "
                    "WHERE r.scope_type = 'organization' "
                    "ORDER BY r.org_id, r.version DESC"
                )
            )
        ).mappings().all()
    return {
        "organizations": [
            {
                "orgId": str(r["org_id"]),
                "name": r["name"],
                "version": int(r["version"]),
                "updatedAt": r["created_at"].isoformat(),
                "killSwitches": int(r["kills"]),
            }
            for r in rows
        ]
    }


@router.post("/preview")
async def preview(body: PreviewBody, principal: ManageDep) -> dict[str, Any]:
    """Validate and describe a change without writing anything. Same validation as publish."""
    org_id = _org(body.scope, body.orgId)
    preview_org = _org("organization", body.previewOrgId) if body.previewOrgId else None
    try:
        async with auth_db() as conn:
            if body.scope == "organization":
                await store.require_org(conn, org_id)  # type: ignore[arg-type]
            plan = await store.prepare(conn, body.scope, org_id, body.document)
            effective_before = effective_after = None
            by_platform: dict[str, list[str]] | None = None
            target_org = org_id if body.scope == "organization" else preview_org
            if target_org:
                await store.require_org(conn, target_org)
                g, o = await store.current_pair(conn, target_org)
                gd, od = (g.document if g else None), (o.document if o else None)
                new_gd = plan["document"] if body.scope == "global" else gd
                new_od = plan["document"] if body.scope == "organization" else od
                effective_before = {k: v["enabled"] for k, v in explain_features(gd, od, "desktop").items()}
                effective_after = {k: v["enabled"] for k, v in explain_features(new_gd, new_od, "desktop").items()}
                # Which features change for each client platform (desktop keeps its own keys above, unchanged).
                by_platform = {}
                for plat in cat.TARGET_PLATFORMS:
                    before = explain_features(gd, od, plat)
                    after = explain_features(new_gd, new_od, plat)
                    by_platform[plat] = sorted(k for k in after if before.get(k, {}).get("enabled") != after[k]["enabled"])
    except (ConfigValidationError, store.OrgNotFound) as exc:
        raise _fail(exc, principal, "preview") from None
    return {
        **plan,
        "requiresConfirmation": bool(plan["highImpact"]),
        "effectiveBefore": effective_before,
        "effectiveAfter": effective_after,
        "effectiveChanged": (
            sorted(k for k in effective_after if effective_before.get(k) != effective_after[k])
            if effective_before is not None and effective_after is not None
            else None
        ),
        "effectiveChangedByPlatform": by_platform,
    }


@router.post("/publish")
async def publish(body: PublishBody, principal: ManageDep) -> dict[str, Any]:
    org_id = _org(body.scope, body.orgId)
    try:
        async with auth_db() as conn:
            rev = await store.publish(
                conn,
                principal,
                scope_type=body.scope,
                org_id=org_id,
                raw_document=body.document,
                base_version=body.baseVersion,
                reason=body.reason.strip(),
                confirm_high_impact=body.confirmHighImpact,
            )
    except (
        ConfigValidationError,
        store.StaleBaseVersion,
        store.ConfirmationRequired,
        store.NoChange,
        store.OrgNotFound,
    ) as exc:
        raise _fail(exc, principal, "publish") from None
    log.info("feature_control_published", scope=body.scope, org_id=org_id, version=rev.version, actor=principal.user_id)
    return rev.public()


@router.post("/kill-switch")
async def kill_switch(body: KillSwitchBody, principal: ManageDep) -> dict[str, Any]:
    """Activate or lift an emergency kill switch for one registered feature. It is a NORMAL revision (same history,
    audit, rollback) with change_type 'kill_switch' — so it is reversible with /rollback like anything else."""
    org_id = _org(body.scope, body.orgId)
    if not cat.is_registered(body.feature):
        raise HTTPException(
            422,
            {"code": "invalid_configuration", "message": "unregistered feature id", "errors": [{"path": "feature", "message": "unregistered feature id"}]},
        )
    try:
        async with auth_db() as conn:
            if body.scope == "organization":
                await store.require_org(conn, org_id)  # type: ignore[arg-type]
            head = await store.latest(conn, body.scope, org_id)
            doc = dict(head.document) if head else empty_document()
            kills = set(doc.get("killSwitches") or [])
            kills.add(body.feature) if body.active else kills.discard(body.feature)
            if kills:
                doc["killSwitches"] = sorted(kills)
            else:
                doc.pop("killSwitches", None)
            rev = await store.publish(
                conn,
                principal,
                scope_type=body.scope,
                org_id=org_id,
                raw_document=doc,
                base_version=body.baseVersion,
                reason=body.reason.strip(),
                change_type="kill_switch",
                confirm_high_impact=body.confirmHighImpact,
                audit_action="feature_control.kill_switch",
            )
    except (
        ConfigValidationError,
        store.StaleBaseVersion,
        store.ConfirmationRequired,
        store.NoChange,
        store.OrgNotFound,
    ) as exc:
        raise _fail(exc, principal, "kill_switch") from None
    log.warning(
        "feature_control_kill_switch",
        scope=body.scope, org_id=org_id, feature=body.feature, active=body.active, version=rev.version, actor=principal.user_id,
    )
    return rev.public()


@router.post("/rollback")
async def rollback(body: RollbackBody, principal: ManageDep) -> dict[str, Any]:
    """Restore a previous revision's document as a NEW revision. Refused if that document no longer validates
    under today's catalogue/schema (the history view marks such revisions ``rollbackEligible: false``)."""
    org_id = _org(body.scope, body.orgId)
    try:
        async with auth_db() as conn:
            if body.scope == "organization":
                await store.require_org(conn, org_id)  # type: ignore[arg-type]
            target = await store.get_revision(conn, body.scope, org_id, body.targetVersion)
            try:
                parse_document(body.scope, target.document)
            except ConfigValidationError as exc:
                log.info("feature_control_rollback_ineligible", version=body.targetVersion, actor=principal.user_id)
                raise HTTPException(
                    422,
                    {
                        "code": "rollback_target_invalid",
                        "message": "that revision no longer validates under the current catalogue; publish a corrected document instead",
                        "errors": exc.errors,
                    },
                ) from None
            rev = await store.publish(
                conn,
                principal,
                scope_type=body.scope,
                org_id=org_id,
                raw_document=target.document,
                base_version=body.baseVersion,
                reason=body.reason.strip(),
                change_type="rollback",
                rolled_back_to=target.version,
                confirm_high_impact=body.confirmHighImpact,
                audit_action="feature_control.rollback",
            )
    except (
        ConfigValidationError,
        store.StaleBaseVersion,
        store.ConfirmationRequired,
        store.NoChange,
        store.OrgNotFound,
        store.RevisionNotFound,
    ) as exc:
        raise _fail(exc, principal, "rollback") from None
    log.warning(
        "feature_control_rollback", scope=body.scope, org_id=org_id, to=body.targetVersion, version=rev.version, actor=principal.user_id
    )
    return rev.public()
