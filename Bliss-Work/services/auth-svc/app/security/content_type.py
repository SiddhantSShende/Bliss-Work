"""415 for a JSON endpoint called with some other Content-Type.

FastAPI would answer such a request with a 422 about a missing body, which tells
the caller nothing about the real problem (they sent form data or text, not
JSON). Used only where the contract is "JSON body or nothing" and a client could
plausibly get it wrong — POST /auth/orgs.
"""
from __future__ import annotations

from fastapi import HTTPException, Request, status

UNSUPPORTED_MEDIA_TYPE_CODE = "UNSUPPORTED_MEDIA_TYPE"


def _is_json(content_type: str) -> bool:
    # "application/json; charset=utf-8", "application/problem+json", ... — the
    # media type is what precedes the first ";" and is case-insensitive.
    media = content_type.split(";", 1)[0].strip().lower()
    return media == "application/json" or (media.startswith("application/") and media.endswith("+json"))


async def require_json_content_type(request: Request) -> None:
    if not _is_json(request.headers.get("content-type", "")):
        raise HTTPException(
            status.HTTP_415_UNSUPPORTED_MEDIA_TYPE,
            {"code": UNSUPPORTED_MEDIA_TYPE_CODE, "message": "request body must be application/json"},
        )
