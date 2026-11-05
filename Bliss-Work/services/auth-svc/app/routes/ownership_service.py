"""Ownership transfer: the only way the org's Owner ever changes.

One transaction does everything — promote the successor if needed, move
`orgs.owner_user_id`, set the former Owner's chosen role, revoke the sessions
whose claims just went stale, enqueue the role events and write the audit entry.
Any failure rolls back all of it, so there is no committed state with no Owner,
two Owners, or an Owner moved but the old one's role unchanged.

Serialization, in lock order (the same order every other admin-set mutation
uses, so none of them can deadlock against this):

  1. `members_service._lock_org_admins` — the per-org advisory lock. Role
     changes, suspensions, removals, leaves and transfers all take it, so a
     transfer can never interleave with any of them.
  2. `SELECT … FROM orgs … FOR UPDATE` — the row that holds the Owner. Belt and
     braces on top of (1): it is also what makes a manual/other-service writer
     to that row wait.
  3. the audit-chain lock, inside `service.write_audit`.

Every decision is made from rows read under those locks, never from the JWT: a
second concurrent transfer, or a replay after the first committed, finds the
caller is no longer the Owner and is refused (or, for the same `operationId`,
answered with the original result).
"""
from __future__ import annotations

import json
from uuid import UUID

from fastapi import HTTPException, status
from sqlalchemy import text
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncConnection

from .. import service
from ..schemas import TransferOwnershipRequest, TransferOwnershipResponse
from . import session_events
from . import mfa_service
from .members_service import _emit, _lock_org_admins, require_live_admin, require_live_member
from .rbac_policy import (
    INVALID_OWNERSHIP_SUCCESSOR,
    ORG_DELETION_PENDING,
    OWNER_MFA_REQUIRED,
    OWNERSHIP_TRANSFER_FAILED,
    STEP_UP_REQUIRED,
    SUCCESSOR_MFA_REQUIRED,
    insufficient_role,
    rbac_error,
)

ACTION = "org.ownership_transferred"
FAILED_ACTION = "org.ownership_transfer_failed"


def _invalid_successor(message: str):
    # One status and (for lookups) one message for "no such member" and "member
    # of another org", so the endpoint is not an oracle for foreign user ids.
    return rbac_error(422, INVALID_OWNERSHIP_SUCCESSOR, message)


def _as_uuid(value: str | None) -> str | None:
    try:
        return str(UUID(value)) if value else None
    except ValueError:
        return None


async def replay_of(
    conn: AsyncConnection, principal, body: TransferOwnershipRequest
) -> TransferOwnershipResponse | None:
    """The original result if `body.operationId` already committed for this org.

    Replay is deliberately decided BEFORE (and independently of) the "are you
    currently the Owner / an admin" checks: the whole point is the caller whose
    first attempt succeeded and who, as a result, is no longer either. What makes
    that safe:
      * the recorded actor must be this caller — somebody else's operation id is
        a 409 that discloses nothing;
      * the request must be byte-for-byte the same intent (successor and role) —
        a different payload under a used id is a 409, never a second transfer;
      * the caller must still be an authenticated active member with a live
        session (checked by the caller of this function), and the response only
        ever reveals their own transfer.
    """
    row = (
        await conn.execute(
            text(
                "SELECT actor_id, meta FROM audit_log "
                "WHERE org_id = :org AND action = :a AND meta ->> 'operationId' = :op "
                "LIMIT 1"
            ),
            {"org": principal.org_id, "a": ACTION, "op": str(body.operationId)},
        )
    ).first()
    if row is None:
        return None
    meta = json.loads(row.meta) if isinstance(row.meta, str) else row.meta
    if (
        str(row.actor_id) != principal.user_id
        or _as_uuid(body.successorUserId) != meta["newOwnerId"]
        or body.formerOwnerRole != meta["formerOwnerRole"]
    ):
        raise rbac_error(
            status.HTTP_409_CONFLICT,
            OWNERSHIP_TRANSFER_FAILED,
            "this operation id was already used for a different request",
        )
    return TransferOwnershipResponse(
        operationId=str(body.operationId),
        organizationId=principal.org_id,
        previousOwnerId=meta["previousOwnerId"],
        newOwnerId=meta["newOwnerId"],
        formerOwnerRole=meta["formerOwnerRole"],
        alreadyApplied=True,
    )


