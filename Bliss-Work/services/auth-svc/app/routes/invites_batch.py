"""Bulk invite: POST /auth/invites/batch and POST /auth/invites/import/parse.

Deliberately a SEPARATE module from invites.py rather than folding this into
it: the per-item logic below (`_invite_one`) is a bounded-concurrency fan-out
over the exact same primitives invites.py's `create_invite` route already
uses (`require_live_admin`, `_lock_org_admins`, `assert_admin_governance`,
`create_invite_tx`) — nothing here duplicates that logic, it just calls it
once per email instead of once per request.

Design notes:
  * One Postgres transaction PER EMAIL, not one for the whole batch — so a
    failure on email #42 cannot roll back the other 99 (spec: "a failure
    involving one email address must not terminate the entire batch").
  * Bounded concurrency (`_BATCH_CONCURRENCY`) rather than one-at-a-time or
    all-at-once — caps load on Postgres and the Kafka outbox writer per
    batch; `_SENSITIVE_LIMITS` in rate_limit.py caps it across batches.
  * `batchId` idempotency (`invite_batches` table, migration 0032) guards a
    SEQUENTIAL retry of the same request (lost response, client retry logic)
    — not a genuinely concurrent double-submit, which is a much rarer race
    already failing safe: create_invite_tx's own supersede-on-mint behavior
    and the partial unique index (migration 0016) mean even a true race just
    produces a resend, never two simultaneously-pending invites.
  * The admin-role governance check (Owner-only, F-11) runs INSIDE each
    email's own transaction rather than once for the whole batch — holding
    `_lock_org_admins` across up to MAX_BATCH_EMAILS sequential creates would
    serialize unrelated admin-governance operations for the whole batch
    duration. Running it per-item means concurrent admin-role items simply
    contend on the same Postgres lock (correct, just less parallel for that
    one role) while member-role items are unaffected.
"""
from __future__ import annotations

import asyncio
import json

from fastapi import APIRouter, Depends, File, HTTPException, Request, UploadFile, status
from pydantic import EmailStr, TypeAdapter, ValidationError
from sqlalchemy import text

from .. import service
from crypto import cryptor
from ..db import engine
from ..doc_converter_client import DocConverterError, convert_xlsx_to_sheets
from ..logging_config import log
from ..net import request_context
from ..schemas_invites import (
    CreateInviteBatchRequest,
    CreateInviteBatchResponse,
    CreateInviteRequest,
    InviteBatchItemFailure,
    MAX_BATCH_EMAILS,
    ParseInviteImportResponse,
)
from ..security.auth_dep import Principal, require_org_admin
from ..security.origin import enforce_origin
from .invites_service import create_invite_tx
from .members_service import _lock_org_admins, get_owner_id, require_live_admin
from .rbac_policy import assert_admin_governance

router = APIRouter(prefix="/auth/invites", tags=["invites"])

_BATCH_CONCURRENCY = 5
_EMAIL_ADAPTER = TypeAdapter(EmailStr)

# Header names this looks for (case-insensitive) when a spreadsheet has a
# header row. See spec §2.A.
_EMAIL_HEADER_NAMES = {"email", "email address", "e-mail", "work email"}

# Parse-only upload: small, since it's a list of email addresses, not a
# document. Well under doc-converter's own 100 MiB ceiling.
_MAX_IMPORT_BYTES = 2 * 1024 * 1024


