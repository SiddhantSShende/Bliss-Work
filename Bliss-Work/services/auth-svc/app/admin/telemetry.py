"""Telemetry reads for the admin dashboard.

Everything here comes from telemetrydb's own tables. ``user_sessions`` is the
real-time source (heartbeat-opened/closed client sessions) and
``activity_daily`` is the durable rollup. We prefer sessions for "who was
active in this interval" because a session that starts before the range and
ends inside it still represents activity in the range; rollups are used for
per-day charts and action/surface counts.

No query here decrypts an IP or user agent. The admin API exposes only the
coarse ``ip_prefix`` and the derived, low-entropy ``device_label``; full IPs
remain encrypted and are deliberately not readable through this surface.
"""
from __future__ import annotations

from datetime import date, datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .common import DateRange

SUPPORTED_SOURCES = {"web", "desktop"}
PLATFORM_TO_SOURCE = {"website": "web", "web": "web", "desktop": "desktop"}


def normalize_platform(platform: str | None) -> str | None:
    if not platform:
        return None
    return {"website": "web", "web": "web", "desktop": "desktop", "android": "android"}.get(
        platform.strip().lower(), platform.strip().lower()
    )


def _source_filter(platform: str | None) -> tuple[str, dict[str, object]]:
    source = PLATFORM_TO_SOURCE.get(platform or "")
    if source:
        return " AND source = :source", {"source": source}
    return "", {}


def _workspace_filter(workspace_id: str | None) -> tuple[str, dict[str, object]]:
    if workspace_id:
        return " AND org_id = :workspace", {"workspace": workspace_id}
    return "", {}


async def _distinct_users(
    conn: AsyncConnection,
    *,
    start: datetime,
    end: datetime,
    workspace_id: str | None,
    platform: str | None,
) -> int:
    """Users with a session overlapping [start, end)."""
    src, params = _source_filter(platform)
    ws, ws_params = _workspace_filter(workspace_id)
    params.update(ws_params)
    params.update({"start": start, "end": end})
    return int(
        await conn.scalar(
            text(
                "SELECT count(DISTINCT user_id) FROM user_sessions "
                "WHERE started_at < :end AND COALESCE(ended_at, last_seen_at) >= :start"
                + src
                + ws
            ),
            params,
        )
        or 0
    )


