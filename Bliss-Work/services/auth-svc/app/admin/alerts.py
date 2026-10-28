"""Alert scanning and lifecycle.

Alerts are derived from measured conditions, not invented. Each check has a
dedupe key so a scan is idempotent: the same still-open condition bumps
``last_seen_at``/``occurrences`` instead of producing a new row every minute.
A resolved condition that comes back reopens the same row.

No check labels anything "fraud". Failed logins or a single IP anomaly are
presented as volume anomalies requiring investigation, which is what the data
can actually support.
"""
from __future__ import annotations

import json
import uuid
from datetime import datetime, timedelta, timezone
from typing import Any

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

DEFAULT_SETTINGS: dict[str, float] = {
    "credit_spike_pct": 100,
    "failed_payment_count": 3,
    "failed_login_count": 10,
    "activity_drop_pct": 50,
    "exemption_expiry_days": 7,
    "download_failure_count": 10,
}


async def get_settings(conn: AsyncConnection) -> dict[str, float]:
    rows = (
        await conn.execute(text("SELECT key, value FROM admin_alert_settings"))
    ).mappings().all()
    out = dict(DEFAULT_SETTINGS)
    for row in rows:
        try:
            out[row["key"]] = float(row["value"])
        except (TypeError, ValueError):
            continue
    return out


async def upsert_alert(
    conn: AsyncConnection,
    *,
    dedupe_key: str,
    type: str,
    severity: str,
    title: str,
    detail: str,
    meta: dict[str, Any] | None = None,
) -> None:
    await conn.execute(
        text(
            "INSERT INTO admin_alerts (id, dedupe_key, type, severity, title, detail, meta) "
            "VALUES (:id, :key, :type, :severity, :title, :detail, CAST(:meta AS jsonb)) "
            "ON CONFLICT (dedupe_key) DO UPDATE SET "
            "last_seen_at = now(), occurrences = admin_alerts.occurrences + 1, "
            "severity = EXCLUDED.severity, title = EXCLUDED.title, detail = EXCLUDED.detail, "
            "meta = EXCLUDED.meta, status = CASE WHEN admin_alerts.status = 'resolved' THEN 'open' "
            "ELSE admin_alerts.status END"
        ),
        {
            "id": str(uuid.uuid4()),
            "key": dedupe_key,
            "type": type,
            "severity": severity,
            "title": title,
            "detail": detail,
            "meta": json.dumps(meta or {}, default=str),
        },
    )


async def _scan_expiring_exemptions(conn: AsyncConnection, days: float) -> int:
    rows = (
        await conn.execute(
            text(
                "SELECT id, scope, module_key, feature_key, expires_at, "
                "COALESCE(created_by_email, created_by) AS owner FROM admin_exemptions "
                "WHERE revoked_at IS NULL AND expires_at IS NOT NULL "
                "AND (usage_limit IS NULL OR usage_count < usage_limit) "
                "AND expires_at > now() AND expires_at <= now() + (:days)::int * interval '1 day' "
                "ORDER BY expires_at ASC LIMIT 100"
            ),
            {"days": max(1, int(days))},
        )
    ).mappings().all()
    for row in rows:
        await upsert_alert(
            conn,
            dedupe_key=f"exemption_expiring:{row['id']}",
            type="exemption_expiring",
            severity="warning",
            title="Exemption expiring soon",
            detail=f"{row['scope']} exemption expires at {row['expires_at'].isoformat()}.",
            meta={
                "exemptionId": str(row["id"]),
                "scope": row["scope"],
                "moduleKey": row["module_key"],
                "featureKey": row["feature_key"],
                "expiresAt": row["expires_at"].isoformat(),
                "createdBy": row["owner"],
            },
        )
    return len(rows)


