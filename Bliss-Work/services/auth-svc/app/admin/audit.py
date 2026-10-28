"""Tamper-evident platform-admin audit log.

Writes are append-only and hash-chained. The chain is platform-wide (the Super
Admin has no org), so a single advisory lock serialises writers and makes
``prev_hash`` trustworthy even when two operators act at once.

This is intentionally separate from auth-svc's org ``audit_log``: that table is
per-org and RLS-scoped, while exemption grants and data exports affect the
whole platform and must remain readable after an org is deleted.
"""
from __future__ import annotations

import hashlib
import json
import uuid
from datetime import datetime, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from ..config import settings
from ..security.auth_dep import Principal

GENESIS_HASH = b"\x00" * 32
_AUDIT_LOCK = "blisswork:admin_audit"


def _at_key(value: datetime) -> str:
    return value.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def _canonical(
    *,
    actor_id: str,
    actor_email: str | None,
    action: str,
    target_type: str | None,
    target_id: str | None,
    outcome: str,
    meta: dict[str, object],
    at: datetime,
) -> bytes:
    payload = {
        "actorId": actor_id,
        "actorEmail": actor_email,
        "action": action,
        "targetType": target_type,
        "targetId": target_id,
        "outcome": outcome,
        "meta": meta,
        "at": _at_key(at),
    }
    return json.dumps(payload, sort_keys=True, separators=(",", ":"), default=str).encode("utf-8")


def chain_hash(prev_hash: bytes, canonical: bytes) -> bytes:
    return hashlib.sha256(prev_hash + canonical).digest()


async def write_audit(
    conn: AsyncConnection,
    principal: Principal,
    *,
    action: str,
    target_type: str | None = None,
    target_id: str | None = None,
    outcome: str = "success",
    meta: dict[str, object] | None = None,
) -> str:
    """Append one audit entry, returning its id.

    Caller supplies the transaction; the advisory lock and INSERT must commit
    together so a failed action cannot leave a "success" audit row behind.
    """
    meta = meta or {}
    await conn.execute(text("SELECT pg_advisory_xact_lock(hashtext(:k))"), {"k": _AUDIT_LOCK})
    # Take the timestamp only after the writer lock is held, so an entry that
    # waited behind another cannot receive an earlier time. The sequence column
    # added in 0024 is still the authoritative append order used by
    # verify_chain(); this timestamp is only part of the signed payload.
    at = await conn.scalar(text("SELECT clock_timestamp()"))
    if at is None:  # pragma: no cover - SELECT clock_timestamp() always returns
        at = datetime.now(timezone.utc)
    prev = await conn.scalar(text("SELECT entry_hash FROM admin_audit_log ORDER BY seq DESC LIMIT 1"))
    prev_hash = bytes(prev) if prev is not None else GENESIS_HASH
    actor_id = principal.user_id
    actor_email = settings.super_admin_email or principal.username
    canonical = _canonical(
        actor_id=actor_id,
        actor_email=actor_email,
        action=action,
        target_type=target_type,
        target_id=target_id,
        outcome=outcome,
        meta=meta,
        at=at,
    )
    entry_hash = chain_hash(prev_hash, canonical)
    audit_id = str(uuid.uuid4())
    await conn.execute(
        text(
            "INSERT INTO admin_audit_log "
            "(id, actor_id, actor_email, action, target_type, target_id, outcome, meta, prev_hash, entry_hash, at) "
            "VALUES (:id, :actor, :email, :action, :tt, :ti, :outcome, CAST(:meta AS jsonb), :prev, :hash, :at)"
        ),
        {
            "id": audit_id,
            "actor": actor_id,
            "email": actor_email,
            "action": action,
            "tt": target_type,
            "ti": target_id,
            "outcome": outcome,
            "meta": json.dumps(meta, default=str),
            "prev": prev_hash,
            "hash": entry_hash,
            "at": at,
        },
    )
    return audit_id


async def verify_chain(conn: AsyncConnection, *, limit: int = 50_000) -> dict[str, object]:
    """Recompute the chain and report the first break, if any.

    A break means a row was modified, deleted, or reordered. It is deliberately
    a read-only diagnostic: repairing a broken chain by rewriting it would
    defeat the property being checked.
    """
    rows = (
        await conn.execute(
            text(
                "SELECT id, actor_id, actor_email, action, target_type, target_id, outcome, meta, "
                "prev_hash, entry_hash, at FROM admin_audit_log ORDER BY seq ASC, at ASC, id ASC LIMIT :limit"
            ),
            {"limit": limit},
        )
    ).mappings().all()
    expected_prev = GENESIS_HASH
    checked = 0
    for row in rows:
        meta = row["meta"]
        if isinstance(meta, str):
            meta = json.loads(meta)
        canonical = _canonical(
            actor_id=row["actor_id"],
            actor_email=row["actor_email"],
            action=row["action"],
            target_type=row["target_type"],
            target_id=row["target_id"],
            outcome=row["outcome"],
            meta=dict(meta or {}),
            at=row["at"],
        )
        computed = chain_hash(expected_prev, canonical)
        stored_prev = bytes(row["prev_hash"]) if row["prev_hash"] is not None else GENESIS_HASH
        stored_hash = bytes(row["entry_hash"])
        if stored_prev != expected_prev or stored_hash != computed:
            return {
                "valid": False,
                "checked": checked,
                "brokenAt": str(row["id"]),
                "reason": "hash chain mismatch",
            }
        expected_prev = stored_hash
        checked += 1
    return {
        "valid": True,
        "checked": checked,
        "truncated": len(rows) >= limit,
        "brokenAt": None,
        "reason": None,
    }