async def active_summary(
    conn: AsyncConnection,
    rng: DateRange,
    *,
    workspace_id: str | None,
    platform: str | None,
) -> dict[str, object]:
    if platform == "android":
        return {
            "available": False,
            "reason": "Android app sessions are not instrumented; telemetry currently records web and desktop sources only.",
            "dau": None,
            "mau": None,
            "totalSessions": None,
            "avgSessionMinutes": None,
        }

    last_day_start = datetime.combine(rng.to_date, datetime.min.time(), tzinfo=timezone.utc)
    last_day_end = last_day_start + timedelta(days=1)
    if rng.to_date >= datetime.now(timezone.utc).date():
        last_day_end = datetime.now(timezone.utc)
    prev_day_start = last_day_start - timedelta(days=1)

    mau_start = rng.end - timedelta(days=30)
    prev_mau_start = mau_start - timedelta(days=30)
    prev_mau_end = mau_start

    src, params = _source_filter(platform)
    ws, ws_params = _workspace_filter(workspace_id)
    base_params = {**params, **ws_params}

    dau = await _distinct_users(
        conn,
        start=last_day_start,
        end=max(last_day_end, last_day_start + timedelta(microseconds=1)),
        workspace_id=workspace_id,
        platform=platform,
    )
    prev_dau = await _distinct_users(
        conn,
        start=prev_day_start,
        end=last_day_start,
        workspace_id=workspace_id,
        platform=platform,
    )
    mau = await _distinct_users(
        conn,
        start=mau_start,
        end=rng.end,
        workspace_id=workspace_id,
        platform=platform,
    )
    prev_mau = await _distinct_users(
        conn,
        start=prev_mau_start,
        end=prev_mau_end,
        workspace_id=workspace_id,
        platform=platform,
    )
    range_users = await _distinct_users(
        conn,
        start=rng.start,
        end=rng.end,
        workspace_id=workspace_id,
        platform=platform,
    )

    summary = (
        await conn.execute(
            text(
                "SELECT count(*) AS sessions, "
                "COALESCE(avg(NULLIF(active_ms, 0)), 0) AS avg_active_ms "
                "FROM user_sessions WHERE started_at >= :start AND started_at < :end"
                + src
                + ws
            ),
            {**base_params, "start": rng.start, "end": rng.end},
        )
    ).mappings().one()

    daily = (
        await conn.execute(
            text(
                "SELECT date_trunc('day', started_at)::date AS day, "
                "count(DISTINCT user_id) AS active_users, count(*) AS sessions "
                "FROM user_sessions WHERE started_at >= :start AND started_at < :end"
                + src
                + ws
                + " GROUP BY 1 ORDER BY 1"
            ),
            {**base_params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()

    return {
        "available": True,
        "reason": None,
        "dau": dau,
        "prevDau": prev_dau,
        "mau": mau,
        "prevMau": prev_mau,
        "rangeUsers": range_users,
        "totalSessions": int(summary["sessions"] or 0),
        "avgSessionMinutes": round(float(summary["avg_active_ms"] or 0) / 60_000, 1),
        "daily": [
            {
                "date": row["day"].isoformat(),
                "activeUsers": int(row["active_users"] or 0),
                "sessions": int(row["sessions"] or 0),
            }
            for row in daily
        ],
    }


async def active_user_ids(
    conn: AsyncConnection,
    *,
    user_ids: list[str],
    start: datetime,
    end: datetime,
    workspace_id: str | None,
    platform: str | None,
) -> list[str]:
    """Membership ids active in the period among the supplied new accounts.

    The ids come from authdb (a different database), so this is a two-step
    intersection, not a cross-database join pretending to be one.
    """
    if not user_ids:
        return []
    src, params = _source_filter(platform)
    ws, ws_params = _workspace_filter(workspace_id)
    params.update(ws_params)
    params.update({"ids": user_ids, "start": start, "end": end})
    rows = (
        await conn.execute(
            text(
                "SELECT DISTINCT user_id FROM user_sessions "
                "WHERE user_id::text = ANY(:ids) "
                "AND started_at < :end AND COALESCE(ended_at, last_seen_at) >= :start"
                + src
                + ws
            ),
            params,
        )
    ).all()
    return [str(row[0]) for row in rows]


async def user_activity_map(
    conn: AsyncConnection, *, user_ids: list[str], rng: DateRange
) -> dict[str, dict[str, object]]:
    if not user_ids:
        return {}
    rows = (
        await conn.execute(
            text(
                "SELECT user_id, max(last_seen_at) AS last_seen, count(*) AS sessions, "
                "array_agg(DISTINCT source) AS sources, max(active_ms) AS active_ms "
                "FROM user_sessions WHERE user_id::text = ANY(:ids) "
                "AND started_at < :end AND COALESCE(ended_at, last_seen_at) >= :start "
                "GROUP BY user_id"
            ),
            {"ids": user_ids, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    return {
        str(row["user_id"]): {
            "lastSeenAt": row["last_seen"].isoformat() if row["last_seen"] else None,
            "sessions": int(row["sessions"] or 0),
            "platforms": list(row["sources"] or []),
            "maxSessionMinutes": round(float(row["active_ms"] or 0) / 60_000, 1),
        }
        for row in rows
    }


async def workspace_activity_map(
    conn: AsyncConnection, *, org_ids: list[str], rng: DateRange
) -> dict[str, dict[str, object]]:
    if not org_ids:
        return {}
    rows = (
        await conn.execute(
            text(
                "SELECT org_id, count(DISTINCT user_id) AS active_users, count(*) AS sessions, "
                "COALESCE(avg(NULLIF(active_ms, 0)), 0) AS avg_active_ms "
                "FROM user_sessions WHERE org_id::text = ANY(:ids) "
                "AND started_at < :end AND COALESCE(ended_at, last_seen_at) >= :start "
                "GROUP BY org_id"
            ),
            {"ids": org_ids, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    return {
        str(row["org_id"]): {
            "activeUsers": int(row["active_users"] or 0),
            "sessions": int(row["sessions"] or 0),
            "avgSessionMinutes": round(float(row["avg_active_ms"] or 0) / 60_000, 1),
        }
        for row in rows
    }


async def workspace_platform_map(
    conn: AsyncConnection, *, org_ids: list[str], rng: DateRange
) -> dict[str, dict[str, int]]:
    if not org_ids:
        return {}
    rows = (
        await conn.execute(
            text(
                "SELECT org_id, source, count(DISTINCT user_id) AS users "
                "FROM user_sessions WHERE org_id::text = ANY(:ids) "
                "AND started_at < :end AND COALESCE(ended_at, last_seen_at) >= :start "
                "GROUP BY org_id, source"
            ),
            {"ids": org_ids, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    out: dict[str, dict[str, int]] = {}
    for row in rows:
        out.setdefault(str(row["org_id"]), {})[str(row["source"])] = int(row["users"] or 0)
    return out


async def platform_breakdown(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None
) -> list[dict[str, object]]:
    ws, ws_params = _workspace_filter(workspace_id)
    rows = (
        await conn.execute(
            text(
                "SELECT source, count(DISTINCT user_id) AS users, count(*) AS sessions, "
                "COALESCE(avg(NULLIF(active_ms, 0)), 0) AS avg_active_ms "
                "FROM user_sessions WHERE started_at < :end "
                "AND COALESCE(ended_at, last_seen_at) >= :start"
                + ws
                + " GROUP BY source ORDER BY source"
            ),
            {**ws_params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    labels = {"web": "Website", "desktop": "Desktop application"}
    out = [
        {
            "platform": labels.get(str(row["source"]), str(row["source"])),
            "key": str(row["source"]),
            "users": int(row["users"] or 0),
            "sessions": int(row["sessions"] or 0),
            "avgSessionMinutes": round(float(row["avg_active_ms"] or 0) / 60_000, 1),
            "available": True,
            "reason": None,
        }
        for row in rows
    ]
    # Android is a real target platform with no telemetry source yet. Saying so
    # explicitly is more useful than omitting it and letting the UI imply there
    # were zero Android sessions.
    out.append(
        {
            "platform": "Android application",
            "key": "android",
            "users": None,
            "sessions": None,
            "avgSessionMinutes": None,
            "available": False,
            "reason": "Android sessions are not instrumented (telemetry source is web|desktop only).",
        }
    )
    return out


async def browser_breakdown(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None
) -> list[dict[str, object]]:
    ws, ws_params = _workspace_filter(workspace_id)
    rows = (
        await conn.execute(
            text(
                "SELECT split_part(device_label, ' · ', 1) AS label, count(*) AS sessions, "
                "count(DISTINCT user_id) AS users FROM user_sessions "
                "WHERE source = 'web' AND started_at >= :start AND started_at < :end"
                + ws
                + " GROUP BY 1 ORDER BY sessions DESC"
            ),
            {**ws_params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    return [
        {
            "browser": (row["label"] or "Unknown"),
            "sessions": int(row["sessions"] or 0),
            "users": int(row["users"] or 0),
        }
        for row in rows
    ]


async def os_breakdown(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None
) -> dict[str, list[dict[str, object]]]:
    ws, ws_params = _workspace_filter(workspace_id)
    rows = (
        await conn.execute(
            text(
                "SELECT source, split_part(device_label, ' · ', 2) AS label, count(*) AS sessions "
                "FROM user_sessions WHERE started_at >= :start AND started_at < :end"
                + ws
                + " GROUP BY 1, 2 ORDER BY sessions DESC"
            ),
            {**ws_params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    out: dict[str, list[dict[str, object]]] = {"desktop": [], "web": []}
    for row in rows:
        key = str(row["source"])
        out.setdefault(key, []).append(
            {"os": row["label"] or "Unknown", "sessions": int(row["sessions"] or 0)}
        )
    return out


async def module_usage(
    conn: AsyncConnection,
    rng: DateRange,
    *,
    workspace_id: str | None,
    limit: int = 50,
) -> dict[str, object]:
    """Action and surface counts from the durable daily rollups.

    The rollup stores JSON objects of count maps; expanding them with
    jsonb_each_text is what makes "which actions are used" answerable without
    scanning every raw event. Unique-user counts require scanning the rows
    that contain the key, which we cap with the same date range.
    """
    ws, ws_params = _workspace_filter(workspace_id)
    actions = (
        await conn.execute(
            text(
                "SELECT key AS name, SUM(value::bigint) AS events, "
                "COUNT(DISTINCT (org_id, user_id)) AS unique_actors, "
                "COUNT(DISTINCT org_id) AS unique_workspaces "
                "FROM activity_daily d, LATERAL jsonb_each_text(d.by_action) "
                "WHERE d.day >= :start_day AND d.day <= :end_day"
                + (" AND d.org_id = :workspace" if workspace_id else "")
                + " GROUP BY key ORDER BY events DESC LIMIT :limit"
            ),
            {
                **ws_params,
                "start_day": rng.from_date,
                "end_day": rng.to_date,
                "limit": limit,
            },
        )
    ).mappings().all()
    surfaces = (
        await conn.execute(
            text(
                "SELECT key AS name, SUM(value::bigint) AS events, "
                "COUNT(DISTINCT (org_id, user_id)) AS unique_actors, "
                "COUNT(DISTINCT org_id) AS unique_workspaces "
                "FROM activity_daily d, LATERAL jsonb_each_text(d.by_surface) "
                "WHERE d.day >= :start_day AND d.day <= :end_day"
                + (" AND d.org_id = :workspace" if workspace_id else "")
                + " GROUP BY key ORDER BY events DESC LIMIT :limit"
            ),
            {
                **ws_params,
                "start_day": rng.from_date,
                "end_day": rng.to_date,
                "limit": limit,
            },
        )
    ).mappings().all()
    return {
        "actions": [
            {
                "key": row["name"],
                "name": row["name"],
                "events": int(row["events"] or 0),
                "uniqueUsers": int(row["unique_actors"] or 0),
                "uniqueWorkspaces": int(row["unique_workspaces"] or 0),
            }
            for row in actions
        ],
        "surfaces": [
            {
                "key": row["name"],
                "name": row["name"],
                "events": int(row["events"] or 0),
                "uniqueUsers": int(row["unique_actors"] or 0),
                "uniqueWorkspaces": int(row["unique_workspaces"] or 0),
            }
            for row in surfaces
        ],
    }


async def daily_activity(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None
) -> list[dict[str, object]]:
    ws, ws_params = _workspace_filter(workspace_id)
    rows = (
        await conn.execute(
            text(
                "SELECT day, count(DISTINCT user_id) AS active_users, "
                "SUM(events_count) AS events, SUM(active_ms) AS active_ms "
                "FROM activity_daily WHERE day >= :start_day AND day <= :end_day"
                + ws
                + " GROUP BY day ORDER BY day"
            ),
            {**ws_params, "start_day": rng.from_date, "end_day": rng.to_date},
        )
    ).mappings().all()
    return [
        {
            "date": row["day"].isoformat(),
            "activeUsers": int(row["active_users"] or 0),
            "events": int(row["events"] or 0),
            "activeMinutes": round(float(row["active_ms"] or 0) / 60_000, 1),
        }
        for row in rows
    ]


async def geo_prefixes(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None, limit: int = 100
) -> dict[str, object]:
    """Coarse network-prefix distribution, NOT a country breakdown.

    There is no GeoIP provider configured. Returning prefixes as "geography"
    would be misleading, so the caller marks country/region unavailable and
    this is shown as an explicitly approximate network bucket for security
    operators.
    """
    ws, ws_params = _workspace_filter(workspace_id)
    rows = (
        await conn.execute(
            text(
                "SELECT COALESCE(ip_prefix, 'unknown') AS prefix, "
                "count(*) AS sessions, count(DISTINCT user_id) AS users "
                "FROM user_sessions WHERE started_at >= :start AND started_at < :end"
                + ws
                + " GROUP BY 1 ORDER BY sessions DESC LIMIT :limit"
            ),
            {**ws_params, "start": rng.start, "end": rng.end, "limit": limit},
        )
    ).mappings().all()
    return {
        "prefixes": [
            {
                "prefix": str(row["prefix"]),
                "sessions": int(row["sessions"] or 0),
                "users": int(row["users"] or 0),
            }
            for row in rows
        ],
        "countries": [],
        "cities": [],
    }
