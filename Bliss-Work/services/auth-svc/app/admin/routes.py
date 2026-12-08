"""Authenticated platform-admin API.

Mounted at /admin/v1. Every route depends on ``require_super_admin`` (except
the separate internal enforcement router), so an ordinary org token is rejected
by the same verified-JWT path as an anonymous request. Authorization never
depends on the frontend hiding a link.
"""
from __future__ import annotations

import csv
import io
import json
import uuid
from contextlib import asynccontextmanager
from datetime import date, datetime, timezone
from typing import Annotated, Any, AsyncIterator, Callable

from fastapi import APIRouter, Depends, HTTPException, Query, Response, status
from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from ..config import settings
from ..db import engine
from ..security.auth_dep import Principal, require_super_admin
from ..service import set_bypass_rls
from . import alerts as alert_ops
from . import authdata, billing, exemptions, monitoring, telemetry
from .audit import verify_chain, write_audit
from .common import DateRange, RangeError, clamp_page, metric, resolve_range, unavailable
from .db import availability_snapshot, billing_engine, dispose_engines, source_status, telemetry_engine
from .schemas import (
    AlertAction,
    AlertSettingsUpdate,
    ExemptionCheckRequest,
    ExemptionCreate,
    ExemptionRevoke,
    IntegrationUpdate,
    SettingsUpdate,
)

router = APIRouter(prefix="/admin/v1", tags=["admin"])

PERMISSIONS = [
    "analytics:view",
    "billing:view",
    "credits:manage",
    "exemptions:manage",
    "ip:view",
    "integrations:manage",
    "admins:manage",
    "exports:create",
    "alerts:manage",
    "audit:view",
    "features:view",
    "features:manage",
]
ROLE_PERMISSIONS: dict[str, set[str]] = {"super_admin": set(PERMISSIONS)}
PLATFORMS = {"website", "web", "desktop", "android"}


def require_permission(permission: str) -> Callable[..., Any]:
    async def _dep(principal: Principal = Depends(require_super_admin)) -> Principal:
        allowed: set[str] = set()
        for role in principal.roles:
            allowed |= ROLE_PERMISSIONS.get(role, set())
        if permission not in allowed:
            raise HTTPException(status.HTTP_403_FORBIDDEN, f"{permission} required")
        return principal

    return _dep


AdminDep = Annotated[Principal, Depends(require_super_admin)]
ExemptionDep = Annotated[Principal, Depends(require_permission("exemptions:manage"))]
ExportDep = Annotated[Principal, Depends(require_permission("exports:create"))]
AlertsDep = Annotated[Principal, Depends(require_permission("alerts:manage"))]
IntegrationsDep = Annotated[Principal, Depends(require_permission("integrations:manage"))]
# ADMIN-002: analytics:view / billing:view / ip:view were declared in
# PERMISSIONS but never attached to a dependency anywhere in this file, so a
# narrower admin role would silently inherit full access to them instead of
# being refused. Today ROLE_PERMISSIONS grants super_admin every permission,
# so this is a no-op for the one role that exists — it only starts mattering
# once a second, narrower role is introduced, which is the point of closing
# it now rather than after that role exists.
#
# admins:manage and credits:manage remain intentionally unattached: no
# handler in this file performs either action (admin-role management and
# direct credit grants/revokes are not implemented here), so there is
# nothing to wire them to without inventing an endpoint that doesn't exist.
AnalyticsDep = Annotated[Principal, Depends(require_permission("analytics:view"))]
BillingViewDep = Annotated[Principal, Depends(require_permission("billing:view"))]
IpViewDep = Annotated[Principal, Depends(require_permission("ip:view"))]
AuditViewDep = Annotated[Principal, Depends(require_permission("audit:view"))]


@asynccontextmanager
async def auth_db() -> AsyncIterator[AsyncConnection]:
    async with engine.begin() as conn:
        await set_bypass_rls(conn)
        yield conn


@asynccontextmanager
async def telemetry_db() -> AsyncIterator[AsyncConnection | None]:
    if not (await source_status("telemetry")).available:
        yield None
        return
    async with telemetry_engine.begin() as conn:
        await conn.execute(text("SET TRANSACTION READ ONLY"))
        await set_bypass_rls(conn)
        yield conn


@asynccontextmanager
async def billing_db() -> AsyncIterator[AsyncConnection | None]:
    if not (await source_status("billing")).available:
        yield None
        return
    async with billing_engine.begin() as conn:
        await conn.execute(text("SET TRANSACTION READ ONLY"))
        yield conn


def _range(from_date: date | None, to_date: date | None) -> DateRange:
    try:
        return resolve_range(from_date, to_date)
    except RangeError as exc:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, str(exc)) from exc


def _platform(value: str | None) -> str | None:
    if not value:
        return None
    normalized = telemetry.normalize_platform(value)
    if normalized not in PLATFORMS:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "unknown platform")
    return normalized


def _workspace(value: str | None) -> str | None:
    if not value:
        return None
    try:
        return str(uuid.UUID(value))
    except ValueError as exc:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "workspace must be a UUID") from exc


def _currency(value: str | None) -> str | None:
    if not value:
        return None
    value = value.strip().upper()
    if len(value) != 3 or not value.isascii() or not value.isalpha():
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "currency must be a 3-letter code")
    return value


def _actor_email(principal: Principal) -> str:
    return settings.super_admin_email or principal.username


@router.get("/me")
async def admin_me(principal: AdminDep) -> dict[str, object]:
    return {
        "email": settings.super_admin_email,
        "role": "super_admin",
        "permissions": PERMISSIONS,
        "roles": principal.roles,
        "source": "auth-svc",
    }


# ── Monitoring (Prometheus/Alertmanager reads for /admin/monitoring) ────────
# Read-only: no monitoring configuration or admin operation is exposed here,
# only AdminDep-gated queries against Prometheus/Alertmanager. See
# admin/monitoring.py for the "available: false, never fabricated" contract.


@router.get("/monitoring/overview")
async def monitoring_overview(principal: AdminDep) -> dict[str, object]:
    return await monitoring.overview()


@router.get("/monitoring/services")
async def monitoring_services(principal: AdminDep) -> dict[str, object]:
    return await monitoring.service_table()


@router.get("/monitoring/timeseries")
async def monitoring_timeseries(
    principal: AdminDep,
    range: str = Query(default="1h", pattern="^(15m|1h|6h|24h)$"),
) -> dict[str, object]:
    return await monitoring.timeseries(range)


@router.get("/monitoring/alerts")
async def monitoring_alerts(principal: AdminDep) -> dict[str, object]:
    return await monitoring.alerts()


@router.get("/monitoring/links")
async def monitoring_links(principal: AdminDep) -> dict[str, object]:
    return {"grafanaUrl": settings.grafana_public_url}


