from __future__ import annotations

import asyncio
import uuid

from fastapi import APIRouter, HTTPException, Query
from sqlalchemy import text

from crypto import cryptor

from ..auth import Principal, PrincipalDep
from ..db import session, set_org_context
from ..projects import AUTHORIZED_PROJECT_SQL, normalize_project_name, project_name_hash
from ..schemas import ProjectDTO

router = APIRouter()

_DEFAULT_LIMIT = 50
_MAX_LIMIT = 100

# Single definition lives in ..projects (the project-filing gate needs the same predicate).
_AUTHORIZED_PROJECT = AUTHORIZED_PROJECT_SQL


def _can_complete(row, me: str, roles: list[str]) -> bool:
    return str(row.created_by) == me or "org_admin" in roles


async def _channel_ids(db, org_id: str, project_id: str) -> list[str]:
    rows = (
        await db.execute(
            text(
                "SELECT channel_id FROM project_channels "
                "WHERE org_id = :org AND project_id = :pid ORDER BY created_at"
            ),
            {"org": org_id, "pid": project_id},
        )
    ).all()
    return [str(r.channel_id) for r in rows]


async def _project_dto(db, org_id: str, row, me: str, roles: list[str]) -> ProjectDTO:
    name = await cryptor().decrypt(db, org_id, row.name_enc)
    return ProjectDTO(
        id=str(row.id),
        name=name or "",
        channelId=str(row.channel_id),
        channelIds=await _channel_ids(db, org_id, str(row.id)),
        status=row.status,
        canComplete=_can_complete(row, me, roles),
    )


@router.get("/projects/by-name", response_model=ProjectDTO)
async def project_by_name(
    name: str = Query(min_length=1, max_length=200),
    principal: Principal = PrincipalDep,
) -> ProjectDTO:
    normalized = normalize_project_name(name)
    if not normalized:
        raise HTTPException(status_code=404, detail="project not found")
    name_hash = project_name_hash(normalized)
    async with session() as db:
        await set_org_context(db, principal.org_id)
        row = (
            await db.execute(
                text(
                    "SELECT p.id, p.name_enc, p.channel_id, p.created_by, p.status FROM projects p "
                    "WHERE p.org_id = :org AND p.name_hash = :name_hash "
                    "AND p.channel_id IS NOT NULL AND " + _AUTHORIZED_PROJECT
                ),
                {"org": principal.org_id, "name_hash": name_hash, "me": principal.user_id},
            )
        ).first()
        if row is None:
            raise HTTPException(status_code=404, detail="project not found")
        return await _project_dto(db, principal.org_id, row, principal.user_id, principal.roles)


@router.get("/projects", response_model=list[ProjectDTO])
async def projects(
    principal: Principal = PrincipalDep,
    limit: int = Query(default=_DEFAULT_LIMIT, ge=1, le=_MAX_LIMIT),
    offset: int = Query(default=0, ge=0),
) -> list[ProjectDTO]:
    async with session() as db:
        await set_org_context(db, principal.org_id)
        rows = (
            await db.execute(
                text(
                    "SELECT p.id, p.name_enc, p.channel_id, p.created_by, p.status FROM projects p "
                    "WHERE p.org_id = :org AND p.channel_id IS NOT NULL AND "
                    + _AUTHORIZED_PROJECT
                    + " ORDER BY p.created_at DESC, p.id DESC LIMIT :limit OFFSET :offset"
                ),
                {
                    "org": principal.org_id,
                    "me": principal.user_id,
                    "limit": limit,
                    "offset": offset,
                },
            )
        ).all()
        ciphertexts = [row.name_enc for row in rows]
        versions = {version for version in (cryptor().peek_version(blob) for blob in ciphertexts) if version is not None}
        await cryptor().warm_dek_versions(db, principal.org_id, versions)

        project_ids = [str(row.id) for row in rows]
        channel_rows = (
            await db.execute(
                text(
                    "SELECT project_id, channel_id FROM project_channels "
                    "WHERE org_id = :org AND project_id = ANY(:pids) ORDER BY created_at"
                ),
                {"org": principal.org_id, "pids": project_ids},
            )
        ).all()
    channels_by_project: dict[str, list[str]] = {}
    for r in channel_rows:
        channels_by_project.setdefault(str(r.project_id), []).append(str(r.channel_id))

    names = await asyncio.to_thread(
        cryptor().decrypt_batch_cached, principal.org_id, ciphertexts
    )
    return [
        ProjectDTO(
            id=str(row.id),
            name=name or "",
            channelId=str(row.channel_id),
            channelIds=channels_by_project.get(str(row.id), [str(row.channel_id)]),
            status=row.status,
            canComplete=_can_complete(row, principal.user_id, principal.roles),
        )
        for row, name in zip(rows, names, strict=True)
    ]


@router.get("/projects/{project_id}", response_model=ProjectDTO)
async def project_detail(
    project_id: str,
    principal: Principal = PrincipalDep,
) -> ProjectDTO:
    try:
        canonical_id = str(uuid.UUID(project_id))
    except ValueError as exc:
        raise HTTPException(status_code=404, detail="project not found") from exc
    async with session() as db:
        await set_org_context(db, principal.org_id)
        row = (
            await db.execute(
                text(
                    "SELECT p.id, p.name_enc, p.channel_id, p.created_by, p.status FROM projects p "
                    "WHERE p.id = :id AND p.org_id = :org "
                    "AND p.channel_id IS NOT NULL AND " + _AUTHORIZED_PROJECT
                ),
                {"id": canonical_id, "org": principal.org_id, "me": principal.user_id},
            )
        ).first()
        if row is None:
            raise HTTPException(status_code=404, detail="project not found")
        return await _project_dto(db, principal.org_id, row, principal.user_id, principal.roles)
