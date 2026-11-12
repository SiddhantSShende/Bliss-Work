"""POST /auth/org/ownership/transfer — hand the organization to another member.

The transaction body is in ownership_service.py; this layer adds what cannot
live inside it: the audit entry for refused attempts. (A transfer only moves
roles, never the seat count, so it has no billing step.)

The route only requires an AUTHENTICATED principal. "Are you the Owner / an
admin" is decided from the database inside the transaction, because a caller
whose transfer already committed (and who has therefore stopped being either)
must still be able to retry it and get the original result.
"""
from __future__ import annotations

from fastapi import APIRouter, Depends, HTTPException, Request

from .. import service
from ..db import engine
from ..logging_config import log
from ..net import request_context
from ..schemas import TransferOwnershipRequest, TransferOwnershipResponse
from ..security.auth_dep import Principal, get_principal
from ..security.origin import enforce_origin
from .members_service import require_live_member, require_live_owner
from .ownership_service import audit_failed_attempt, replay_of, transfer_ownership_tx
from .rbac_policy import OWNERSHIP_TRANSFER_FAILED

router = APIRouter(prefix="/auth/org/ownership", tags=["ownership"])


async def _authorize(principal: Principal, body: TransferOwnershipRequest) -> None:
    """Decide "are you the Owner" from the database BEFORE the transfer
    transaction, so a non-Owner gets the specific OWNER_REQUIRED refusal. A
    replay of an already-committed identical request is let through (the
    transaction returns the original result)."""
    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_member(conn, principal)
        if await replay_of(conn, principal, body) is not None:
            return
        try:
            await require_live_owner(conn, principal, lock=False)
        except HTTPException:
            # An identical request may have committed between the replay lookup
            # and this check (it is what made the caller a non-Owner): that is
            # a replay, not a refusal. Look again before refusing.
            if await replay_of(conn, principal, body) is not None:
                return
            raise


@router.post("/transfer", response_model=TransferOwnershipResponse, dependencies=[Depends(enforce_origin)])
async def transfer_ownership(
    request: Request,
    body: TransferOwnershipRequest,
    principal: Principal = Depends(get_principal),
) -> TransferOwnershipResponse:
    ip, user_agent, request_id = request_context(request)
    try:
        await _authorize(principal, body)
        # record_failed_attempts: a wrong step-up is a password/second-factor
        # guess like any other and counts toward the identity lockout.
        async with service.record_failed_attempts(), engine.begin() as conn:
            await service.set_org_guc(conn, principal.org_id)
            result = await transfer_ownership_tx(
                conn, principal, body, ip=ip, user_agent=user_agent, request_id=request_id
            )
    except Exception as exc:
        detail = exc.detail if isinstance(exc, HTTPException) else None
        code = detail.get("code") if isinstance(detail, dict) else (
            "HTTP_%d" % exc.status_code if isinstance(exc, HTTPException) else "UNEXPECTED_ERROR"
        )
        # Every failure by an authenticated caller is recorded — including 5xx.
        # (If the database itself is what failed, this
        # write can fail too; that is logged at error level, see _audit_failure.)
        await _audit_failure(principal, body, code or OWNERSHIP_TRANSFER_FAILED, ip, user_agent, request_id)
        raise
    log.info(
        "org_ownership_transferred",
        org_id=principal.org_id,
        actor_id=principal.user_id,
        new_owner_id=result.newOwnerId,
        operation_id=result.operationId,
        replay=result.alreadyApplied,
    )
    return result


async def _audit_failure(principal, body, code, ip, user_agent, request_id) -> None:
    """Never let bookkeeping mask the refusal the caller earned — but never lose
    it silently either: a failed audit write is an error-level log line."""
    try:
        async with engine.begin() as conn:
            await service.set_org_guc(conn, principal.org_id)
            await audit_failed_attempt(
                conn, principal, body, code, ip=ip, user_agent=user_agent, request_id=request_id
            )
    except Exception:
        log.error("ownership_failure_audit_failed", org_id=principal.org_id, actor_id=principal.user_id, code=code)
