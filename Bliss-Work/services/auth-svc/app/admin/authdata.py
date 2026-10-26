"""Authdb reads: accounts, workspaces, and their creation trends.

Users' email/display name are encrypted at rest with a per-org DEK (migration
0002). The admin list decrypts only the page being returned, and falls back to
the username if a legacy/undecryptable value is present rather than failing the
whole page. This is a PII-bearing response restricted to `super_admin`.
"""
from __future__ import annotations

from datetime import datetime
from typing import Any

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from crypto import cryptor

from .common import DateRange


async def account_summary(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None
) -> dict[str, object]:
    user_ws = " AND u.org_id = :workspace" if workspace_id else ""
    org_ws = " AND id = :workspace" if workspace_id else ""
    params: dict[str, Any] = {"start": rng.start, "end": rng.end}
    if workspace_id:
        params["workspace"] = workspace_id

    accounts_cte = (
        "WITH registered_accounts AS ("
        "SELECT COALESCE(u.identity_id, u.id) AS identity_id, MIN(u.created_at) AS created_at "
        "FROM users u JOIN orgs o ON o.id = u.org_id "
        "WHERE u.removed_at IS NULL AND o.deleted_at IS NULL"
        + user_ws
        + " GROUP BY COALESCE(u.identity_id, u.id)) "
    )
    total_users = int(
        await conn.scalar(
            text(accounts_cte + "SELECT count(*) FROM registered_accounts"),
            params,
        )
        or 0
    )
    users_at_start = int(
        await conn.scalar(
            text(accounts_cte + "SELECT count(*) FROM registered_accounts WHERE created_at < :start"),
            params,
        )
        or 0
    )
    new_users = int(
        await conn.scalar(
            text(accounts_cte + "SELECT count(*) FROM registered_accounts WHERE created_at >= :start AND created_at < :end"),
            params,
        )
        or 0
    )
    prev_new_users = int(
        await conn.scalar(
            text(
                accounts_cte
                + "SELECT count(*) FROM registered_accounts WHERE created_at >= :prev_start AND created_at < :prev_end"
            ),
            {**params, "prev_start": rng.prev_start, "prev_end": rng.prev_end},
        )
        or 0
    )

    total_workspaces = int(
        await conn.scalar(
            text("SELECT count(*) FROM orgs WHERE deleted_at IS NULL" + org_ws),
            {"workspace": workspace_id} if workspace_id else {},
        )
        or 0
    )
    workspaces_at_start = int(
        await conn.scalar(
            text("SELECT count(*) FROM orgs WHERE deleted_at IS NULL AND created_at < :start" + org_ws),
            params,
        )
        or 0
    )
    new_workspaces = int(
        await conn.scalar(
            text(
                "SELECT count(*) FROM orgs WHERE deleted_at IS NULL "
                "AND created_at >= :start AND created_at < :end" + org_ws
            ),
            params,
        )
        or 0
    )

    user_series = (
        await conn.execute(
            text(
                accounts_cte
                + "SELECT created_at::date AS day, count(*) AS users FROM registered_accounts "
                "WHERE created_at >= :start AND created_at < :end GROUP BY 1 ORDER BY 1"
            ),
            params,
        )
    ).mappings().all()
    workspace_series = (
        await conn.execute(
            text(
                "SELECT created_at::date AS day, count(*) AS workspaces FROM orgs "
                "WHERE deleted_at IS NULL AND created_at >= :start AND created_at < :end" + org_ws
                + " GROUP BY 1 ORDER BY 1"
            ),
            params,
        )
    ).mappings().all()
    plans = (
        await conn.execute(
            text(
                "SELECT plan, count(*) AS count FROM orgs "
                "WHERE deleted_at IS NULL" + org_ws + " GROUP BY plan ORDER BY count DESC"
            ),
            {"workspace": workspace_id} if workspace_id else {},
        )
    ).mappings().all()

    # New user ids are needed by the telemetry layer to answer "of the accounts
    # created in this range, how many actually showed up?" without a
    # cross-database join that does not exist.
    new_accounts = (
        await conn.execute(
            text(
                accounts_cte
                + "SELECT DISTINCT u.id, u.identity_id FROM users u "
                "JOIN orgs o ON o.id = u.org_id "
                "JOIN registered_accounts a ON a.identity_id = COALESCE(u.identity_id, u.id) "
                "WHERE u.removed_at IS NULL AND o.deleted_at IS NULL "
                "AND a.created_at >= :start AND a.created_at < :end"
                + user_ws
            ),
            params,
        )
    ).mappings().all()
    new_user_ids = [str(row["id"]) for row in new_accounts]
    new_user_identity_by_membership = {
        str(row["id"]): str(row["identity_id"] or row["id"]) for row in new_accounts
    }

    return {
        "totalUsers": total_users,
        "usersAtRangeStart": users_at_start,
        "newUsers": new_users,
        "prevNewUsers": prev_new_users,
        "totalWorkspaces": total_workspaces,
        "workspacesAtRangeStart": workspaces_at_start,
        "newWorkspaces": new_workspaces,
        "newUserIds": new_user_ids,
        "newUserIdentityByMembership": new_user_identity_by_membership,
        "userSeries": [
            {"date": row["day"].isoformat(), "newUsers": int(row["users"] or 0)}
            for row in user_series
        ],
        "workspaceSeries": [
            {"date": row["day"].isoformat(), "newWorkspaces": int(row["workspaces"] or 0)}
            for row in workspace_series
        ],
        "plans": [{"plan": row["plan"], "count": int(row["count"] or 0)} for row in plans],
    }