@router.get("/overview")
async def overview(
    principal: AnalyticsDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    platform: str | None = None,
    workspace: str | None = None,
    currency: str | None = None,
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    platform = _platform(platform)
    workspace = _workspace(workspace)
    currency = _currency(currency)
    avail = await availability_snapshot()
    notes: list[str] = []
    platform_filtered = platform is not None

    async with auth_db() as conn:
        accounts = await authdata.account_summary(conn, rng, workspace_id=workspace)
        exemption_stats = await exemptions.exemption_stats(conn)
        open_alerts = int(
            await conn.scalar(text("SELECT count(*) FROM admin_alerts WHERE status <> 'resolved'")) or 0
        )

    telemetry_data: dict[str, object] | None = None
    modules: dict[str, object] | None = None
    if avail["telemetry"]["available"] and platform != "android":  # type: ignore[index]
        async with telemetry_db() as tconn:
            if tconn is not None:
                active = await telemetry.active_summary(
                    tconn, rng, workspace_id=workspace, platform=platform
                )
                daily = (
                    await telemetry.daily_activity(tconn, rng, workspace_id=workspace)
                    if platform is None
                    else []
                )
                platforms = await telemetry.platform_breakdown(tconn, rng, workspace_id=workspace)
                if platform is not None:
                    platforms = [
                        row for row in platforms if row["key"] in {platform, "android"}
                    ]
                else:
                    modules = await telemetry.module_usage(
                        tconn, rng, workspace_id=workspace, limit=8
                    )
                new_ids: list[str] = accounts["newUserIds"]  # type: ignore[assignment]
                active_new_user_ids = await telemetry.active_user_ids(
                    tconn,
                    user_ids=new_ids,
                    start=rng.start,
                    end=rng.end,
                    workspace_id=workspace,
                    platform=platform,
                )
                identity_by_membership: dict[str, str] = accounts[
                    "newUserIdentityByMembership"
                ]  # type: ignore[assignment]
                new_active = len(
                    {
                        identity_by_membership[user_id]
                        for user_id in active_new_user_ids
                        if user_id in identity_by_membership
                    }
                )
                telemetry_data = {
                    **active,
                    "daily": daily,
                    "platforms": platforms,
                    "newActiveUsers": new_active,
                }

    billing_data: dict[str, object] | None = None
    revenue: dict[str, object] | None = None
    trials: dict[str, object] | None = None
    if avail["billing"]["available"]:  # type: ignore[index]
        async with billing_db() as bconn:
            if bconn is not None:
                billing_data = await billing.credit_summary(bconn, rng, workspace_id=workspace)
                revenue = await billing.revenue_summary(
                    bconn, rng, workspace_id=workspace, currency=currency
                )
                trials = await billing.trial_summary(bconn, rng, workspace_id=workspace)

    billing_reason = "billingdb is not deployed/configured; credit, revenue and trial metrics are unavailable."
    telemetry_reason = "telemetrydb is not available; activity metrics are unavailable."
    platform_reason = "Platform cannot be attributed to a registered account; use Platform Analytics for platform-scoped activity."

    total_users_metric = (
        unavailable(platform_reason, lifetime=True)
        if platform_filtered
        else metric(
            int(accounts["totalUsers"]),
            int(accounts["usersAtRangeStart"]),
            lifetime=True,
        )
    )
    total_workspaces_metric = (
        unavailable(platform_reason, lifetime=True)
        if platform_filtered
        else metric(
            int(accounts["totalWorkspaces"]),
            int(accounts["workspacesAtRangeStart"]),
            lifetime=True,
        )
    )

    if telemetry_data and telemetry_data.get("available"):
        dau_metric = metric(int(telemetry_data["dau"]), int(telemetry_data["prevDau"]))
        mau_metric = metric(int(telemetry_data["mau"]), int(telemetry_data["prevMau"]))
    else:
        reason = (
            "Android app sessions are not instrumented."
            if platform == "android"
            else telemetry_reason
        )
        dau_metric = unavailable(reason)
        mau_metric = unavailable(reason)

    credit_platform_reason = (
        "Credit purchases and ledger debits do not record platform; platform-filtered totals "
        "would be misleading."
    )
    if billing_data and platform is None:
        purchased = metric(int(billing_data["purchasedCredits"]), int(billing_data["prevPurchasedCredits"]))
        consumed = metric(int(billing_data["consumedCredits"]), int(billing_data["prevConsumedCredits"]))
        outstanding = metric(int(billing_data["outstandingCredits"]), lifetime=True)
    elif billing_data:
        purchased = unavailable(credit_platform_reason)
        consumed = unavailable(credit_platform_reason)
        outstanding = unavailable(credit_platform_reason, lifetime=True)
    else:
        purchased = unavailable(billing_reason)
        consumed = unavailable(billing_reason)
        outstanding = unavailable(billing_reason, lifetime=True)

    if platform is not None:
        revenue_metric = unavailable(
            "Purchases do not record platform; platform-filtered revenue cannot be attributed."
        )
    elif revenue and revenue.get("canTotal") and revenue.get("totalAmountCents") is not None:
        total_currency = revenue.get("totalCurrency")
        previous = (revenue.get("previousByCurrency") or {}).get(total_currency)  # type: ignore[union-attr]
        revenue_metric = metric(
            int(revenue["totalAmountCents"]),
            previous,
            unit="cents" if total_currency else None,
        )
        revenue_metric["currency"] = total_currency
    elif revenue:
        revenue_metric = unavailable(str(revenue.get("reasonIfNotTotalled")))
        revenue_metric["currencies"] = revenue.get("byCurrency")
    else:
        revenue_metric = unavailable(billing_reason)

    trial_metric = (
        metric(int(trials["activeTrials"]))
        if trials and platform is None
        else unavailable(
            "Trial records do not include platform attribution."
            if platform is not None
            else billing_reason
        )
    )
    exemption_metric = (
        metric(int(exemption_stats["active"]))
        if platform is None
        else unavailable("Exemptions are not associated with a platform.")
    )
    unavailable_instrumentation = (
        "No consent-gated first-party visitor beacon is deployed for the public website."
    )
    unavailable_downloads = (
        "No signed-installer download endpoint emits attempt/success events yet."
    )

    if avail["telemetry"]["available"] and not telemetry_data:  # type: ignore[index]
        notes.append(telemetry_reason)
    if not avail["billing"]["available"]:  # type: ignore[index]
        notes.append(billing_reason)
    if platform == "android":
        notes.append("Android app telemetry is not instrumented yet.")
    if platform is not None:
        notes.append(
            "The platform filter applies only to session metrics. Activity rollups, module "
            "usage, billing, trials and exemptions do not store platform attribution."
        )
    notes.append(
        "Platform is derived from telemetry session source (web|desktop) and a coarse, "
        "non-identifying device label; it is not a registration attribute."
    )
    notes.append(
        "Registered-user totals deduplicate shared identities. Activity is counted from "
        "workspace membership IDs because telemetry does not store the cross-workspace identity key."
    )

    metrics = {
        "totalUsers": total_users_metric,
        "dau": dau_metric,
        "mau": mau_metric,
        "totalWorkspaces": total_workspaces_metric,
        "creditsPurchased": purchased,
        "creditsConsumed": consumed,
        "creditsOutstanding": outstanding,
        "totalRevenue": revenue_metric,
        "activeTrials": trial_metric,
        "activeExemptions": exemption_metric,
        "websiteVisitors": unavailable(unavailable_instrumentation),
        "appDownloads": unavailable(unavailable_downloads),
    }
    return {
        "generatedAt": datetime.now(timezone.utc).isoformat(),
        "range": rng.as_dict(),
        "filters": {"platform": platform, "workspace": workspace, "currency": currency},
        "metrics": metrics,
        "newUsers": (
            metric(int(accounts["newUsers"]), int(accounts["prevNewUsers"]))
            if platform is None
            else unavailable("Account registrations do not include platform attribution.")
        ),
        "newWorkspaces": (
            metric(int(accounts["newWorkspaces"]))
            if platform is None
            else unavailable("Workspace registrations do not include platform attribution.")
        ),
        "newActiveUsers": metric(int(telemetry_data["newActiveUsers"])) if telemetry_data else unavailable(telemetry_reason),
        "timeseries": {
            "users": accounts["userSeries"],
            "workspaces": accounts["workspaceSeries"],
            "activity": telemetry_data["daily"] if telemetry_data else [],
            "purchasedCredits": billing_data["dailyPurchased"] if billing_data else [],
            "consumedCredits": billing_data["dailyConsumed"] if billing_data else [],
        },
        "activityUnavailableReason": (
            "Android app sessions are not instrumented."
            if platform == "android"
            else "Daily activity rollups do not retain platform source."
            if platform is not None
            else telemetry_reason
            if not avail["telemetry"]["available"]  # type: ignore[index]
            else None
        ),
        "topModulesUnavailableReason": (
            "Android app sessions are not instrumented."
            if platform == "android"
            else "Module rollups do not retain platform source."
            if platform is not None
            else telemetry_reason
            if not avail["telemetry"]["available"]  # type: ignore[index]
            else None
        ),
        "platforms": telemetry_data["platforms"] if telemetry_data else [
            {
                "platform": "Website",
                "key": "web",
                "users": None,
                "sessions": None,
                "available": False,
                "reason": telemetry_reason,
            },
            {
                "platform": "Desktop application",
                "key": "desktop",
                "users": None,
                "sessions": None,
                "available": False,
                "reason": telemetry_reason,
            },
            {
                "platform": "Android application",
                "key": "android",
                "users": None,
                "sessions": None,
                "available": False,
                "reason": "Android sessions are not instrumented.",
            },
        ],
        "topModules": (modules or {}).get("surfaces", [])[:8],
        "exemptions": exemption_stats,
        "alerts": {"open": open_alerts},
        "availability": avail,
        "notes": notes,
    }


@router.get("/users")
async def users(
    principal: AnalyticsDep,
    q: str | None = None,
    workspace: str | None = None,
    status_filter: str | None = Query(default=None, alias="status"),
    page: int = Query(default=1, ge=1),
    page_size: int = Query(default=25, ge=1, le=200),
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    if status_filter not in {None, "", "active", "suspended", "removed"}:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "unknown user status")
    page, page_size = clamp_page(page, page_size)
    async with auth_db() as conn:
        items, total = await authdata.list_users(
            conn,
            q=q,
            workspace_id=workspace,
            status=status_filter,
            page=page,
            page_size=page_size,
        )
    activity: dict[str, dict[str, object]] = {}
    if items and (await source_status("telemetry")).available:
        async with telemetry_db() as tconn:
            if tconn is not None:
                activity = await telemetry.user_activity_map(
                    tconn, user_ids=[str(item["id"]) for item in items], rng=rng
                )
    for item in items:
        item["activity"] = activity.get(str(item["id"]))
    return {
        "items": items,
        "total": total,
        "page": page,
        "pageSize": page_size,
        "range": rng.as_dict(),
        "searchScope": "username, email; display names are encrypted at rest and are not searched server-side",
    }


@router.get("/workspaces")
async def workspaces(
    principal: AnalyticsDep,
    q: str | None = None,
    page: int = Query(default=1, ge=1),
    page_size: int = Query(default=25, ge=1, le=200),
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    page, page_size = clamp_page(page, page_size)
    async with auth_db() as conn:
        items, total = await authdata.list_workspaces(
            conn, q=q, page=page, page_size=page_size
        )
    ids = [str(item["id"]) for item in items]
    activity: dict[str, dict[str, object]] = {}
    platforms: dict[str, dict[str, int]] = {}
    if ids and (await source_status("telemetry")).available:
        async with telemetry_db() as tconn:
            if tconn is not None:
                activity = await telemetry.workspace_activity_map(tconn, org_ids=ids, rng=rng)
                platforms = await telemetry.workspace_platform_map(tconn, org_ids=ids, rng=rng)
    balances: dict[str, dict[str, object]] = {}
    billing_available = (await source_status("billing")).available
    if ids and billing_available:
        async with billing_db() as bconn:
            if bconn is not None:
                balances = await billing.workspace_billing_map(bconn, ids)
    for item in items:
        item["activity"] = activity.get(str(item["id"]))
        item["platforms"] = platforms.get(str(item["id"]), {})
        item["credits"] = (
            {"available": True, "balance": balances.get(str(item["id"]), {}).get("balance", 0)}
            if billing_available
            else {"available": False, "balance": None, "reason": "billingdb is not deployed"}
        )
    return {
        "items": items,
        "total": total,
        "page": page,
        "pageSize": page_size,
        "range": rng.as_dict(),
        "availability": await availability_snapshot(),
    }


@router.get("/workspaces/{workspace_id}")
async def workspace_detail(
    workspace_id: str,
    principal: AnalyticsDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace_id = _workspace(workspace_id) or ""
    async with auth_db() as conn:
        org = (
            await conn.execute(
                text(
                    "SELECT id, name, slug, plan, created_at, created_by, owner_user_id FROM orgs "
                    "WHERE id = :id AND deleted_at IS NULL"
                ),
                {"id": workspace_id},
            )
        ).mappings().first()
        if not org:
            raise HTTPException(status.HTTP_404_NOT_FOUND, "workspace not found")
        members, member_total = await authdata.list_users(
            conn, q=None, workspace_id=workspace_id, status=None, page=1, page_size=200
        )
        exemption_rows, _ = await exemptions.list_exemptions(
            conn, scope=None, status=None, q=workspace_id, page=1, page_size=100
        )
    activity = {}
    modules: dict[str, object] = {"actions": [], "surfaces": []}
    if (await source_status("telemetry")).available:
        async with telemetry_db() as tconn:
            if tconn is not None:
                activity = (
                    await telemetry.workspace_activity_map(
                        tconn, org_ids=[workspace_id], rng=rng
                    )
                ).get(workspace_id, {})
                modules = await telemetry.module_usage(
                    tconn, rng, workspace_id=workspace_id, limit=20
                )
    credits: dict[str, object] = {"available": False, "reason": "billingdb is not deployed"}
    if (await source_status("billing")).available:
        async with billing_db() as bconn:
            if bconn is not None:
                summary = await billing.credit_summary(bconn, rng, workspace_id=workspace_id)
                credits = {"available": True, **summary}
    return {
        "workspace": {
            "id": str(org["id"]),
            "name": org["name"],
            "slug": org["slug"],
            "plan": org["plan"],
            "createdAt": org["created_at"].isoformat(),
            "ownerId": (
                str(org["owner_user_id"] or org["created_by"])
                if (org["owner_user_id"] or org["created_by"])
                else None
            ),
        },
        "members": {"items": members, "total": member_total},
        "activity": activity,
        "modules": modules,
        "credits": credits,
        "exemptions": exemption_rows,
        "range": rng.as_dict(),
    }


@router.get("/platforms")
async def platforms(
    principal: AnalyticsDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
    platform: str | None = None,
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    platform = _platform(platform)
    avail = await source_status("telemetry")
    if not avail.available:
        return {
            "available": False,
            "reason": avail.reason,
            "range": rng.as_dict(),
            "platforms": [],
            "browsers": [],
            "browsersAvailable": False,
            "browsersReason": avail.reason,
            "operatingSystems": {},
            "operatingSystemsAvailable": False,
            "operatingSystemsReason": avail.reason,
            "series": [],
            "seriesAvailable": False,
            "seriesReason": avail.reason,
        }
    async with telemetry_db() as tconn:
        assert tconn is not None
        platforms_data = await telemetry.platform_breakdown(tconn, rng, workspace_id=workspace)
        if platform:
            platforms_data = [
                p for p in platforms_data if p["key"] == platform or p["key"] == "android"
            ]
        series_available = platform is None
        browsers_available = platform in {None, "web"}
        operating_systems_available = platform is None
        return {
            "available": True,
            "reason": None,
            "range": rng.as_dict(),
            "platforms": platforms_data,
            "browsers": (
                await telemetry.browser_breakdown(tconn, rng, workspace_id=workspace)
                if browsers_available
                else []
            ),
            "browsersAvailable": browsers_available,
            "browsersReason": (
                None
                if browsers_available
                else "Browser labels are only available for website sessions."
            ),
            "operatingSystems": (
                await telemetry.os_breakdown(tconn, rng, workspace_id=workspace)
                if operating_systems_available
                else {}
            ),
            "operatingSystemsAvailable": operating_systems_available,
            "operatingSystemsReason": (
                None
                if operating_systems_available
                else "The operating-system rollup is not platform-filtered."
            ),
            "series": (
                await telemetry.daily_activity(tconn, rng, workspace_id=workspace)
                if series_available
                else []
            ),
            "seriesAvailable": series_available,
            "seriesReason": (
                None
                if series_available
                else "Daily activity rollups do not retain platform source."
            ),
            "creditsByPlatform": {
                "available": False,
                "reason": (
                    "credit_ledger has no platform column; attributing credits or revenue to a "
                    "platform would require recording platform on each usage debit. It is not guessed."
                ),
            },
            "downloadsByPlatform": {
                "available": False,
                "reason": "Download/install events are not instrumented.",
            },
        }


@router.get("/credits")
async def credits(
    principal: BillingViewDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    avail = await source_status("billing")
    async with auth_db() as conn:
        ex_stats = await exemptions.exemption_stats(conn)
    if not avail.available:
        reason = avail.reason or "billingdb is not available"
        return {
            "available": False,
            "reason": reason,
            "range": rng.as_dict(),
            "summary": {
                "purchasedCredits": None,
                "consumedCredits": None,
                "grantedFreeCredits": None,
                "outstandingCredits": None,
            },
            "byWorkspace": [],
            "byReference": [],
            "exemptions": ex_stats,
            "notes": [
                "Credits are a separate unit from money and are never summed with a currency.",
                "Ledger rows carry reference_type/reference_id but not user/module/currency; "
                "those fields are reported as not recorded rather than inferred.",
            ],
        }
    async with billing_db() as bconn:
        assert bconn is not None
        summary = await billing.credit_summary(bconn, rng, workspace_id=workspace)
    return {
        "available": True,
        "reason": None,
        "range": rng.as_dict(),
        "summary": summary,
        "exemptions": ex_stats,
        "notes": [
            "Credits are a separate unit from money and are never summed with a currency.",
            "Ledger rows carry reference_type/reference_id but not user/module/currency; "
            "those fields are reported as not recorded rather than inferred.",
            "Expired credits are not part of the current billing schema.",
        ],
    }


@router.get("/ledger")
async def ledger(
    principal: BillingViewDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
    page: int = Query(default=1, ge=1),
    page_size: int = Query(default=50, ge=1, le=200),
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    page, page_size = clamp_page(page, page_size)
    avail = await source_status("billing")
    if not avail.available:
        return {
            "available": False,
            "reason": avail.reason,
            "items": [],
            "total": 0,
            "page": page,
            "pageSize": page_size,
            "range": rng.as_dict(),
        }
    async with billing_db() as bconn:
        assert bconn is not None
        items, total = await billing.ledger_entries(
            bconn, rng, workspace_id=workspace, page=page, page_size=page_size
        )
    return {
        "available": True,
        "reason": None,
        "items": items,
        "total": total,
        "page": page,
        "pageSize": page_size,
        "range": rng.as_dict(),
    }


@router.get("/exemptions")
async def list_exemptions(
    principal: ExemptionDep,
    scope: str | None = None,
    status_filter: str | None = Query(default=None, alias="status"),
    q: str | None = None,
    page: int = Query(default=1, ge=1),
    page_size: int = Query(default=25, ge=1, le=200),
) -> dict[str, object]:
    if scope not in {None, "", "user", "workspace", "module", "feature"}:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "unknown exemption scope")
    if status_filter not in {None, "", "active", "scheduled", "exhausted", "expired", "revoked"}:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "unknown exemption status")
    page, page_size = clamp_page(page, page_size)
    async with auth_db() as conn:
        items, total = await exemptions.list_exemptions(
            conn, scope=scope, status=status_filter, q=q, page=page, page_size=page_size
        )
        stats = await exemptions.exemption_stats(conn)
    return {
        "items": items,
        "total": total,
        "page": page,
        "pageSize": page_size,
        "stats": stats,
    }


@router.post("/exemptions", status_code=status.HTTP_201_CREATED)
async def create_exemption(
    body: ExemptionCreate, principal: ExemptionDep
) -> dict[str, object]:
    try:
        async with auth_db() as conn:
            created = await exemptions.create_exemption(
                conn,
                scope=body.scope,
                user_id=body.userId,
                workspace_id=body.workspaceId,
                module_key=body.moduleKey,
                feature_key=body.featureKey,
                starts_at=body.startsAt,
                expires_at=body.expiresAt,
                usage_limit=body.usageLimit,
                reason=body.reason,
                actor_id=principal.user_id,
                actor_email=_actor_email(principal),
                approved_by=principal.user_id,
                approved_by_email=_actor_email(principal),
            )
            await write_audit(
                conn,
                principal,
                action="exemption.created",
                target_type="exemption",
                target_id=str(created["id"]),
                meta={
                    "scope": created["scope"],
                    "target": created["target"],
                    "startsAt": created["startsAt"],
                    "expiresAt": created["expiresAt"],
                    "usageLimit": created["usageLimit"],
                    "reason": created["reason"],
                },
            )
            return created
    except exemptions.ExemptionError as exc:
        async with auth_db() as conn:
            await write_audit(
                conn,
                principal,
                action="exemption.create_failed",
                target_type="exemption",
                outcome="failure",
                meta={"scope": body.scope, "reason": str(exc)},
            )
        raise HTTPException(status.HTTP_400_BAD_REQUEST, str(exc)) from exc


@router.post("/exemptions/check")
async def check_exemption(
    body: ExemptionCheckRequest, principal: AdminDep
) -> dict[str, object]:
    try:
        async with auth_db() as conn:
            found = await exemptions.effective_exemption(
                conn,
                user_id=body.userId,
                workspace_id=body.workspaceId,
                module_key=body.moduleKey,
                feature_key=body.featureKey,
                consume=body.consume,
            )
            if body.consume:
                await write_audit(
                    conn,
                    principal,
                    action="exemption.consumed",
                    target_type="exemption",
                    target_id=str(found["id"]) if found else None,
                    meta={"request": body.model_dump(), "exempt": bool(found)},
                )
    except exemptions.ExemptionError as exc:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, str(exc)) from exc
    return {
        "exempt": bool(found),
        "exemption": found,
        "precedence": exemptions.PRECEDENCE_LABEL,
    }


@router.post("/exemptions/{exemption_id}/revoke")
async def revoke_exemption(
    exemption_id: str, body: ExemptionRevoke, principal: ExemptionDep
) -> dict[str, object]:
    try:
        async with auth_db() as conn:
            revoked = await exemptions.revoke_exemption(
                conn,
                exemption_id=exemption_id,
                actor_id=principal.user_id,
                actor_email=_actor_email(principal),
                reason=body.reason,
            )
            if not revoked:
                raise HTTPException(
                    status.HTTP_404_NOT_FOUND,
                    "exemption not found or already revoked",
                )
            await write_audit(
                conn,
                principal,
                action="exemption.revoked",
                target_type="exemption",
                target_id=exemption_id,
                meta={"reason": body.reason},
            )
            return revoked
    except exemptions.ExemptionError as exc:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, str(exc)) from exc


@router.get("/exemptions/{exemption_id}/audit")
async def exemption_audit(exemption_id: str, principal: ExemptionDep) -> dict[str, object]:
    async with auth_db() as conn:
        rows = (
            await conn.execute(
                text(
                    "SELECT id, actor_id, actor_email, action, target_type, target_id, outcome, "
                    "meta, at FROM admin_audit_log WHERE target_type = 'exemption' "
                    "AND target_id = :id ORDER BY at DESC LIMIT 200"
                ),
                {"id": exemption_id},
            )
        ).mappings().all()
    return {
        "items": [
            {
                "id": str(row["id"]),
                "actorId": row["actor_id"],
                "actorEmail": row["actor_email"],
                "action": row["action"],
                "targetType": row["target_type"],
                "targetId": row["target_id"],
                "outcome": row["outcome"],
                "meta": row["meta"],
                "at": row["at"].isoformat(),
            }
            for row in rows
        ]
    }


@router.get("/modules")
async def modules(
    principal: AnalyticsDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
    metric_key: str = Query(default="events", alias="rankBy"),
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    if metric_key not in {"events", "uniqueUsers"}:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "rankBy must be events or uniqueUsers")
    avail = await source_status("telemetry")
    if not avail.available:
        return {
            "available": False,
            "reason": avail.reason,
            "range": rng.as_dict(),
            "actions": [],
            "surfaces": [],
            "rankBy": metric_key,
            "unavailableMetrics": [
                {"metric": "creditsConsumed", "reason": "credit_ledger is not available."},
                {"metric": "exemptedUsage", "reason": "Telemetry is not available."},
                {"metric": "errorRate", "reason": "Telemetry is not available."},
                {"metric": "platformUsage", "reason": "Telemetry is not available."},
            ],
        }
    async with telemetry_db() as tconn:
        assert tconn is not None
        usage = await telemetry.module_usage(tconn, rng, workspace_id=workspace, limit=200)
    rank = metric_key
    usage["actions"] = sorted(
        usage["actions"], key=lambda row: row.get(rank, 0), reverse=True  # type: ignore[arg-type]
    )
    usage["surfaces"] = sorted(
        usage["surfaces"], key=lambda row: row.get(rank, 0), reverse=True  # type: ignore[arg-type]
    )
    return {
        "available": True,
        "reason": None,
        "range": rng.as_dict(),
        "rankBy": rank,
        "rankingLabel": "Rendered with the selected metric; this is not a priority score.",
        **usage,
        "unavailableMetrics": [
            {
                "metric": "creditsConsumed",
                "reason": "credit_ledger does not record a module/feature on each usage debit.",
            },
            {
                "metric": "exemptedUsage",
                "reason": "Exemption consumption is counted per exemption but not joined to action/surface events.",
            },
            {
                "metric": "errorRate",
                "reason": "No action outcome/failure field exists in activity_daily or activity_events.",
            },
            {
                "metric": "platformUsage",
                "reason": "activity_daily rollups do not retain the telemetry session source, so module usage cannot be attributed to a platform.",
            },
        ],
    }


@router.get("/geo")
async def geo(
    principal: IpViewDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    async with auth_db() as conn:
        geoip = (
            await conn.execute(
                text(
                    "SELECT provider, status, last_sync_at, last_sync_error, setup_hint "
                    "FROM admin_integrations WHERE provider = 'geoip'"
                )
            )
        ).mappings().first()
    avail = await source_status("telemetry")
    prefixes: dict[str, object] = {"prefixes": [], "countries": [], "cities": []}
    if avail.available:
        async with telemetry_db() as tconn:
            if tconn is not None:
                prefixes = await telemetry.geo_prefixes(tconn, rng, workspace_id=workspace)
    return {
        "available": False,
        "reason": (
            "No GeoIP provider is configured. Country/region/city analytics are unavailable; "
            "only coarse /24 (IPv4) or /48 (IPv6) network prefixes already stored in plaintext are shown."
        ),
        "approx": True,
        "geoip": {
            "status": geoip["status"] if geoip else "not_connected",
            "lastSyncAt": geoip["last_sync_at"].isoformat() if geoip and geoip["last_sync_at"] else None,
            "lastSyncError": geoip["last_sync_error"] if geoip else None,
            "setupHint": geoip["setup_hint"] if geoip else "Configure a licensed IP-to-country database.",
        },
        "countries": [],
        "cities": [],
        "regions": [],
        "prefixes": prefixes["prefixes"],
        "fullIpAccess": {
            "available": False,
            "reason": (
                "Full IP addresses are encrypted at rest and are not exposed by this admin API. "
                "General analytics use the coarse prefix only."
            ),
        },
        "range": rng.as_dict(),
    }


@router.get("/visitors")
async def visitors(principal: AnalyticsDep) -> dict[str, object]:
    return {
        "available": False,
        "reason": (
            "The public website does not currently emit a consent-gated first-party visitor event. "
            "Raw HTTP request counts are not substituted for unique visitors."
        ),
        "instrumentationNeeded": [
            "A consent-aware page-view/session beacon on the public website.",
            "A first-party visitor/session table with retention and a hashed identifier.",
            "A registration attribution link from first visit to signup.",
        ],
        "metrics": {
            "totalVisitors": unavailable("website visitor instrumentation is not deployed"),
            "uniqueVisitors": unavailable("website visitor instrumentation is not deployed"),
            "sessions": unavailable("website visitor instrumentation is not deployed"),
            "pageViews": unavailable("website visitor instrumentation is not deployed"),
            "visitorToSignup": unavailable("registration attribution is not recorded"),
            "visitorToTrial": unavailable("trial attribution is not recorded"),
            "trialToPaid": unavailable("no trial-cancellation event in the billing lifecycle"),
        },
        "referrers": [],
        "landingPages": [],
        "trafficSources": [],
        "countries": [],
    }


@router.get("/downloads")
async def downloads(principal: AnalyticsDep) -> dict[str, object]:
    return {
        "available": False,
        "reason": (
            "No signed-installer download endpoint emits download attempt/success events. "
            "A download is also not an installation, so neither is inferred from link clicks."
        ),
        "instrumentationNeeded": [
            "Instrument each installer download route with an idempotent attempt event.",
            "Emit a first-launch installation event after the app's disclosed opt-in.",
            "Record version, OS, package type and source on the event.",
        ],
        "platforms": [
            {"platform": "Windows desktop", "downloads": None, "installations": None, "available": False},
            {"platform": "macOS desktop", "downloads": None, "installations": None, "available": False},
            {"platform": "Android", "downloads": None, "installations": None, "available": False},
        ],
        "versions": [],
        "sources": [],
    }


@router.get("/trials")
async def trials(
    principal: AnalyticsDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    avail = await source_status("billing")
    if not avail.available:
        return {
            "available": False,
            "reason": avail.reason,
            "range": rng.as_dict(),
            "metrics": {
                "activeTrials": unavailable(avail.reason or "billingdb unavailable"),
                "startedTrials": unavailable(avail.reason or "billingdb unavailable"),
                "endedTrials": unavailable(avail.reason or "billingdb unavailable"),
                "endingSoon": unavailable(avail.reason or "billingdb unavailable"),
            },
            "trials": [],
        }
    async with billing_db() as bconn:
        assert bconn is not None
        summary = await billing.trial_summary(bconn, rng, workspace_id=workspace)
    return {
        "available": True,
        "reason": None,
        "range": rng.as_dict(),
        "metrics": {
            "activeTrials": metric(int(summary["activeTrials"])),
            "startedTrials": metric(int(summary["startedTrials"])),
            "endedTrials": metric(int(summary["endedTrials"])),
            "endingSoon": metric(int(summary["endingSoon"])),
        },
        "trials": summary["trials"],
        "conversionAvailable": summary["conversionAvailable"],
        "conversionReason": summary["conversionReason"],
    }


@router.get("/currency")
async def currency(
    principal: AnalyticsDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
    currency_filter: str | None = Query(default=None, alias="currency"),
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    currency_filter = _currency(currency_filter)
    avail = await source_status("billing")
    if not avail.available:
        return {
            "available": False,
            "reason": avail.reason,
            "range": rng.as_dict(),
            "byCurrency": [],
            "statusCounts": {},
            "providers": [],
            "fxRecords": [],
        }
    async with billing_db() as bconn:
        assert bconn is not None
        summary = await billing.revenue_summary(
            bconn, rng, workspace_id=workspace, currency=currency_filter
        )
    return {"range": rng.as_dict(), **summary}


@router.get("/social")
async def social(principal: AnalyticsDep) -> dict[str, object]:
    async with auth_db() as conn:
        rows = (
            await conn.execute(
                text(
                    "SELECT provider, status, account_label, last_sync_at, last_sync_error, setup_hint "
                    "FROM admin_integrations WHERE category = 'social' ORDER BY provider"
                )
            )
        ).mappings().all()
    return {
        "available": False,
        "reason": (
            "No official social-platform API credentials are connected. "
            "Follower counts, impressions, engagements and sentiment are not scraped or fabricated."
        ),
        "methodology": None,
        "sampleSize": None,
        "confidence": None,
        "accounts": [
            {
                "provider": row["provider"],
                "status": row["status"],
                "accountLabel": row["account_label"],
                "lastSyncAt": row["last_sync_at"].isoformat() if row["last_sync_at"] else None,
                "lastSyncError": row["last_sync_error"],
                "setupHint": row["setup_hint"],
                "metrics": None,
            }
            for row in rows
        ],
        "sentiment": {
            "available": False,
            "reason": "Sentiment classification requires an authorized mention feed and a documented model.",
            "positive": None,
            "neutral": None,
            "negative": None,
        },
    }


@router.get("/alerts")
async def list_alerts(
    principal: AlertsDep,
    status_filter: str | None = Query(default=None, alias="status"),
    limit: int = Query(default=100, ge=1, le=500),
) -> dict[str, object]:
    if status_filter not in {None, "", "open", "acknowledged", "resolved"}:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "unknown alert status")
    async with auth_db() as conn:
        items = await alert_ops.list_alerts(conn, status=status_filter, limit=limit)
        settings = await alert_ops.get_settings(conn)
    return {"items": items, "settings": settings, "count": len(items)}


@router.post("/alerts/scan")
async def scan_alerts(
    principal: AlertsDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
) -> dict[str, object]:
    workspace = _workspace(workspace)
    tconn_ctx = telemetry_db()
    bconn_ctx = billing_db()
    async with auth_db() as aconn:
        settings = await alert_ops.get_settings(aconn)
        async with tconn_ctx as tconn, bconn_ctx as bconn:
            result = await alert_ops.scan_all(
                aconn,
                settings=settings,
                telemetry_conn=tconn,
                billing_conn=bconn,
                workspace_id=workspace,
            )
        await write_audit(
            aconn,
            principal,
            action="alerts.scan",
            target_type="alerts",
            meta=result,
        )
        items = await alert_ops.list_alerts(aconn, status=None, limit=200)
    return {"scan": result, "items": items, "settings": settings}


@router.patch("/alerts/settings")
async def update_alert_settings(
    body: AlertSettingsUpdate, principal: AlertsDep
) -> dict[str, object]:
    unknown = set(body.values) - set(alert_ops.DEFAULT_SETTINGS)
    if unknown:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, f"unknown alert setting(s): {sorted(unknown)}")
    for key, value in body.values.items():
        if value < 0:
            raise HTTPException(status.HTTP_400_BAD_REQUEST, f"{key} cannot be negative")
    async with auth_db() as conn:
        for key, value in body.values.items():
            await conn.execute(
                text(
                    "INSERT INTO admin_alert_settings (key, value, updated_by, updated_at) "
                    "VALUES (:key, CAST(:value AS jsonb), :actor, now()) "
                    "ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, "
                    "updated_by = EXCLUDED.updated_by, updated_at = now()"
                ),
                {"key": key, "value": json.dumps(value), "actor": principal.user_id},
            )
        await write_audit(
            conn,
            principal,
            action="alerts.settings_updated",
            target_type="alert_settings",
            meta={"values": body.values},
        )
        settings = await alert_ops.get_settings(conn)
    return {"settings": settings}


@router.post("/alerts/{alert_id}/ack")
async def acknowledge_alert(
    alert_id: str, body: AlertAction, principal: AlertsDep
) -> dict[str, object]:
    async with auth_db() as conn:
        ok = await alert_ops.acknowledge(conn, alert_id=alert_id, actor=_actor_email(principal))
        if not ok:
            raise HTTPException(status.HTTP_404_NOT_FOUND, "open alert not found")
        await write_audit(
            conn,
            principal,
            action="alert.acknowledged",
            target_type="alert",
            target_id=alert_id,
            meta={"note": body.note},
        )
    return {"ok": True}


@router.post("/alerts/{alert_id}/resolve")
async def resolve_alert(
    alert_id: str, body: AlertAction, principal: AlertsDep
) -> dict[str, object]:
    async with auth_db() as conn:
        ok = await alert_ops.resolve(conn, alert_id=alert_id, actor=_actor_email(principal))
        if not ok:
            raise HTTPException(status.HTTP_404_NOT_FOUND, "alert not found or already resolved")
        await write_audit(
            conn,
            principal,
            action="alert.resolved",
            target_type="alert",
            target_id=alert_id,
            meta={"note": body.note},
        )
    return {"ok": True}


@router.get("/audit")
async def audit_log(
    principal: AuditViewDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    action: str | None = None,
    outcome: str | None = None,
    q: str | None = None,
    page: int = Query(default=1, ge=1),
    page_size: int = Query(default=50, ge=1, le=200),
) -> dict[str, object]:
    rng = _range(from_date, to_date)
    if outcome not in {None, "", "success", "failure"}:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "outcome must be success or failure")
    page, page_size = clamp_page(page, page_size)
    clauses = ["at >= :start", "at < :end"]
    params: dict[str, object] = {"start": rng.start, "end": rng.end}
    if action:
        clauses.append("action = :action")
        params["action"] = action
    if outcome:
        clauses.append("outcome = :outcome")
        params["outcome"] = outcome
    if q:
        clauses.append("(actor_email ILIKE :q OR target_id ILIKE :q OR action ILIKE :q)")
        params["q"] = f"%{q}%"
    where = " WHERE " + " AND ".join(clauses)
    async with auth_db() as conn:
        total = int(await conn.scalar(text("SELECT count(*) FROM admin_audit_log" + where), params) or 0)
        rows = (
            await conn.execute(
                text(
                    "SELECT id, actor_id, actor_email, action, target_type, target_id, outcome, "
                    "meta, entry_hash, at FROM admin_audit_log" + where
                    + " ORDER BY at DESC, id DESC LIMIT :limit OFFSET :offset"
                ),
                {**params, "limit": page_size, "offset": (page - 1) * page_size},
            )
        ).mappings().all()
    return {
        "items": [
            {
                "id": str(row["id"]),
                "actorId": row["actor_id"],
                "actorEmail": row["actor_email"],
                "action": row["action"],
                "targetType": row["target_type"],
                "targetId": row["target_id"],
                "outcome": row["outcome"],
                "meta": row["meta"],
                "entryHash": bytes(row["entry_hash"]).hex() if row["entry_hash"] else None,
                "at": row["at"].isoformat(),
            }
            for row in rows
        ],
        "total": total,
        "page": page,
        "pageSize": page_size,
        "range": rng.as_dict(),
    }


@router.get("/audit/verify")
async def audit_verify(principal: AuditViewDep) -> dict[str, object]:
    async with auth_db() as conn:
        return await verify_chain(conn)


@router.get("/integrations")
async def integrations(principal: IntegrationsDep) -> dict[str, object]:
    async with auth_db() as conn:
        rows = (
            await conn.execute(
                text(
                    "SELECT provider, category, status, account_label, last_sync_at, "
                    "last_sync_error, setup_hint, updated_at FROM admin_integrations ORDER BY category, provider"
                )
            )
        ).mappings().all()
    return {
        "items": [
            {
                "provider": row["provider"],
                "category": row["category"],
                "status": row["status"],
                "accountLabel": row["account_label"],
                "lastSyncAt": row["last_sync_at"].isoformat() if row["last_sync_at"] else None,
                "lastSyncError": row["last_sync_error"],
                "setupHint": row["setup_hint"],
                "updatedAt": row["updated_at"].isoformat(),
            }
            for row in rows
        ],
        "note": (
            "Connection state is operator-recorded. No provider metrics are fetched until "
            "official credentials and permissions are configured."
        ),
    }


@router.patch("/integrations/{provider}")
async def update_integration(
    provider: str, body: IntegrationUpdate, principal: IntegrationsDep
) -> dict[str, object]:
    fields: list[str] = []
    params: dict[str, object] = {"provider": provider}
    if body.status is not None:
        fields.append("status = :status")
        params["status"] = body.status
        if body.status == "connected":
            fields.append("last_sync_at = now()")
            fields.append("last_sync_error = NULL")
    if body.accountLabel is not None:
        fields.append("account_label = :label")
        params["label"] = body.accountLabel
    if body.lastSyncError is not None:
        fields.append("last_sync_error = :error")
        params["error"] = body.lastSyncError
    if body.setupHint is not None:
        fields.append("setup_hint = :hint")
        params["hint"] = body.setupHint
    if not fields:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "no fields to update")
    fields.append("updated_at = now()")
    async with auth_db() as conn:
        row = (
            await conn.execute(
                text(
                    "UPDATE admin_integrations SET " + ", ".join(fields)
                    + " WHERE provider = :provider RETURNING provider, status"
                ),
                params,
            )
        ).mappings().first()
        if not row:
            raise HTTPException(status.HTTP_404_NOT_FOUND, "integration not found")
        await write_audit(
            conn,
            principal,
            action="integration.updated",
            target_type="integration",
            target_id=provider,
            meta=body.model_dump(exclude_none=True),
        )
    return {"provider": row["provider"], "status": row["status"]}


@router.get("/settings")
async def get_admin_settings(principal: AdminDep) -> dict[str, object]:
    async with auth_db() as conn:
        rows = (
            await conn.execute(
                text("SELECT key, value, updated_by, updated_at FROM admin_settings ORDER BY key")
            )
        ).mappings().all()
        alert_settings = await alert_ops.get_settings(conn)
    return {
        "settings": {row["key"]: row["value"] for row in rows},
        "alertSettings": alert_settings,
        "updated": [
            {
                "key": row["key"],
                "updatedBy": row["updated_by"],
                "updatedAt": row["updated_at"].isoformat(),
            }
            for row in rows
        ],
    }


@router.patch("/settings")
async def update_admin_settings(
    body: SettingsUpdate, principal: AdminDep
) -> dict[str, object]:
    allowed = {"retention_days", "attribution_note"}
    unknown = set(body.values) - allowed
    if unknown:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, f"unknown setting(s): {sorted(unknown)}")
    if "retention_days" in body.values:
        try:
            days = int(body.values["retention_days"])  # type: ignore[arg-type]
        except (TypeError, ValueError) as exc:
            raise HTTPException(status.HTTP_400_BAD_REQUEST, "retention_days must be an integer") from exc
        if not 30 <= days <= 3650:
            raise HTTPException(status.HTTP_400_BAD_REQUEST, "retention_days must be between 30 and 3650")
        body.values["retention_days"] = days
    if "attribution_note" in body.values:
        note = body.values["attribution_note"]
        # ADMIN-003: this field previously accepted any JSON-serializable
        # value of any size. Treated as free text, same cap as this
        # service's other single-field free-text input (schemas_support.py's
        # support-message field) rather than an arbitrary new number.
        if not isinstance(note, str):
            raise HTTPException(status.HTTP_400_BAD_REQUEST, "attribution_note must be a string")
        if len(note) > 4000:
            raise HTTPException(status.HTTP_400_BAD_REQUEST, "attribution_note must be at most 4000 characters")
    async with auth_db() as conn:
        for key, value in body.values.items():
            await conn.execute(
                text(
                    "INSERT INTO admin_settings (key, value, updated_by, updated_at) "
                    "VALUES (:key, CAST(:value AS jsonb), :actor, now()) "
                    "ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, "
                    "updated_by = EXCLUDED.updated_by, updated_at = now()"
                ),
                {"key": key, "value": json.dumps(value), "actor": principal.user_id},
            )
        await write_audit(
            conn,
            principal,
            action="settings.updated",
            target_type="admin_settings",
            meta={"values": body.values},
        )
    return {"ok": True}