async def _scan_failed_logins(conn: AsyncConnection, threshold: float) -> int:
    since = datetime.now(timezone.utc) - timedelta(minutes=15)
    row = (
        await conn.execute(
            text(
                "SELECT count(*) AS count FROM audit_log "
                "WHERE action = 'auth.login_failed' AND at >= :since"
            ),
            {"since": since},
        )
    ).mappings().one()
    count = int(row["count"] or 0)
    if count >= threshold:
        await upsert_alert(
            conn,
            dedupe_key="failed_logins_15m",
            type="abnormal_login_activity",
            severity="critical" if count >= threshold * 3 else "warning",
            title="Abnormal failed-login volume",
            detail=(
                f"{count} failed login attempts in the last 15 minutes "
                f"(threshold {int(threshold)}). This is a volume signal, not a determination of fraud."
            ),
            meta={"count": count, "windowMinutes": 15, "threshold": threshold},
        )
        return 1
    return 0


async def _scan_integrations(conn: AsyncConnection) -> int:
    rows = (
        await conn.execute(
            text(
                "SELECT provider, last_sync_error FROM admin_integrations "
                "WHERE status = 'error' ORDER BY provider"
            )
        )
    ).mappings().all()
    for row in rows:
        await upsert_alert(
            conn,
            dedupe_key=f"integration_error:{row['provider']}",
            type="integration_sync_failure",
            severity="warning",
            title=f"{row['provider']} integration is in an error state",
            detail=row["last_sync_error"] or "The provider reported an error during the last sync.",
            meta={"provider": row["provider"]},
        )
    return len(rows)


async def scan_all(
    auth_conn: AsyncConnection,
    *,
    settings: dict[str, float],
    telemetry_conn: AsyncConnection | None,
    billing_conn: AsyncConnection | None,
    workspace_id: str | None,
) -> dict[str, object]:
    """Run every check, returning counts and any unavailable checks.

    Note the two connections: admin_alerts lives in authdb, while the billing
    condition is measured against billingdb. They cannot share a transaction,
    so alert rows are written in authdb after reading billing; a crash between
    the two simply means the next scan re-detects the same condition.
    """
    generated = 0
    generated += await _scan_expiring_exemptions(auth_conn, settings["exemption_expiry_days"])
    generated += await _scan_failed_logins(auth_conn, settings["failed_login_count"])
    generated += await _scan_integrations(auth_conn)

    skipped: list[dict[str, str]] = []
    if billing_conn is None:
        skipped.append(
            {"check": "failed_payments", "reason": "billingdb is not available"}
        )
        skipped.append(
            {"check": "credit_spike", "reason": "billingdb is not available"}
        )
    else:
        ws = " AND org_id = :workspace" if workspace_id else ""
        params = {"workspace": workspace_id} if workspace_id else {}
        failed = (
            await billing_conn.execute(
                text(
                    "SELECT count(*) AS count FROM credit_purchases "
                    "WHERE status = 'failed' AND created_at >= now() - interval '24 hours'" + ws
                ),
                params,
            )
        ).scalar() or 0
        if int(failed) >= settings["failed_payment_count"]:
            await upsert_alert(
                auth_conn,
                dedupe_key=f"failed_payments_24h:{workspace_id or 'all'}",
                type="failed_payments",
                severity="warning",
                title="Elevated failed-payment count",
                detail=(
                    f"{int(failed)} failed purchases in the last 24 hours "
                    f"(threshold {int(settings['failed_payment_count'])})."
                ),
                meta={"count": int(failed), "windowHours": 24, "threshold": settings["failed_payment_count"]},
            )
            generated += 1

        last = (
            await billing_conn.execute(
                text(
                    "SELECT COALESCE(SUM(-delta), 0) FROM credit_ledger "
                    "WHERE delta < 0 AND created_at >= now() - interval '24 hours'" + ws
                ),
                params,
            )
        ).scalar() or 0
        baseline = (
            await billing_conn.execute(
                text(
                    "SELECT COALESCE(SUM(-delta), 0) / 7.0 FROM credit_ledger "
                    "WHERE delta < 0 AND created_at >= now() - interval '8 days' "
                    "AND created_at < now() - interval '24 hours'" + ws
                ),
                params,
            )
        ).scalar() or 0
        threshold = settings["credit_spike_pct"]
        if float(baseline) > 0 and float(last) >= float(baseline) * (1 + threshold / 100):
            await upsert_alert(
                auth_conn,
                dedupe_key=f"credit_spike:{workspace_id or 'all'}",
                type="unusual_credit_consumption",
                severity="warning",
                title="Unusual credit consumption",
                detail=(
                    f"{int(last)} credits consumed in the last 24 hours vs a 7-day daily "
                    f"baseline of {float(baseline):.0f} (threshold +{int(threshold)}%)."
                ),
                meta={"last24h": int(last), "baselineDaily": float(baseline), "thresholdPct": threshold},
            )
            generated += 1

    if telemetry_conn is None:
        skipped.append(
            {"check": "activity_drop", "reason": "telemetrydb is not available"}
        )
    else:
        ws = " AND org_id = :workspace" if workspace_id else ""
        params = {"workspace": workspace_id} if workspace_id else {}
        rows = (
            await telemetry_conn.execute(
                text(
                    "SELECT day, count(DISTINCT user_id) AS users FROM activity_daily "
                    "WHERE day >= current_date - 1 AND day <= current_date" + ws
                    + " GROUP BY day ORDER BY day"
                ),
                params,
            )
        ).mappings().all()
        by_day = {row["day"]: int(row["users"] or 0) for row in rows}
        days = sorted(by_day)
        if len(days) == 2:
            previous, current = by_day[days[0]], by_day[days[1]]
            drop_threshold = settings["activity_drop_pct"]
            if previous >= 10 and current <= previous * (1 - drop_threshold / 100):
                pct = round((previous - current) / previous * 100, 1)
                await upsert_alert(
                    auth_conn,
                    dedupe_key=f"activity_drop:{workspace_id or 'all'}",
                    type="activity_drop",
                    severity="warning",
                    title="Large drop in active users",
                    detail=f"Active users fell {pct}% day over day ({previous} to {current}).",
                    meta={"previous": previous, "current": current, "dropPct": pct},
                )
                generated += 1

    return {"generated": generated, "skipped": skipped}


