"""POST /auth/org/ownership/transfer — hand the organization to another member.

The transaction body is in ownership_service.py; this layer adds what cannot
live inside it: the billing seat reservation (a network call, made BEFORE the
transaction opens and compensated if it fails — see billing_client.py and the
same shape in members.change_role) and the audit entry for refused attempts.

The route only requires an AUTHENTICATED principal. "Are you the Owner / an
admin" is decided from the database inside the transaction, because a caller
whose transfer already committed (and who has therefore stopped being either)
must still be able to retry it and get the original result.
"""
from __future__ import annotations

from fastapi import APIRouter, Depends, HTTPException, Request

from .. import billing_client, service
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


async def _seat_changes(principal: Principal, body: TransferOwnershipRequest) -> list[tuple[str, str, str]]:
    """(user_id, role_to_reserve, role_to_restore) for every seat whose role
    this transfer will change — computed only AFTER the caller has been
    authorized, so a non-Owner cannot cause a billing-svc call (or learn
    anything from its answer). Non-authoritative pre-read: the transaction
    re-derives and re-checks everything under lock. A replay changes nothing."""
    changes: list[tuple[str, str, str]] = []
    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_member(conn, principal)
        if await replay_of(conn, principal, body) is not None:
            return []
        try:
            await require_live_owner(conn, principal, lock=False)
        except HTTPException:
            # An identical request may have committed between the replay lookup
            # above and this check (it is what made the caller a non-Owner).
            # That is a replay, not a refusal: look again before refusing, and
            # let the transaction — which holds the lock — decide.
            if await replay_of(conn, principal, body) is not None:
                return []
            raise
        if body.successorUserId:
            try:
                roles = await service.roles_for_user(conn, body.successorUserId)
            except Exception:  # malformed id: the transaction rejects it properly
                roles = []
            if roles and "org_admin" not in roles:
                changes.append((body.successorUserId, "org_admin", roles[0]))
    if body.formerOwnerRole != "org_admin":
        changes.append((principal.user_id, body.formerOwnerRole, "org_admin"))
    return changes


@router.post("/transfer", response_model=TransferOwnershipResponse, dependencies=[Depends(enforce_origin)])
async def transfer_ownership(
    request: Request,
    body: TransferOwnershipRequest,
    principal: Principal = Depends(get_principal),
) -> TransferOwnershipResponse:
    ip, user_agent, request_id = request_context(request)
    reserved: list[tuple[str, str]] = []
    try:
        for user_id, role, restore in await _seat_changes(principal, body):
            await billing_client.check_and_reserve_membership(principal.org_id, user_id, role)
            reserved.append((user_id, restore))
        # record_failed_attempts: a wrong step-up is a password/second-factor
        # guess like any other and counts toward the identity lockout.
        async with service.record_failed_attempts(), engine.begin() as conn:
            await service.set_org_guc(conn, principal.org_id)
            result = await transfer_ownership_tx(
                conn, principal, body, ip=ip, user_agent=user_agent, request_id=request_id
            )
    except Exception as exc:
        for user_id, restore in reserved:
            try:
                await billing_client.check_and_reserve_membership(principal.org_id, user_id, restore)
            except Exception:
                log.warning("billing_commitment_restore_failed", org_id=principal.org_id, user_id=user_id)
        detail = exc.detail if isinstance(exc, HTTPException) else None
        code = detail.get("code") if isinstance(detail, dict) else (
            "HTTP_%d" % exc.status_code if isinstance(exc, HTTPException) else "UNEXPECTED_ERROR"
        )
        # Every failure by an authenticated caller is recorded — including 5xx
        # and billing refusals. (If the database itself is what failed, this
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
