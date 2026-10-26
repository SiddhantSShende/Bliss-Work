"""Exemption policy: validation, precedence, and the enforcement check.

Policy (also documented in migration 0023):

    feature > module > user > workspace

The most specific live exemption wins. A user/workspace exemption covers all
modules/features for that subject; module covers every feature in that module;
feature covers exactly one feature. Same-scope/same-target overlapping grants
are rejected while either is live, so two rows cannot stack into a double
benefit.

The check endpoint in this module is the contract a credit-enforcement service
should call. It is server-side and consumes a usage slot atomically when
``consume=true``; there is no frontend-only toggle.
"""
from __future__ import annotations

import uuid
from datetime import datetime, timedelta, timezone
from typing import Literal

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

Scope = Literal["user", "workspace", "module", "feature"]
PRECEDENCE: dict[str, int] = {"feature": 0, "module": 1, "user": 2, "workspace": 3}
PRECEDENCE_LABEL = "feature > module > user > workspace"

_STATUS_SQL = """
CASE
  WHEN revoked_at IS NOT NULL THEN 'revoked'
  WHEN expires_at IS NOT NULL AND expires_at <= now() THEN 'expired'
  WHEN usage_limit IS NOT NULL AND usage_count >= usage_limit THEN 'exhausted'
  WHEN starts_at > now() THEN 'scheduled'
  ELSE 'active'
END
"""

_LIVE_SQL = """
revoked_at IS NULL
AND starts_at <= now()
AND (expires_at IS NULL OR expires_at > now())
AND (usage_limit IS NULL OR usage_count < usage_limit)
"""


class ExemptionError(ValueError):
    pass


def _iso(value: datetime | None) -> str | None:
    return value.astimezone(timezone.utc).isoformat() if value else None


def serialize_exemption(row: object) -> dict[str, object]:
    r = row  # mapping
    target = None
    scope = r["scope"]
    if scope == "user":
        target = str(r["user_id"])
    elif scope == "workspace":
        target = str(r["workspace_id"])
    elif scope == "module":
        target = r["module_key"]
    elif scope == "feature":
        target = f'{r["module_key"]}:{r["feature_key"]}'
    return {
        "id": str(r["id"]),
        "scope": scope,
        "target": target,
        "userId": str(r["user_id"]) if r["user_id"] else None,
        "workspaceId": str(r["workspace_id"]) if r["workspace_id"] else None,
        "moduleKey": r["module_key"],
        "featureKey": r["feature_key"],
        "startsAt": _iso(r["starts_at"]),
        "expiresAt": _iso(r["expires_at"]),
        "usageLimit": int(r["usage_limit"]) if r["usage_limit"] is not None else None,
        "usageCount": int(r["usage_count"] or 0),
        "reason": r["reason"],
        "status": r["status"],
        "createdBy": r["created_by"],
        "createdByEmail": r["created_by_email"],
        "approvedBy": r["approved_by"],
        "approvedByEmail": r["approved_by_email"],
        "approvedAt": _iso(r["approved_at"]),
        "revokedBy": r["revoked_by"],
        "revokedAt": _iso(r["revoked_at"]),
        "revokeReason": r["revoke_reason"],
        "createdAt": _iso(r["created_at"]),
        "updatedAt": _iso(r["updated_at"]),
    }


def _uuid_value(value: str | None, field: str) -> str | None:
    """Validate a client-supplied id before it reaches a uuid column.

    Postgres raises a DataError for a malformed uuid, which would surface as a
    500. These ids are API input, so reject them as a normal 400 instead.
    """
    if value is None:
        return None
    try:
        return str(uuid.UUID(str(value)))
    except (AttributeError, TypeError, ValueError) as exc:
        raise ExemptionError(f"{field} must be a valid UUID") from exc