async def _validated_successor(
    conn: AsyncConnection, org_id: str, actor_id: str, raw_id: str | None
) -> tuple[str, list[str]]:
    """The successor's id and current roles, or INVALID_OWNERSHIP_SUCCESSOR."""
    successor_id = _as_uuid(raw_id)
    if successor_id is None:
        raise _invalid_successor("select the member who will become the new owner")
    if successor_id == actor_id:
        raise _invalid_successor("you already own this organization — choose someone else")
    row = (
        await conn.execute(
            text("SELECT status, email_verified FROM users WHERE id = :id AND org_id = :org"),
            {"id": successor_id, "org": org_id},
        )
    ).first()
    if row is None:
        raise _invalid_successor("that person is not a member of this organization")
    if row.status != "active":
        raise _invalid_successor("only an active member can become the owner")
    if not row.email_verified:
        raise _invalid_successor("that member has not verified their email address yet")
    if not await _has_verified_mfa(conn, successor_id):
        raise rbac_error(
            422,
            SUCCESSOR_MFA_REQUIRED,
            "the new owner must first turn on two-factor authentication on their own account",
        )
    return successor_id, await service.roles_for_user(conn, successor_id)


async def _has_verified_mfa(conn: AsyncConnection, user_id: str) -> bool:
    """Same definition the database trigger enforces (migration 0028). Read from
    the row, never from a token."""
    return bool(
        (await conn.execute(text("SELECT user_has_verified_mfa(:u)"), {"u": user_id})).scalar()
    )


async def _require_owner_step_up(
    conn: AsyncConnection, principal, body: TransferOwnershipRequest
) -> None:
    """The current Owner proves, in THIS request, that they hold their password
    and a live second factor. Reuses the step-up every other consequential
    action uses, including its identity lockout (a wrong answer is counted by
    `service.record_failed_attempts`, which the route wraps this transaction in).
    An Owner without MFA cannot satisfy it and is told to enrol first; nothing
    is silently enrolled."""
    if not await _has_verified_mfa(conn, principal.user_id):
        raise rbac_error(
            status.HTTP_403_FORBIDDEN,
            OWNER_MFA_REQUIRED,
            "turn on two-factor authentication on your account before transferring ownership",
        )
    if body.stepUp is None:
        raise rbac_error(
            status.HTTP_403_FORBIDDEN,
            STEP_UP_REQUIRED,
            "confirm your password and a current verification code to transfer ownership",
        )
    ok = await mfa_service.verify_step_up(
        conn,
        principal.org_id,
        principal.user_id,
        body.stepUp.password,
        body.stepUp.totpCode,
        body.stepUp.backupCode,
    )
    if not ok:
        raise HTTPException(status.HTTP_401_UNAUTHORIZED, "re-authentication failed")


async def _set_single_role(
    conn: AsyncConnection, org_id: str, user_id: str, role: str
) -> None:
    """Same replace-all-roles shape as members_service.change_role_tx, then
    invalidate the sessions whose embedded role claim is now wrong."""
    rid = await service.role_id(conn, role)
    await conn.execute(text("DELETE FROM user_roles WHERE user_id = :uid"), {"uid": user_id})
    await conn.execute(
        text("INSERT INTO user_roles (user_id, role_id, org_id) VALUES (:uid, :rid, :org)"),
        {"uid": user_id, "rid": rid, "org": org_id},
    )
    await service.revoke_all_user_tokens(conn, user_id)


