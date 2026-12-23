"""Self-service account deletion: Settings -> Account -> "Delete my account" (Microsoft Store audit finding MSA-10).

  GET  /auth/account/delete/preflight   what blocks it (and whether MFA will be asked for) — read-only, no credentials
  POST /auth/account/delete             password (+ second factor if MFA is enrolled) + typed phrase -> 204

The transaction body, ordering and the full list of what is erased/kept are in account_deletion_service.py and
docs/legal/ACCOUNT_DELETION_BEHAVIOUR.md. This layer owns only HTTP: same-origin guard, lockout accounting, clearing the
refresh cookie on the way out. Rate limit: rate_limit._SENSITIVE_LIMITS (same budget as password change).
"""
from __future__ import annotations

from fastapi import APIRouter, Depends, Request, Response, status

from .. import service
from ..db import engine
from ..logging_config import log
from ..schemas_account import AccountDeletionPreflightDTO, DeleteAccountRequest
from ..security.auth_dep import Principal, get_principal
from ..security.origin import enforce_origin
from .account_deletion_service import delete_account_tx, preflight
from .cookies import clear_refresh_cookie

router = APIRouter(prefix="/auth/account", tags=["account"])


@router.get("/delete/preflight", response_model=AccountDeletionPreflightDTO)
async def deletion_preflight(principal: Principal = Depends(get_principal)) -> AccountDeletionPreflightDTO:
    async with engine.connect() as conn:
        return await preflight(conn, principal)


@router.post("/delete", status_code=status.HTTP_204_NO_CONTENT, dependencies=[Depends(enforce_origin)])
async def delete_account(
    body: DeleteAccountRequest,
    request: Request,
    principal: Principal = Depends(get_principal),
) -> Response:
    # record_failed_attempts: a wrong password / code is a credential guess like any other and counts toward the identity
    # lockout (the increment is committed on its own connection after this transaction rolls back).
    async with service.record_failed_attempts(), engine.begin() as conn:
        did = await delete_account_tx(conn, principal, body)
    # Opaque ids only — never the name or address. A repeat answers the same 204 without doing anything.
    log.info("account_deleted" if did else "account_deleted_replay", user_id=principal.user_id)
    response = Response(status_code=status.HTTP_204_NO_CONTENT)
    clear_refresh_cookie(response)
    return response