def _validate_target(
    *,
    scope: Scope,
    user_id: str | None,
    workspace_id: str | None,
    module_key: str | None,
    feature_key: str | None,
) -> tuple[str | None, str | None, str | None, str | None]:
    user_id = _uuid_value(user_id, "user_id")
    workspace_id = _uuid_value(workspace_id, "workspace_id")
    module_key = module_key.strip() if module_key else None
    feature_key = feature_key.strip() if feature_key else None
    if scope == "user":
        if not user_id or workspace_id or module_key or feature_key:
            raise ExemptionError("a user exemption requires user_id only")
        return user_id, None, None, None
    if scope == "workspace":
        if not workspace_id or user_id or module_key or feature_key:
            raise ExemptionError("a workspace exemption requires workspace_id only")
        return None, workspace_id, None, None
    if scope == "module":
        if not module_key or feature_key or user_id or workspace_id:
            raise ExemptionError("a module exemption requires module_key only")
        return None, None, module_key, None
    if not module_key or not feature_key or user_id or workspace_id:
        raise ExemptionError("a feature exemption requires module_key and feature_key")
    return None, None, module_key, feature_key


async def list_exemptions(
    conn: AsyncConnection,
    *,
    scope: str | None,
    status: str | None,
    q: str | None,
    page: int,
    page_size: int,
) -> tuple[list[dict[str, object]], int]:
    clauses: list[str] = []
    params: dict[str, object] = {"limit": page_size, "offset": (page - 1) * page_size}
    if scope:
        clauses.append("scope = :scope")
        params["scope"] = scope
    if q:
        clauses.append(
            "(COALESCE(module_key, '') ILIKE :q OR COALESCE(feature_key, '') ILIKE :q "
            "OR reason ILIKE :q OR COALESCE(user_id::text, '') = :exact "
            "OR COALESCE(workspace_id::text, '') = :exact)"
        )
        params["q"] = f"%{q}%"
        params["exact"] = q
    # Status is derived; filtering happens in an outer query so the same
    # expression drives both the projection and the filter.
    inner = "SELECT *, " + _STATUS_SQL + " AS status FROM admin_exemptions"
    if clauses:
        inner += " WHERE " + " AND ".join(clauses)
    status_clause = " WHERE status = :status" if status else ""
    if status:
        params["status"] = status
    total = int(
        await conn.scalar(text(f"SELECT count(*) FROM ({inner}) x" + status_clause), params) or 0
    )
    rows = (
        await conn.execute(
            text(
                f"SELECT * FROM ({inner}) x" + status_clause
                + " ORDER BY CASE status WHEN 'active' THEN 0 WHEN 'scheduled' THEN 1 "
                "WHEN 'exhausted' THEN 2 WHEN 'expired' THEN 3 ELSE 4 END, "
                "created_at DESC LIMIT :limit OFFSET :offset"
            ),
            params,
        )
    ).mappings().all()
    return [serialize_exemption(row) for row in rows], total


async def exemption_stats(conn: AsyncConnection) -> dict[str, object]:
    rows = (
        await conn.execute(
            text(
                "SELECT " + _STATUS_SQL + " AS status, scope, count(*) AS count, "
                "COALESCE(SUM(usage_count), 0) AS usage FROM admin_exemptions GROUP BY 1, 2"
            )
        )
    ).mappings().all()
    by_status: dict[str, int] = {}
    by_scope: dict[str, int] = {}
    usage = 0
    for row in rows:
        by_status[row["status"]] = by_status.get(row["status"], 0) + int(row["count"] or 0)
        by_scope[row["scope"]] = by_scope.get(row["scope"], 0) + int(row["count"] or 0)
        usage += int(row["usage"] or 0)
    expiring = int(
        await conn.scalar(
            text(
                "SELECT count(*) FROM admin_exemptions WHERE revoked_at IS NULL "
                "AND expires_at IS NOT NULL AND expires_at > now() "
                "AND expires_at <= now() + interval '7 days'"
            )
        )
        or 0
    )
    modules = (
        await conn.execute(
            text(
                "SELECT COALESCE(module_key, '(all modules)') AS module, "
                "COUNT(*) AS exemptions, COALESCE(SUM(usage_count), 0) AS usage "
                "FROM admin_exemptions WHERE revoked_at IS NULL GROUP BY 1 "
                "ORDER BY usage DESC, exemptions DESC LIMIT 10"
            )
        )
    ).mappings().all()
    return {
        "active": by_status.get("active", 0),
        "scheduled": by_status.get("scheduled", 0),
        "exhausted": by_status.get("exhausted", 0),
        "expired": by_status.get("expired", 0),
        "revoked": by_status.get("revoked", 0),
        "total": sum(by_status.values()),
        "usageEvents": usage,
        "expiringSoon": expiring,
        "byStatus": by_status,
        "byScope": by_scope,
        "mostExemptedModules": [
            {
                "moduleKey": row["module"],
                "exemptions": int(row["exemptions"] or 0),
                "usage": int(row["usage"] or 0),
            }
            for row in modules
        ],
        "creditsSaved": None,
        "creditsSavedReason": (
            "No per-usage credit price is recorded alongside exemption consumption, so "
            "the credits that would otherwise have been charged cannot be calculated."
        ),
        "precedence": PRECEDENCE_LABEL,
    }