async def transfer_ownership_tx(
    conn: AsyncConnection,
    principal,
    body: TransferOwnershipRequest,
    *,
    ip: str | None = None,
    user_agent: str | None = None,
    request_id: str | None = None,
) -> TransferOwnershipResponse:
    org_id, actor_id, operation_id = principal.org_id, principal.user_id, str(body.operationId)
    await _lock_org_admins(conn, org_id)
    # Authenticated, active, live session — NOT yet "admin" or "Owner": a retry
    # from the person whose transfer already succeeded must reach the replay.
    await require_live_member(conn, principal)
    owner = (
        await conn.execute(
            text(
                "SELECT owner_user_id, delete_requested_at, purge_after "
                "FROM orgs WHERE id = :org FOR UPDATE"
            ),
            {"org": org_id},
        )
    ).first()

    replay = await replay_of(conn, principal, body)
    if replay is not None:
        return replay

    await require_live_admin(conn, principal)
    if owner is None or owner.owner_user_id is None or str(owner.owner_user_id) != actor_id:
        raise insufficient_role("only the organization owner can transfer ownership")
    if owner.delete_requested_at is not None or owner.purge_after is not None:
        raise rbac_error(
            status.HTTP_409_CONFLICT,
            ORG_DELETION_PENDING,
            "cancel the pending organization deletion before transferring ownership",
        )
    if not body.confirm:
        raise rbac_error(
            status.HTTP_400_BAD_REQUEST,
            OWNERSHIP_TRANSFER_FAILED,
            "ownership transfer must be explicitly confirmed",
        )
    successor_id, successor_roles = await _validated_successor(
        conn, org_id, actor_id, body.successorUserId
    )
    # Last check before any write, so a verification code is only spent by a
    # request that is otherwise going to succeed.
    await _require_owner_step_up(conn, principal, body)

    # Order matters: the successor must already be an org_admin when the owner
    # column moves (the orgs_owner_guard trigger checks), and the former Owner
    # keeps org_admin until the column has moved off them.
    if "org_admin" not in successor_roles:
        await _set_single_role(conn, org_id, successor_id, "org_admin")
        await _emit(conn, org_id, actor_id, "user.role_changed", successor_id, roles=["org_admin"])
    try:
        async with conn.begin_nested():
            await conn.execute(
                text("UPDATE orgs SET owner_user_id = :new WHERE id = :org"),
                {"new": successor_id, "org": org_id},
            )
    except IntegrityError as exc:  # orgs_owner_guard refused: roll back the lot
        raise rbac_error(
            status.HTTP_409_CONFLICT,
            OWNERSHIP_TRANSFER_FAILED,
            "ownership could not be transferred to that member",
        ) from exc
    if body.formerOwnerRole != "org_admin":
        await _set_single_role(conn, org_id, actor_id, body.formerOwnerRole)
        await _emit(conn, org_id, actor_id, "user.role_changed", actor_id, roles=[body.formerOwnerRole])

    await service.write_audit(
        conn,
        org_id=org_id,
        actor_id=actor_id,
        action=ACTION,
        target=org_id,
        meta=session_events.context_meta(
            ip=ip,
            user_agent=user_agent,
            request_id=request_id,
            operationId=operation_id,
            status="success",
            previousOwnerId=actor_id,
            newOwnerId=successor_id,
            formerOwnerRole=body.formerOwnerRole,
            successorPreviousRoles=sorted(successor_roles),
            stepUp="verified",
            successorMfa="verified",
        ),
    )
    return TransferOwnershipResponse(
        operationId=operation_id,
        organizationId=org_id,
        previousOwnerId=actor_id,
        newOwnerId=successor_id,
        formerOwnerRole=body.formerOwnerRole,
    )


async def audit_failed_attempt(
    conn: AsyncConnection,
    principal,
    body: TransferOwnershipRequest,
    code: str,
    *,
    ip: str | None = None,
    user_agent: str | None = None,
    request_id: str | None = None,
) -> None:
    """Record a refused attempt, in its OWN transaction (the failed one rolled
    back, taking any in-transaction audit with it). Ids and the machine code
    only — no message text, no emails."""
    await service.write_audit(
        conn,
        org_id=principal.org_id,
        actor_id=principal.user_id,
        action=FAILED_ACTION,
        target=principal.org_id,
        meta=session_events.context_meta(
            ip=ip,
            user_agent=user_agent,
            request_id=request_id,
            operationId=str(body.operationId),
            status="failed",
            code=code,
            requestedSuccessorId=_as_uuid(body.successorUserId),
            formerOwnerRole=body.formerOwnerRole,
        ),
    )
