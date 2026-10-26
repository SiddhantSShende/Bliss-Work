"""Service-to-service exemption enforcement.

A credit-enforcement service must ask this endpoint before debiting a covered
usage event. It uses the same X-Internal-Token model as auth-svc's other
internal routes (not a JWT, never mounted under the public CORS surface) and
fails closed when AUTH_INTERNAL_TOKEN is unset.
"""
from __future__ import annotations

import os

from fastapi import APIRouter, Header, HTTPException, status
from internal_auth import internal_token_matches

from ..db import engine
from ..service import set_bypass_rls
from .exemptions import PRECEDENCE_LABEL, ExemptionError, effective_exemption
from .schemas import ExemptionCheckRequest

router = APIRouter(prefix="/internal/v1/admin", tags=["internal"])

_INTERNAL_TOKEN = os.getenv("AUTH_INTERNAL_TOKEN", "")


@router.post("/exemptions/check")
async def check_exemption_internal(
    body: ExemptionCheckRequest,
    x_internal_token: str = Header(default="", alias="X-Internal-Token"),
) -> dict[str, object]:
    if not internal_token_matches(x_internal_token, _INTERNAL_TOKEN):
        raise HTTPException(status.HTTP_401_UNAUTHORIZED, "bad internal token")
    try:
        async with engine.begin() as conn:
            await set_bypass_rls(conn)
            found = await effective_exemption(
                conn,
                user_id=body.userId,
                workspace_id=body.workspaceId,
                module_key=body.moduleKey,
                feature_key=body.featureKey,
                consume=body.consume,
            )
            # Per-use consumption is counted atomically on the exemption row by
            # effective_exemption(); the admin audit log is reserved for human
            # operator actions, so it is not flooded with every usage event.
    except ExemptionError as exc:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, str(exc)) from exc
    return {
        "exempt": bool(found),
        "exemption": found,
        "precedence": PRECEDENCE_LABEL,
    }