def _csv_safe(value: object) -> str:
    text_value = "" if value is None else str(value)
    if text_value.startswith(("=", "+", "-", "@")):
        return "'" + text_value
    return text_value


def _csv_response(filename: str, header: list[str], rows: list[list[object]], total: int | None = None) -> Response:
    buf = io.StringIO()
    writer = csv.writer(buf)
    writer.writerow(header)
    for row in rows:
        writer.writerow([_csv_safe(v) for v in row])
    headers = {"Content-Disposition": f'attachment; filename="{filename}"'}
    if total is not None:
        headers["X-Total-Count"] = str(total)
        # The export handlers all cap at 5000 rows for one request. Without
        # this, a platform with more rows than that gets a CSV that LOOKS
        # complete (valid header, valid rows, no error) but silently drops
        # everything past the cap — an admin has no way to tell the export
        # ended short of the real total.
        headers["X-Export-Truncated"] = "true" if total > len(rows) else "false"
    return Response(
        content=buf.getvalue(),
        media_type="text/csv; charset=utf-8",
        headers=headers,
    )


@router.get("/export/users.csv")
async def export_users(
    principal: ExportDep,
    workspace: str | None = None,
    q: str | None = None,
) -> Response:
    workspace = _workspace(workspace)
    async with auth_db() as conn:
        items, total = await authdata.list_users(
            conn, q=q, workspace_id=workspace, status=None, page=1, page_size=5000
        )
        await write_audit(
            conn,
            principal,
            action="export.users",
            target_type="export",
            meta={"rows": len(items), "total": total, "workspace": workspace, "format": "csv"},
        )
    return _csv_response(
        "blisswork-users.csv",
        ["id", "workspace_id", "workspace_name", "username", "display_name", "email", "roles", "status", "plan", "created_at"],
        [
            [
                i["id"], i["workspaceId"], i["workspaceName"], i["username"], i["displayName"],
                i["email"], ";".join(i["roles"]), i["status"], i["plan"], i["createdAt"],
            ]
            for i in items
        ],
        total=total,
    )