async def create_exemption(
    conn: AsyncConnection,
    *,
    scope: Scope,
    user_id: str | None,
    workspace_id: str | None,
    module_key: str | None,
    feature_key: str | None,
    starts_at: datetime | None,
    expires_at: datetime | None,
    usage_limit: int | None,
    reason: str,
    actor_id: str,
    actor_email: str | None,
    approved_by: str,
    approved_by_email: str | None,
) -> dict[str, object]:
    user_id, workspace_id, module_key, feature_key = _validate_target(
        scope=scope,
        user_id=user_id,
        workspace_id=workspace_id,
        module_key=module_key,
        feature_key=feature_key,
    )
    if not reason.strip():
        raise ExemptionError("a reason is required")
    now = datetime.now(timezone.utc)
    # A grant with no start time is "now". Subtract a second so the INSERT's
    # status expression (starts_at > now()) cannot race the Python timestamp
    # by microseconds and return a freshly created grant as "scheduled".
    starts_at = starts_at or (now - timedelta(seconds=1))
    if starts_at.tzinfo is None:
        raise ExemptionError("starts_at must include a timezone")
    if expires_at is not None:
        if expires_at.tzinfo is None:
            raise ExemptionError("expires_at must include a timezone")
        if expires_at <= starts_at:
            raise ExemptionError("expires_at must be after starts_at")
    if usage_limit is not None and usage_limit <= 0:
        raise ExemptionError("usage_limit must be positive")

    if scope == "user":
        exists = await conn.scalar(text("SELECT 1 FROM users WHERE id = :id"), {"id": user_id})
        if not exists:
            raise ExemptionError("user not found")
    if scope == "workspace":
        exists = await conn.scalar(text("SELECT 1 FROM orgs WHERE id = :id"), {"id": workspace_id})
        if not exists:
            raise ExemptionError("workspace not found")

    key = f"{scope}:{user_id or workspace_id or ''}:{module_key or ''}:{feature_key or ''}"
    # Serialise same-key grants. Advisory xact locks are released at commit and
    # stay correct under transaction pooling, unlike session locks.
    await conn.execute(text("SELECT pg_advisory_xact_lock(hashtext(:k))"), {"k": f"exemption:{key}"})
    overlap = await conn.scalar(
        text(
            "SELECT id FROM admin_exemptions WHERE exemption_key = :key AND revoked_at IS NULL "
            "AND tstzrange(starts_at, COALESCE(expires_at, 'infinity'::timestamptz), '[)') "
            "&& tstzrange(:starts, COALESCE(CAST(:expires AS timestamptz), 'infinity'::timestamptz), '[)') "
            "LIMIT 1"
        ),
        {"key": key, "starts": starts_at, "expires": expires_at},
    )
    if overlap:
        raise ExemptionError(
            "an overlapping exemption already exists for this exact target; "
            "edit or revoke it instead of stacking a second grant"
        )

    row = (
        await conn.execute(
            text(
                "INSERT INTO admin_exemptions "
                "(id, scope, user_id, workspace_id, module_key, feature_key, starts_at, expires_at, "
                " usage_limit, reason, created_by, created_by_email, approved_by, approved_by_email, approved_at) "
                "VALUES (:id, :scope, :uid, :wid, :module, :feature, :starts, :expires, :limit, :reason, "
                "        :actor, :actor_email, :approver, :approver_email, now()) "
                "RETURNING *, " + _STATUS_SQL + " AS status"
            ),
            {
                "id": str(uuid.uuid4()),
                "scope": scope,
                "uid": user_id,
                "wid": workspace_id,
                "module": module_key,
                "feature": feature_key,
                "starts": starts_at,
                "expires": expires_at,
                "limit": usage_limit,
                "reason": reason.strip(),
                "actor": actor_id,
                "actor_email": actor_email,
                "approver": approved_by,
                "approver_email": approved_by_email,
            },
        )
    ).mappings().one()
    return serialize_exemption(row)


