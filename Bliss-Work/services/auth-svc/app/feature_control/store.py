"""Persistence for configuration revisions (table feature_config_revisions, migration 0044).

Every function takes the caller's AsyncConnection and RUNS INSIDE THEIR TRANSACTION. Two access modes, matching the
table's RLS policy:

  * READ path (ordinary org session, routes via client_routes): ``set_org_guc(conn, principal.org_id)`` and nothing
    else — the database itself then refuses another organisation's rows.
  * ADMIN path (platform super-admin, via admin_routes): ``set_bypass_rls(conn)``; writes are only possible here.

Writes serialise per scope on an advisory lock and use optimistic concurrency (``base_version``), so two operators
cannot silently overwrite each other, and a preview always describes the state it will be applied to.
"""
from __future__ import annotations

import json
import uuid
from dataclasses import dataclass
from datetime import datetime
from typing import Any

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from ..admin.audit import write_audit
from ..config import settings
from ..security.auth_dep import Principal
from . import catalogue as cat
from .schema import ConfigValidationError, diff, empty_document, high_impact, parse_document

_ZERO_ORG = "00000000-0000-0000-0000-000000000000"
_COLS = "id, scope_type, org_id, version, schema_version, document, change_type, changes, reason, rolled_back_to, actor_id, actor_email, audit_id, created_at"


class StaleBaseVersion(Exception):
    def __init__(self, current: int):
        super().__init__(f"configuration is at version {current}")
        self.current = current


class ConfirmationRequired(Exception):
    def __init__(self, reasons: list[str]):
        super().__init__("high-impact change requires confirmation")
        self.reasons = reasons


class NoChange(Exception):
    pass


class RevisionNotFound(Exception):
    pass


class OrgNotFound(Exception):
    pass


@dataclass
class Revision:
    id: str
    scope_type: str
    org_id: str | None
    version: int
    document: dict[str, Any]
    change_type: str
    changes: list[dict[str, Any]]
    reason: str
    rolled_back_to: int | None
    actor_id: str
    actor_email: str | None
    audit_id: str | None
    created_at: datetime

    def public(self, *, valid: bool | None = None) -> dict[str, Any]:
        out = {
            "id": self.id,
            "scope": self.scope_type,
            "orgId": self.org_id,
            "version": self.version,
            "changeType": self.change_type,
            "changes": self.changes,
            "reason": self.reason,
            "rolledBackTo": self.rolled_back_to,
            "actor": {"id": self.actor_id, "email": self.actor_email},
            "auditId": self.audit_id,
            "createdAt": self.created_at.isoformat(),
        }
        if valid is not None:
            out["rollbackEligible"] = valid
        return out


def _rev(row: Any) -> Revision:
    doc = row["document"]
    changes = row["changes"]
    return Revision(
        id=str(row["id"]),
        scope_type=row["scope_type"],
        org_id=str(row["org_id"]) if row["org_id"] else None,
        version=int(row["version"]),
        document=json.loads(doc) if isinstance(doc, str) else dict(doc),
        change_type=row["change_type"],
        changes=json.loads(changes) if isinstance(changes, str) else list(changes),
        reason=row["reason"],
        rolled_back_to=int(row["rolled_back_to"]) if row["rolled_back_to"] is not None else None,
        actor_id=row["actor_id"],
        actor_email=row["actor_email"],
        audit_id=str(row["audit_id"]) if row["audit_id"] else None,
        created_at=row["created_at"],
    )


async def latest(conn: AsyncConnection, scope_type: str, org_id: str | None) -> Revision | None:
    row = (
        await conn.execute(
            text(
                f"SELECT {_COLS} FROM feature_config_revisions "
                "WHERE scope_type = :s AND COALESCE(org_id, :z) = COALESCE(CAST(:o AS uuid), :z) "
                "ORDER BY version DESC LIMIT 1"
            ),
            {"s": scope_type, "o": org_id, "z": _ZERO_ORG},
        )
    ).mappings().first()
    return _rev(row) if row else None


async def current_pair(conn: AsyncConnection, org_id: str) -> tuple[Revision | None, Revision | None]:
    """(global, organisation) heads. Under the READ-path RLS context this can only ever see ``org_id``'s own rows —
    the ``org_id`` filter is belt; the policy is braces."""
    return await latest(conn, "global", None), await latest(conn, "organization", org_id)


async def get_revision(conn: AsyncConnection, scope_type: str, org_id: str | None, version: int) -> Revision:
    row = (
        await conn.execute(
            text(
                f"SELECT {_COLS} FROM feature_config_revisions "
                "WHERE scope_type = :s AND COALESCE(org_id, :z) = COALESCE(CAST(:o AS uuid), :z) AND version = :v"
            ),
            {"s": scope_type, "o": org_id, "z": _ZERO_ORG, "v": version},
        )
    ).mappings().first()
    if not row:
        raise RevisionNotFound(f"no revision {version}")
    return _rev(row)