async def list_users(
    conn: AsyncConnection,
    *,
    q: str | None,
    workspace_id: str | None,
    status: str | None,
    page: int,
    page_size: int,
) -> tuple[list[dict[str, object]], int]:
    clauses: list[str] = ["o.deleted_at IS NULL"]
    params: dict[str, Any] = {"limit": page_size, "offset": (page - 1) * page_size}
    if status != "removed":
        clauses.append("u.removed_at IS NULL")
    if workspace_id:
        clauses.append("u.org_id = :workspace")
        params["workspace"] = workspace_id
    if status:
        clauses.append("u.status = :status")
        params["status"] = status
    if q:
        clauses.append("(u.username ILIKE :q OR u.email ILIKE :q OR u.email_bidx = :bidx)")
        params["q"] = f"%{q}%"
        try:
            params["bidx"] = cryptor.blind_index(q.strip().lower())
        except Exception:
            params["bidx"] = None
    where = (" WHERE " + " AND ".join(clauses)) if clauses else ""

    total = int(
        await conn.scalar(
            text("SELECT count(*) FROM users u JOIN orgs o ON o.id = u.org_id" + where),
            params,
        )
        or 0
    )
    rows = (
        await conn.execute(
            text(
                "SELECT u.id, u.org_id, u.username, u.email, u.email_enc, u.display_name, "
                "u.display_name_enc, u.status, u.created_at, u.email_verified, "
                "o.name AS org_name, o.plan, "
                "COALESCE(array_agg(r.name) FILTER (WHERE r.name IS NOT NULL), '{}') AS roles "
                "FROM users u JOIN orgs o ON o.id = u.org_id "
                "LEFT JOIN user_roles ur ON ur.user_id = u.id AND ur.org_id = u.org_id "
                "LEFT JOIN roles r ON r.id = ur.role_id"
                + where
                + " GROUP BY u.id, u.org_id, u.username, u.email, u.email_enc, u.display_name, "
                "u.display_name_enc, u.status, u.created_at, u.email_verified, o.name, o.plan "
                "ORDER BY u.created_at DESC LIMIT :limit OFFSET :offset"
            ),
            params,
        )
    ).mappings().all()

    items: list[dict[str, object]] = []
    for row in rows:
        email = row["email"]
        display = row["display_name"]
        if not email and row["email_enc"]:
            try:
                email = await cryptor.decrypt(conn, str(row["org_id"]), row["email_enc"])
            except Exception:
                email = None
        if not display and row["display_name_enc"]:
            try:
                display = await cryptor.decrypt(conn, str(row["org_id"]), row["display_name_enc"])
            except Exception:
                display = None
        items.append(
            {
                "id": str(row["id"]),
                "workspaceId": str(row["org_id"]),
                "workspaceName": row["org_name"],
                "username": row["username"],
                "displayName": display or row["username"],
                "email": email,
                "roles": list(row["roles"] or []),
                "status": row["status"],
                "emailVerified": bool(row["email_verified"]),
                "plan": row["plan"],
                "createdAt": row["created_at"].isoformat(),
            }
        )
    return items, total


async def list_workspaces(
    conn: AsyncConnection,
    *,
    q: str | None,
    page: int,
    page_size: int,
) -> tuple[list[dict[str, object]], int]:
    clauses: list[str] = ["o.deleted_at IS NULL"]
    params: dict[str, Any] = {"limit": page_size, "offset": (page - 1) * page_size}
    if q:
        clauses.append("(o.name ILIKE :q OR o.slug::text ILIKE :q)")
        params["q"] = f"%{q}%"
    where = " WHERE " + " AND ".join(clauses)

    total = int(await conn.scalar(text("SELECT count(*) FROM orgs o" + where), params) or 0)
    rows = (
        await conn.execute(
            text(
                "SELECT o.id, o.name, o.slug, o.plan, o.created_at, o.created_by, "
                "count(DISTINCT u.id) FILTER (WHERE u.removed_at IS NULL) AS members, "
                "count(DISTINCT u.id) FILTER (WHERE u.removed_at IS NULL AND u.status = 'active') AS active_members "
                "FROM orgs o LEFT JOIN users u ON u.org_id = o.id"
                + where
                + " GROUP BY o.id, o.name, o.slug, o.plan, o.created_at, o.created_by "
                "ORDER BY o.created_at DESC LIMIT :limit OFFSET :offset"
            ),
            params,
        )
    ).mappings().all()
    return (
        [
            {
                "id": str(row["id"]),
                "name": row["name"],
                "slug": row["slug"],
                "plan": row["plan"],
                "members": int(row["members"] or 0),
                "activeMembers": int(row["active_members"] or 0),
                "ownerId": str(row["created_by"]) if row["created_by"] else None,
                "createdAt": row["created_at"].isoformat(),
            }
            for row in rows
        ],
        total,
    )


async def failed_logins_since(conn: AsyncConnection, since: datetime) -> int:
    return int(
        await conn.scalar(
            text(
                "SELECT count(*) FROM audit_log WHERE action = 'auth.login_failed' AND at >= :since"
            ),
            {"since": since},
        )
        or 0
    )


async def export_users(conn: AsyncConnection, *, limit: int = 20_000) -> list[dict[str, object]]:
    items, _ = await list_users(
        conn, q=None, workspace_id=None, status=None, page=1, page_size=min(limit, 200)
    )
    # Export is intentionally capped at the same page limit as the endpoint;
    # a full-table decrypt loop is not a safe synchronous request path. The CSV
    # route returns a clear truncation note in the response.
    return items