@router.post(
    "/batch",
    response_model=CreateInviteBatchResponse,
    dependencies=[Depends(enforce_origin)],
)
async def create_invite_batch(
    request: Request,
    body: CreateInviteBatchRequest,
    principal: Principal = Depends(require_org_admin),
) -> CreateInviteBatchResponse:
    cached = await _load_cached_batch(body.batchId, principal.org_id)
    if cached is not None:
        return cached

    seen: set[str] = set()
    to_process: list[str] = []
    skipped_duplicate: list[str] = []
    for email in body.emails:
        key = email.strip().lower()
        if key in seen:
            skipped_duplicate.append(email)
        else:
            seen.add(key)
            to_process.append(email)

    ip, user_agent, request_id = request_context(request)
    sem = asyncio.Semaphore(_BATCH_CONCURRENCY)

    async def _run(email: str) -> tuple[str, str, str | None]:
        async with sem:
            bucket, reason = await _invite_one(
                principal, body.role, email, ip=ip, user_agent=user_agent, request_id=request_id
            )
            return email, bucket, reason

    outcomes = await asyncio.gather(*(_run(email) for email in to_process))

    invited: list[str] = []
    resent: list[str] = []
    skipped_member: list[str] = []
    failed: list[InviteBatchItemFailure] = []
    for email, bucket, reason in outcomes:
        if bucket == "invited":
            invited.append(email)
        elif bucket == "resent":
            resent.append(email)
        elif bucket == "skipped_member":
            skipped_member.append(email)
        else:
            failed.append(InviteBatchItemFailure(email=email, reason=reason or "could not process this invite"))

    response = CreateInviteBatchResponse(
        batchId=body.batchId,
        total=len(body.emails),
        invited=invited,
        resentExistingInvite=resent,
        skippedExistingMember=skipped_member,
        skippedDuplicateInBatch=skipped_duplicate,
        failed=failed,
    )
    await _store_batch_result(body.batchId, principal, response)
    log.info(
        "invite_batch_processed",
        batch_id=body.batchId,
        org_id=principal.org_id,
        total=response.total,
        invited=len(invited),
        resent=len(resent),
        skipped_member=len(skipped_member),
        skipped_duplicate=len(skipped_duplicate),
        failed=len(failed),
    )
    return response


async def _invite_one(
    principal: Principal,
    role: str,
    raw_email: str,
    *,
    ip: str | None,
    user_agent: str | None,
    request_id: str | None,
) -> tuple[str, str | None]:
    """One email, one transaction. Returns (bucket, reason)."""
    try:
        email = _EMAIL_ADAPTER.validate_python(raw_email.strip())
    except ValidationError:
        return "failed", "not a valid email address"

    try:
        async with engine.begin() as conn:
            await service.set_org_guc(conn, principal.org_id)
            await require_live_admin(conn, principal)
            if role == "org_admin":
                await _lock_org_admins(conn, principal.org_id)
                assert_admin_governance(
                    actor_id=principal.user_id,
                    owner_id=await get_owner_id(conn, principal.org_id),
                    target_is_admin=False,
                    grants_admin=True,
                )
            email_bidx = cryptor().blind_index(email)
            existing_member = (
                await conn.execute(
                    text("SELECT status FROM users WHERE org_id = :org AND email_bidx = :bidx"),
                    {"org": principal.org_id, "bidx": email_bidx},
                )
            ).first()
            if existing_member is not None and existing_member.status != "removed":
                return "skipped_member", None

            had_pending = (
                await conn.execute(
                    text(
                        "SELECT 1 FROM invites WHERE org_id = :org AND email = :email AND status = 'pending'"
                    ),
                    {"org": principal.org_id, "email": email},
                )
            ).first() is not None

            await create_invite_tx(
                conn,
                CreateInviteRequest(email=email, role=role),
                principal,
                ip=ip,
                user_agent=user_agent,
                request_id=request_id,
            )
            return ("resent" if had_pending else "invited"), None
    except HTTPException as exc:
        return "failed", str(exc.detail)
    except Exception:  # noqa: BLE001 - one bad row must never kill the batch
        log.warning("invite_batch_item_failed", org_id=principal.org_id, exc_info=True)
        return "failed", "could not process this invite"


async def _load_cached_batch(batch_id: str, org_id: str) -> CreateInviteBatchResponse | None:
    async with engine.connect() as conn:
        await service.set_org_guc(conn, org_id)
        row = (
            await conn.execute(
                text("SELECT result FROM invite_batches WHERE id = :id"),
                {"id": batch_id},
            )
        ).first()
    if row is None:
        return None
    result = row.result if isinstance(row.result, dict) else json.loads(row.result)
    return CreateInviteBatchResponse.model_validate(result)


async def _store_batch_result(
    batch_id: str, principal: Principal, response: CreateInviteBatchResponse
) -> None:
    async with engine.begin() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await conn.execute(
            text(
                """
                INSERT INTO invite_batches (id, org_id, created_by, result)
                VALUES (:id, :org, :by, :result)
                ON CONFLICT (id) DO NOTHING
                """
            ),
            {
                "id": batch_id,
                "org": principal.org_id,
                "by": principal.user_id,
                "result": response.model_dump_json(),
            },
        )