async def list_alerts(
    conn: AsyncConnection, *, status: str | None, limit: int
) -> list[dict[str, object]]:
    clause = " WHERE status = :status" if status else ""
    rows = (
        await conn.execute(
            text(
                "SELECT id, dedupe_key, type, severity, title, detail, status, occurrences, "
                "first_seen_at, last_seen_at, acknowledged_by, acknowledged_at, resolved_by, "
                "resolved_at, meta FROM admin_alerts" + clause
                + " ORDER BY CASE severity WHEN 'critical' THEN 0 WHEN 'warning' THEN 1 ELSE 2 END, "
                "last_seen_at DESC LIMIT :limit"
            ),
            {"status": status, "limit": limit} if status else {"limit": limit},
        )
    ).mappings().all()
    return [
        {
            "id": str(row["id"]),
            "type": row["type"],
            "severity": row["severity"],
            "title": row["title"],
            "detail": row["detail"],
            "status": row["status"],
            "occurrences": int(row["occurrences"] or 0),
            "firstSeenAt": row["first_seen_at"].isoformat(),
            "lastSeenAt": row["last_seen_at"].isoformat(),
            "acknowledgedBy": row["acknowledged_by"],
            "acknowledgedAt": row["acknowledged_at"].isoformat() if row["acknowledged_at"] else None,
            "resolvedBy": row["resolved_by"],
            "resolvedAt": row["resolved_at"].isoformat() if row["resolved_at"] else None,
            "meta": row["meta"],
        }
        for row in rows
    ]


async def acknowledge(conn: AsyncConnection, *, alert_id: str, actor: str) -> bool:
    return bool(
        await conn.scalar(
            text(
                "UPDATE admin_alerts SET status = 'acknowledged', acknowledged_by = :actor, "
                "acknowledged_at = now() WHERE id = :id AND status = 'open' RETURNING id"
            ),
            {"id": alert_id, "actor": actor},
        )
    )


async def resolve(conn: AsyncConnection, *, alert_id: str, actor: str) -> bool:
    return bool(
        await conn.scalar(
            text(
                "UPDATE admin_alerts SET status = 'resolved', resolved_by = :actor, "
                "resolved_at = now() WHERE id = :id AND status <> 'resolved' RETURNING id"
            ),
            {"id": alert_id, "actor": actor},
        )
    )
