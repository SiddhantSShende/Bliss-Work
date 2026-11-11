"""Talks to the Office Document Sandbox (services/doc-converter) to parse a
bulk-invite spreadsheet upload.

Mirrors services/messaging-svc/internal/convert/client.go's verification
discipline: the sandbox is the ONLY place an Office file is opened, this
module never parses .xlsx/.xls bytes itself, and a reply that is not exactly
the verified `sheets` JSON artifact is refused — so even a compromised
sandbox cannot hand this service an arbitrary blob dressed as a preview. See
packages/app/src/lib/noOfficeReaders.test.ts for the repo-wide rule this
upholds.

If doc_converter_base is unset, `convert_to_sheets` raises DocConverterError
with SANDBOX_UNAVAILABLE — same "feature unavailable" posture as
billing_client.py.
"""
from __future__ import annotations

import json

import httpx

from .config import settings

_TIMEOUT = httpx.Timeout(30.0, connect=3.0)

SANDBOX_UNAVAILABLE = "sandbox_unavailable"
BAD_ARTIFACT = "bad_artifact"

# Mirrors services/doc-converter/app/errors.py's closed set exactly — this
# module trusts nothing from the sandbox but its `code` field.
_SANDBOX_CODES = {"unsupported", "too_large", "unconvertible", "limit", "timeout", "busy"}


class DocConverterError(Exception):
    def __init__(self, code: str) -> None:
        super().__init__(code)
        self.code = code


async def convert_xlsx_to_sheets(data: bytes, *, kind: str = "xlsx") -> dict:
    """Stream `data` to the sandbox as `kind` (xlsx|xls) and return the
    verified `sheets` JSON artifact: {"sheets": [{"name", "csv", "totalRows",
    "truncated"}], "moreSheets": bool}.

    Raises DocConverterError with one of the sandbox's own closed codes, or
    SANDBOX_UNAVAILABLE / BAD_ARTIFACT for a transport or verification failure.
    """
    if not settings.doc_converter_base:
        raise DocConverterError(SANDBOX_UNAVAILABLE)
    url = f"{settings.doc_converter_base}/convert?kind={kind}"
    async with httpx.AsyncClient(timeout=_TIMEOUT) as client:
        try:
            resp = await client.post(
                url,
                content=data,
                headers={"Content-Type": "application/octet-stream"},
            )
        except httpx.HTTPError:
            raise DocConverterError(SANDBOX_UNAVAILABLE)

    if resp.status_code != 200:
        code = _decode_failure_code(resp)
        raise DocConverterError(code)
    if resp.headers.get("X-Preview-Kind") != "sheets":
        raise DocConverterError(BAD_ARTIFACT)
    try:
        artifact = json.loads(resp.content)
    except (json.JSONDecodeError, UnicodeDecodeError):
        raise DocConverterError(BAD_ARTIFACT)
    if not isinstance(artifact, dict) or not isinstance(artifact.get("sheets"), list):
        raise DocConverterError(BAD_ARTIFACT)
    return artifact


def _decode_failure_code(resp: httpx.Response) -> str:
    try:
        body = resp.json()
    except Exception:  # noqa: BLE001 - never trust the sandbox's body shape
        return SANDBOX_UNAVAILABLE
    code = body.get("code") if isinstance(body, dict) else None
    return code if code in _SANDBOX_CODES else SANDBOX_UNAVAILABLE
