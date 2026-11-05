"""May this person attribute their activity to these tasks?

Asked by telemetry-svc before it stores an interval that names a task (cursor-primary activity
measurement, `FOCUS` time). A task id in an activity record is a CLAIM made by a client, so the
service that owns tasks is asked whether the claim is allowed.

The rule: the task must be in the person's own organisation AND they must be its allocator or an
assignee who has not left or ignored it. Everything else — another org's task, a task the person has
nothing to do with, one that does not exist — is simply absent from the answer, so the reply cannot be
used to discover which task ids exist.

Auth: shared X-Internal-Token (TASK_INTERNAL_TOKEN), fail closed. The org is bound as the RLS context
before the query, so the database itself refuses to look beyond it.
"""
from __future__ import annotations

from uuid import UUID

from fastapi import APIRouter, Header, HTTPException, status
from pydantic import BaseModel, ConfigDict, Field
from sqlalchemy import text

from internal_auth import internal_token_matches

from ..config import settings
from ..db import session, set_org_context

router = APIRouter()

MAX_IDS = 100


class AttributionRequest(BaseModel):
    model_config = ConfigDict(extra="forbid")

    orgId: UUID
    userId: UUID
    taskIds: list[UUID] = Field(min_length=1, max_length=MAX_IDS)


class AttributionResponse(BaseModel):
    allowed: list[UUID]


@router.post("/internal/tasks/attribution", response_model=AttributionResponse)
async def task_attribution(
    body: AttributionRequest,
    internal_token: str | None = Header(default=None, alias="X-Internal-Token"),
) -> AttributionResponse:
    if not settings.internal_token or not internal_token_matches(internal_token or "", settings.internal_token):
        raise HTTPException(status.HTTP_401_UNAUTHORIZED, "bad internal token")
    async with session() as db:
        await set_org_context(db, str(body.orgId))
        rows = (
            await db.execute(
                text(
                    """
                    SELECT t.id FROM tasks t
                     WHERE t.org_id = :org AND t.id = ANY(CAST(:ids AS uuid[]))
                       AND (t.sender_id = :uid
                            OR EXISTS (SELECT 1 FROM task_assignees a
                                        WHERE a.task_id = t.id AND a.org_id = t.org_id
                                          AND a.assignee_id = :uid
                                          AND a.status NOT IN ('LEFT', 'IGNORED')))
                    """
                ),
                {"org": str(body.orgId), "uid": str(body.userId), "ids": [str(i) for i in set(body.taskIds)]},
            )
        ).all()
    return AttributionResponse(allowed=[r.id for r in rows])
