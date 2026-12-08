"""GET /config/client — the effective configuration for the CALLING user's organisation.

Reached by the desktop client as ``<authBase>/config/client`` (edge: /api/auth/config/client). Authenticated by the
ordinary access token via ``get_principal``; the organisation comes ONLY from the verified token (``principal.org_id``),
never from a query parameter, and the database additionally enforces it (RLS on feature_config_revisions).

The response is advisory presentation data. It is never an authorization decision: hiding a module here does not stop
anyone from calling that module's API, and showing one does not grant access to it.
"""
from __future__ import annotations

from datetime import timezone
from typing import Any

from fastapi import APIRouter, Depends, HTTPException, Query, Request, status
from fastapi.responses import JSONResponse, Response
from sqlalchemy.exc import SQLAlchemyError

from ..db import engine
from ..logging_config import log
from ..security.auth_dep import Principal, get_principal
from ..service import set_org_guc
from . import catalogue as cat
from . import store
from .resolve import build_client_config, etag_for

router = APIRouter(tags=["client-config"])


def _iso(dt: Any) -> str:
    return dt.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _matches(if_none_match: str | None, etag: str) -> bool:
    if not if_none_match:
        return False
    if if_none_match.strip() == "*":
        return True
    candidates = [c.strip().removeprefix("W/") for c in if_none_match.split(",")]
    return etag in candidates


@router.get("/config/client")
async def get_client_config(
    request: Request,
    principal: Principal = Depends(get_principal),
    platform: str = Query("desktop", max_length=16),
    version: str | None = Query(None, max_length=40, description="Native application version, e.g. 0.3.27"),
    runtime: str | None = Query(None, max_length=40, description="Mobile only: the Expo runtime version of the binary"),
    schema_version: int = Query(cat.SCHEMA_VERSION, alias="schema", ge=1, le=1000),
) -> Response:
    if "super_admin" in principal.roles:
        # The operator credential has no organisation; it manages configuration through /admin/v1/feature-control.
        raise HTTPException(status.HTTP_403_FORBIDDEN, "an organisation session is required")
    if platform not in cat.PLATFORMS:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "unknown platform")
    if schema_version not in cat.SUPPORTED_SCHEMAS:
        raise HTTPException(
            status.HTTP_400_BAD_REQUEST,
            {
                "code": "unsupported_schema",
                "message": "this server cannot serve that configuration schema",
                "supportedSchemas": list(cat.SUPPORTED_SCHEMAS),
            },
        )

    try:
        async with engine.begin() as conn:
            # RLS context FIRST — see store.py. No bypass: this path must only ever see this org's own rows.
            await set_org_guc(conn, principal.org_id)
            global_rev, org_rev = await store.current_pair(conn, principal.org_id)
    except SQLAlchemyError:
        log.exception("client_config_read_failed", org_id=principal.org_id)
        raise HTTPException(
            status.HTTP_503_SERVICE_UNAVAILABLE,
            {"code": "service_unavailable", "message": "configuration is temporarily unavailable"},
        ) from None

    stamps = [r.created_at for r in (global_rev, org_rev) if r]
    body = build_client_config(
        global_doc=global_rev.document if global_rev else None,
        org_doc=org_rev.document if org_rev else None,
        global_version=global_rev.version if global_rev else 0,
        org_version=org_rev.version if org_rev else 0,
        updated_at=_iso(max(stamps)) if stamps else None,
        platform=platform,
        client_version=version,
        client_runtime=runtime,
    )
    etag = etag_for(body)
    headers = {
        "ETag": etag,
        # private: the body is per-organisation. no-cache: always revalidate (cheap with If-None-Match), never serve
        # a stale kill switch from an intermediary.
        "Cache-Control": "private, no-cache",
        "Vary": "Authorization",
        "X-Config-Version": str(body["configVersion"]),
    }
    if _matches(request.headers.get("if-none-match"), etag):
        return Response(status_code=status.HTTP_304_NOT_MODIFIED, headers=headers)
    # `etag` rides in the body too: the client reads bodies, not headers, through its shared request layer, and sends
    # the value back as If-None-Match. It is computed over the body WITHOUT this field.
    return JSONResponse(content={**body, "etag": etag}, headers=headers)