async def history(
    conn: AsyncConnection, scope_type: str, org_id: str | None, *, limit: int = 50, before: int | None = None
) -> list[Revision]:
    rows = (
        await conn.execute(
            text(
                f"SELECT {_COLS} FROM feature_config_revisions "
                "WHERE scope_type = :s AND COALESCE(org_id, :z) = COALESCE(CAST(:o AS uuid), :z) "
                "AND (CAST(:b AS bigint) IS NULL OR version < CAST(:b AS bigint)) "
                "ORDER BY version DESC LIMIT :l"
            ),
            {"s": scope_type, "o": org_id, "z": _ZERO_ORG, "b": before, "l": max(1, min(limit, 200))},
        )
    ).mappings().all()
    return [_rev(r) for r in rows]


async def require_org(conn: AsyncConnection, org_id: str) -> None:
    found = await conn.scalar(text("SELECT 1 FROM orgs WHERE id = CAST(:o AS uuid)"), {"o": org_id})
    if not found:
        raise OrgNotFound(org_id)


def rollback_eligible(scope_type: str, revision: Revision) -> bool:
    """A revision can be restored only if it still validates under TODAY's catalogue and schema."""
    try:
        parse_document(scope_type, revision.document)
        return True
    except ConfigValidationError:
        return False


async def prepare(
    conn: AsyncConnection,
    scope_type: str,
    org_id: str | None,
    raw_document: object,
) -> dict[str, Any]:
    """Validate ``raw_document`` and describe what publishing it would do, without writing anything."""
    new_doc = parse_document(scope_type, raw_document)
    head = await latest(conn, scope_type, org_id)
    old_doc = head.document if head else empty_document()
    changes = diff(old_doc, new_doc)
    return {
        "baseVersion": head.version if head else 0,
        "document": new_doc,
        "changes": changes,
        "highImpact": high_impact(scope_type, changes, new_doc),
    }


async def publish(
    conn: AsyncConnection,
    principal: Principal,
    *,
    scope_type: str,
    org_id: str | None,
    raw_document: object,
    base_version: int,
    reason: str,
    change_type: str = "publish",
    rolled_back_to: int | None = None,
    confirm_high_impact: bool = False,
    audit_action: str = "feature_control.publish",
) -> Revision:
    """Append a new revision. Raises StaleBaseVersion / ConfirmationRequired / NoChange / ConfigValidationError."""
    if scope_type == "organization":
        if not org_id:
            raise ConfigValidationError([{"path": "orgId", "message": "required for organization scope"}])
        await require_org(conn, org_id)
    await conn.execute(
        text("SELECT pg_advisory_xact_lock(hashtext(:k))"), {"k": f"blisswork:feature_config:{scope_type}:{org_id or ''}"}
    )
    plan = await prepare(conn, scope_type, org_id, raw_document)
    if plan["baseVersion"] != base_version:
        raise StaleBaseVersion(plan["baseVersion"])
    if not plan["changes"]:
        raise NoChange()
    if plan["highImpact"] and not confirm_high_impact:
        raise ConfirmationRequired(plan["highImpact"])

    new_version = base_version + 1
    new_id = str(uuid.uuid4())
    # Audit FIRST inside the same transaction: if the revision insert fails, the audit row rolls back with it, and
    # a committed revision can never lack its audit entry.
    audit_id = await write_audit(
        conn,
        principal,
        action=audit_action,
        target_type="feature_config",
        target_id=f"{scope_type}:{org_id or '*'}",
        meta={
            "version": new_version,
            "baseVersion": base_version,
            "changeType": change_type,
            "reason": reason,
            "changes": plan["changes"],
            "highImpact": plan["highImpact"],
            "confirmed": bool(plan["highImpact"]) and confirm_high_impact,
            "rolledBackTo": rolled_back_to,
        },
    )
    row = (
        await conn.execute(
            text(
                "INSERT INTO feature_config_revisions "
                "(id, scope_type, org_id, version, schema_version, document, change_type, changes, reason, "
                " rolled_back_to, actor_id, actor_email, audit_id) "
                "VALUES (CAST(:id AS uuid), :s, CAST(:o AS uuid), :v, :sv, CAST(:doc AS jsonb), :ct, "
                " CAST(:chg AS jsonb), :r, :rb, :a, :e, CAST(:au AS uuid)) "
                f"RETURNING {_COLS}"
            ),
            {
                "id": new_id,
                "s": scope_type,
                "o": org_id,
                "v": new_version,
                "sv": cat.SCHEMA_VERSION,
                "doc": json.dumps(plan["document"]),
                "ct": change_type,
                "chg": json.dumps(plan["changes"]),
                "r": reason,
                "rb": rolled_back_to,
                "a": principal.user_id,
                "e": settings.super_admin_email or principal.username or None,
                "au": audit_id,
            },
        )
    ).mappings().one()
    return _rev(row)