@router.get("/export/workspaces.csv")
async def export_workspaces(principal: ExportDep) -> Response:
    async with auth_db() as conn:
        items, total = await authdata.list_workspaces(conn, q=None, page=1, page_size=5000)
        await write_audit(
            conn,
            principal,
            action="export.workspaces",
            target_type="export",
            meta={"rows": len(items), "total": total, "format": "csv"},
        )
    return _csv_response(
        "blisswork-workspaces.csv",
        ["id", "name", "slug", "plan", "members", "active_members", "owner_id", "created_at"],
        [
            [
                i["id"], i["name"], i["slug"], i["plan"], i["members"], i["activeMembers"],
                i["ownerId"], i["createdAt"],
            ]
            for i in items
        ],
        total=total,
    )


@router.get("/export/ledger.csv")
async def export_ledger(
    principal: ExportDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
    workspace: str | None = None,
) -> Response:
    avail = await source_status("billing")
    if not avail.available:
        raise HTTPException(status.HTTP_503_SERVICE_UNAVAILABLE, avail.reason or "billingdb unavailable")
    rng = _range(from_date, to_date)
    workspace = _workspace(workspace)
    async with billing_db() as bconn:
        assert bconn is not None
        items, total = await billing.ledger_entries(
            bconn, rng, workspace_id=workspace, page=1, page_size=5000
        )
    async with auth_db() as conn:
        await write_audit(
            conn,
            principal,
            action="export.credit_ledger",
            target_type="export",
            meta={"rows": len(items), "total": total, "format": "csv"},
        )
    return _csv_response(
        "blisswork-credit-ledger.csv",
        ["id", "workspace_id", "delta", "balance_after", "reason", "reference_type", "reference_id", "created_at"],
        [
            [
                i["id"], i["workspaceId"], i["delta"], i["balanceAfter"], i["reason"],
                i["referenceType"], i["referenceId"], i["createdAt"],
            ]
            for i in items
        ],
        total=total,
    )