async def revoke_exemption(
    conn: AsyncConnection,
    *,
    exemption_id: str,
    actor_id: str,
    actor_email: str | None,
    reason: str,
) -> dict[str, object] | None:
    if not reason.strip():
        raise ExemptionError("a revocation reason is required")
    exemption_id = _uuid_value(exemption_id, "exemption_id") or ""
    row = (
        await conn.execute(
            text(
                "UPDATE admin_exemptions SET revoked_at = now(), revoked_by = :actor, "
                "revoked_by_email = :email, revoke_reason = :reason, updated_at = now() "
                "WHERE id = :id AND revoked_at IS NULL "
                "RETURNING *, " + _STATUS_SQL + " AS status"
            ),
            {"id": exemption_id, "actor": actor_id, "email": actor_email, "reason": reason.strip()},
        )
    ).mappings().first()
    return serialize_exemption(row) if row else None


async def effective_exemption(
    conn: AsyncConnection,
    *,
    user_id: str | None,
    workspace_id: str | None,
    module_key: str | None,
    feature_key: str | None,
    consume: bool,
) -> dict[str, object] | None:
    """Resolve the most specific live exemption and optionally consume a slot.

    A feature match needs module+feature; a module match needs module; user and
    workspace matches need the corresponding subject id. Missing context simply
    skips that level rather than guessing.
    """
    user_id = _uuid_value(user_id, "user_id")
    workspace_id = _uuid_value(workspace_id, "workspace_id")
    module_key = module_key.strip() if module_key else None
    feature_key = feature_key.strip() if feature_key else None

    candidates: list[tuple[str, dict[str, object]]] = []
    if feature_key and module_key:
        candidates.append(
            (
                "feature",
                {"sql": "scope = 'feature' AND module_key = :module AND feature_key = :feature",
                 "params": {"module": module_key, "feature": feature_key}},
            )
        )
    if module_key:
        candidates.append(
            ("module", {"sql": "scope = 'module' AND module_key = :module", "params": {"module": module_key}})
        )
    if user_id:
        candidates.append(("user", {"sql": "scope = 'user' AND user_id = :uid", "params": {"uid": user_id}}))
    if workspace_id:
        candidates.append(
            ("workspace", {"sql": "scope = 'workspace' AND workspace_id = :wid", "params": {"wid": workspace_id}})
        )

    for scope, spec in candidates:
        params = dict(spec["params"])  # type: ignore[arg-type]
        row = (
            await conn.execute(
                text(
                    "SELECT *, " + _STATUS_SQL + " AS status FROM admin_exemptions "
                    "WHERE " + str(spec["sql"]) + " AND " + _LIVE_SQL + " "
                    "ORDER BY approved_at ASC LIMIT 1"
                ),
                params,
            )
        ).mappings().first()
        if not row:
            continue
        if consume:
            # The WHERE re-checks the limit, so two concurrent consumers can
            # never take the last remaining slot twice.
            consumed = (
                await conn.execute(
                    text(
                        "UPDATE admin_exemptions SET usage_count = usage_count + 1, updated_at = now() "
                        "WHERE id = :id AND revoked_at IS NULL AND starts_at <= now() "
                        "AND (expires_at IS NULL OR expires_at > now()) "
                        "AND (usage_limit IS NULL OR usage_count < usage_limit) RETURNING usage_count"
                    ),
                    {"id": row["id"]},
                )
            ).scalar()
            if consumed is None:
                continue
            row = dict(row)
            row["usage_count"] = consumed
        out = serialize_exemption(row)
        out["precedence"] = PRECEDENCE[scope]
        out["precedencePolicy"] = PRECEDENCE_LABEL
        return out
    return None
