"""Internal: organisation-setting changes made through another service, into the hash-chained audit log.

telemetry-svc owns the workspace's activity-tracking settings (switch + idle threshold). Turning measurement
of people's activity on or off, or changing how long a pause counts as idleness, is exactly the kind of
administrative act the audit log exists for — and auth-svc is the log's only writer (the chain is per-org and
serialised by one advisory lock). So telemetry reports each change here and this module appends it through the
same `service.write_audit` every other audit row uses: no second audit store.

Who is trusted for what
  * The CALLER is another of our services, authenticated by `X-Internal-Token` (fail-closed, constant-time).
    It takes the org and the actor from a verified JWT, never from a request body.
  * The ACTOR is still checked here, independently: they must belong to the org AND currently hold org_admin.
    A role revoked a moment ago (a JWT that has not expired yet) does not get to change a setting and have it
    recorded as legitimate; such an event is `rejected`, and the caller must refuse the change.

Delivery is at-least-once and idempotent on `meta.eventId`.

Written with `target` = the org, the same convention as `org.mfa_policy_changed`.
"""
from __future__ import annotations

import os
from typing import Literal
from uuid import UUID

from fastapi import APIRouter, Depends, Header, HTTPException, status
from internal_auth import internal_token_matches
from pydantic import BaseModel, ConfigDict, Field, StrictBool, StrictInt
from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .. import service
from ..db import engine

router = APIRouter(prefix="/internal", tags=["internal"])

_INTERNAL_TOKEN = os.getenv("AUTH_INTERNAL_TOKEN", "")

#: setting name (as the caller reports it) → the audit action it is recorded under.
SETTING_ACTIONS: dict[str, str] = {
    "activity.tracking_enabled": "org.activity_tracking_changed",
    "activity.idle_threshold_seconds": "org.activity_idle_threshold_changed",
}
Setting = Literal["activity.tracking_enabled", "activity.idle_threshold_seconds"]


class OrgSettingEvent(BaseModel):
    model_config = ConfigDict(extra="forbid")

    eventId: UUID
    actorId: UUID
    setting: Setting
    previous: StrictBool | StrictInt
    new: StrictBool | StrictInt
    requestId: str | None = Field(default=None, max_length=64)
    ip: str | None = Field(default=None, max_length=64)
    userAgent: str | None = Field(default=None, max_length=256)


class OrgSettingBatch(BaseModel):
    model_config = ConfigDict(extra="forbid")

    orgId: UUID
    events: list[OrgSettingEvent] = Field(min_length=1, max_length=10)


class OrgSettingResult(BaseModel):
    written: int
    duplicates: int
    rejected: int


def setting_meta(ev: OrgSettingEvent) -> dict:
    meta: dict = {
        "setting": ev.setting,
        "previous": ev.previous,
        "new": ev.new,
        "eventId": str(ev.eventId),
        # The change itself is witnessed by the owning service, not by this one.
        "reportedBy": "telemetry-svc",
    }
    for key, val in (("requestId", ev.requestId), ("ip", ev.ip), ("userAgent", ev.userAgent)):
        if val is not None:
            meta[key] = val
    return meta


async def record_setting_events_tx(conn: AsyncConnection, org_id: str, events: list[OrgSettingEvent]) -> OrgSettingResult:
    """Append each event to the org's chain unless it is already there.

    Assumes `service.set_org_guc(conn, org_id)` has run. The org's audit lock is taken BEFORE the existence
    check (it is re-entrant, so `write_audit` taking it again is free): checked outside the lock, two
    deliveries of one event could both see "absent" and both write."""
    await conn.execute(text("SELECT pg_advisory_xact_lock(hashtext(:k)::bigint)"), {"k": f"audit:{org_id}"})
    written = duplicates = rejected = 0
    admins: dict[str, bool] = {}
    for ev in events:
        actor = str(ev.actorId)
        if actor not in admins:
            member = (
                await conn.execute(text("SELECT 1 FROM users WHERE org_id = :o AND id = CAST(:u AS uuid)"), {"o": org_id, "u": actor})
            ).first()
            admins[actor] = member is not None and "org_admin" in await service.roles_for_user(conn, actor)
        if not admins[actor]:
            rejected += 1
            continue
        seen = (
            await conn.execute(
                text("SELECT 1 FROM audit_log WHERE org_id = :o AND action = ANY(CAST(:a AS text[])) AND meta ->> 'eventId' = :e"),
                {"o": org_id, "a": list(SETTING_ACTIONS.values()), "e": str(ev.eventId)},
            )
        ).first()
        if seen is not None:
            duplicates += 1
            continue
        await service.write_audit(
            conn, org_id=org_id, actor_id=actor, action=SETTING_ACTIONS[ev.setting], target=org_id, meta=setting_meta(ev)
        )
        written += 1
    return OrgSettingResult(written=written, duplicates=duplicates, rejected=rejected)


async def require_internal_token(x_internal_token: str = Header(default="", alias="X-Internal-Token")) -> None:
    """A dependency rather than a line in the handler: FastAPI resolves it before it validates the body, so an
    unauthenticated caller learns nothing about the request schema from a 422."""
    if not internal_token_matches(x_internal_token, _INTERNAL_TOKEN):
        raise HTTPException(status.HTTP_401_UNAUTHORIZED, "bad internal token")


@router.post("/audit/org-setting-events", response_model=OrgSettingResult, dependencies=[Depends(require_internal_token)])
async def record_org_setting_events(body: OrgSettingBatch) -> OrgSettingResult:
    """Append organisation-setting changes to an org's audit chain. Idempotent."""
    org_id = str(body.orgId)
    async with engine.begin() as conn:
        await service.set_org_guc(conn, org_id)
        return await record_setting_events_tx(conn, org_id, body.events)