@router.get("/export/audit.csv")
async def export_audit(
    principal: ExportDep,
    from_date: date | None = Query(default=None, alias="from"),
    to_date: date | None = Query(default=None, alias="to"),
) -> Response:
    rng = _range(from_date, to_date)
    async with auth_db() as conn:
        params = {"start": rng.start, "end": rng.end}
        total = int(
            await conn.scalar(
                text("SELECT count(*) FROM admin_audit_log WHERE at >= :start AND at < :end"), params
            )
            or 0
        )
        rows = (
            await conn.execute(
                text(
                    "SELECT id, actor_email, action, target_type, target_id, outcome, at "
                    "FROM admin_audit_log WHERE at >= :start AND at < :end "
                    "ORDER BY at DESC LIMIT 5000"
                ),
                params,
            )
        ).mappings().all()
        await write_audit(
            conn,
            principal,
            action="export.admin_audit",
            target_type="export",
            meta={"rows": len(rows), "total": total, "format": "csv"},
        )
    return _csv_response(
        "blisswork-admin-audit.csv",
        ["id", "actor_email", "action", "target_type", "target_id", "outcome", "at"],
        [
            [row["id"], row["actor_email"], row["action"], row["target_type"], row["target_id"], row["outcome"], row["at"].isoformat()]
            for row in rows
        ],
        total=total,
    )


__all__ = ["router", "dispose_engines"]