@router.post(
    "/import/parse",
    response_model=ParseInviteImportResponse,
    dependencies=[Depends(enforce_origin)],
)
async def parse_invite_import(
    file: UploadFile = File(...),
    column: int | None = None,
    principal: Principal = Depends(require_org_admin),
) -> ParseInviteImportResponse:
    """Preview-only: extracts candidate email addresses from an uploaded
    .txt/.csv/.xlsx/.xls file. Creates nothing — the caller reviews the
    result and submits the ones it wants via POST /auth/invites/batch.
    """
    data = await file.read(_MAX_IMPORT_BYTES + 1)
    if len(data) > _MAX_IMPORT_BYTES:
        raise HTTPException(status.HTTP_413_REQUEST_ENTITY_TOO_LARGE, "file is too large")
    if not data:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "file is empty")

    name = (file.filename or "").lower()
    if name.endswith((".xlsx", ".xls")):
        return await _parse_spreadsheet(data, kind="xls" if name.endswith(".xls") else "xlsx", column=column)
    if name.endswith((".txt", ".csv")):
        return _parse_text(data)
    raise HTTPException(status.HTTP_415_UNSUPPORTED_MEDIA_TYPE, "only .txt, .csv, .xlsx and .xls are supported")


def _parse_text(data: bytes) -> ParseInviteImportResponse:
    try:
        text_body = data.decode("utf-8")
    except UnicodeDecodeError:
        raise HTTPException(status.HTTP_400_BAD_REQUEST, "file is not valid UTF-8 text")
    lines = [line.strip() for line in text_body.splitlines()]
    # .csv with a single `Email` column is just a .txt file with a header —
    # drop a first line that matches one of the recognized header names so a
    # CSV export doesn't end up with "Email" as its first "address".
    if lines and lines[0].strip().lower().strip('"') in _EMAIL_HEADER_NAMES:
        lines = lines[1:]
    emails = _dedupe(line for line in lines if line)
    return ParseInviteImportResponse(emails=emails[:MAX_BATCH_EMAILS], totalRowsSeen=len(lines), truncated=len(emails) > MAX_BATCH_EMAILS)


async def _parse_spreadsheet(data: bytes, *, kind: str, column: int | None) -> ParseInviteImportResponse:
    try:
        artifact = await convert_xlsx_to_sheets(data, kind=kind)
    except DocConverterError as exc:
        raise HTTPException(status.HTTP_422_UNPROCESSABLE_ENTITY, f"could not read this spreadsheet ({exc.code})")
    sheets = artifact.get("sheets") or []
    if not sheets:
        raise HTTPException(status.HTTP_422_UNPROCESSABLE_ENTITY, "the spreadsheet has no readable sheets")

    import csv
    import io

    sheet = sheets[0]
    rows = list(csv.reader(io.StringIO(sheet["csv"])))
    if not rows:
        return ParseInviteImportResponse(emails=[], totalRowsSeen=0, truncated=False)

    header = [cell.strip() for cell in rows[0]]
    body_rows = rows[1:]
    has_header = any(cell.lower() in _EMAIL_HEADER_NAMES for cell in header)

    if column is not None:
        idx = column
    elif has_header:
        idx = next(i for i, cell in enumerate(header) if cell.lower() in _EMAIL_HEADER_NAMES)
    elif len(header) == 1:
        # No recognized header and a single column: treat row 1 as data too,
        # matching .txt's one-address-per-line behavior.
        idx = 0
        body_rows = rows
    else:
        return ParseInviteImportResponse(
            emails=[], ambiguousColumns=header, totalRowsSeen=len(rows), truncated=bool(sheet.get("truncated"))
        )

    raw = [row[idx].strip() for row in body_rows if len(row) > idx and row[idx].strip()]
    emails = _dedupe(raw)
    return ParseInviteImportResponse(
        emails=emails[:MAX_BATCH_EMAILS],
        totalRowsSeen=len(body_rows),
        truncated=bool(sheet.get("truncated")) or len(emails) > MAX_BATCH_EMAILS,
    )


def _dedupe(values) -> list[str]:
    seen: set[str] = set()
    out: list[str] = []
    for value in values:
        key = value.lower()
        if key not in seen:
            seen.add(key)
            out.append(value)
    return out
