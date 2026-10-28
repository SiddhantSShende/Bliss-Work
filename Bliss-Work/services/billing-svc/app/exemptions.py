"""Client for auth-svc's internal exemption check.

Exemption policy is owned by the admin surface (authdb), not billingdb: an
operator grants it once and every credit-enforcement path asks the same
question. This client is deliberately small and bounded — billing must not
block on a slow admin service.

Failure policy: if auth-svc is unreachable or the token is not configured, the
check is treated as "not exempt" and the debit proceeds. That preserves the
existing billing availability guarantee; the log line is the operational
signal that exemption enforcement is degraded. It is not a silent fallback —
``exemption_check_degraded`` is emitted at warning.
"""
from __future__ import annotations

import httpx

from .config import settings
from .logging_setup import log

_TIMEOUT = 2.0


async def check(
    *,
    workspace_id: str,
    user_id: str | None = None,
    module_key: str | None = None,
    feature_key: str | None = None,
    consume: bool = True,
) -> dict | None:
    if not settings.auth_internal_token:
        return None
    try:
        async with httpx.AsyncClient(base_url=settings.auth_internal_base, timeout=_TIMEOUT) as client:
            response = await client.post(
                "/internal/v1/admin/exemptions/check",
                headers={"X-Internal-Token": settings.auth_internal_token},
                json={
                    "workspaceId": workspace_id,
                    "userId": user_id,
                    "moduleKey": module_key,
                    "featureKey": feature_key,
                    "consume": consume,
                },
            )
        if response.status_code == 401:
            log.warning("exemption_check_degraded", reason="internal token rejected")
            return None
        if response.status_code >= 400:
            log.warning(
                "exemption_check_degraded",
                reason="auth-svc returned an error",
                status_code=response.status_code,
            )
            return None
        body = response.json()
        return body.get("exemption") if body.get("exempt") else None
    except (httpx.HTTPError, ValueError) as exc:
        log.warning("exemption_check_degraded", reason=type(exc).__name__)
        return None
