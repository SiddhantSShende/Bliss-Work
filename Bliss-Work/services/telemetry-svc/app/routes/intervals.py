"""The cursor engine's delivery endpoint, and the org's tracking controls."""
from __future__ import annotations

from fastapi import APIRouter, Depends, HTTPException, Request, Response, status

from ..activity_model import IntervalAck, IntervalBatch, TrackingSettings
from ..auth import Principal, require_principal
from ..db import session, set_org_context
from ..audit_forward import AuditForwardError, AuditRefused, forward_setting_events
from ..intervals import get_settings, ingest_batch, put_settings, setting_changes
from .ingest import _client_ip
from ..rate_limit import limiter
from ..task_check import TaskCheckUnavailable
from .. import sessions as sess
from .subject import require_admin

router = APIRouter(prefix="/telemetry", tags=["intervals"])


@router.post("/intervals", response_model=IntervalAck)
@limiter.limit("60/minute")
async def post_intervals(
    request: Request,
    response: Response,  # required by slowapi (headers_enabled) to inject rate-limit headers
    body: IntervalBatch,
    principal: Principal = Depends(require_principal),
) -> IntervalAck:
    """Accept one batch of intervals from a client's cursor engine.

    Identity comes from the verified token, never the body. Every interval is
    validated against the server clock; the response says exactly which were
    stored, which were already held, and which were refused for good — the
    client deletes all three from its buffer, and keeps only what it never got
    an answer for (a non-2xx).
    """
    now = sess.utcnow()
    async with session() as db:
        await set_org_context(db, principal.org_id)
        try:
            ack = await ingest_batch(
                db, org_id=principal.org_id, user_id=principal.user_id, batch=body, now=now,
                auth_session_id=principal.session_id,
            )
        except TaskCheckUnavailable:
            # Transient: the client keeps the batch and resends. Nothing was stored (the transaction
            # is abandoned), nothing was attributed unchecked, and nothing is lost.
            raise HTTPException(status.HTTP_503_SERVICE_UNAVAILABLE, "task validation unavailable, retry") from None
        await db.commit()
    return ack


@router.get("/settings", response_model=TrackingSettings)
async def read_settings(principal: Principal = Depends(require_principal)) -> TrackingSettings:
    """What the org has configured. Every member may read it: it is what their
    own client is told to do, and hiding it would hide the rules from the people
    they apply to."""
    async with session() as db:
        await set_org_context(db, principal.org_id)
        return await get_settings(db, principal.org_id)


@router.put("/settings", response_model=TrackingSettings)
async def write_settings(
    request: Request, body: TrackingSettings, principal: Principal = Depends(require_principal)
) -> TrackingSettings:
    """Change the workspace's activity-tracking switch / idle threshold (org admins only).

    A change to what is recorded about people is an audited act: it is reported to auth-svc's hash-chained
    audit log (actor, organisation, what changed from and to) BEFORE the transaction commits, and it
    commits only if auth-svc confirms. If the audit cannot be written the change is not made."""
    require_admin(principal)
    async with session() as db:
        await set_org_context(db, principal.org_id)
        previous = await get_settings(db, principal.org_id)
        saved = await put_settings(db, principal.org_id, principal.user_id, body)
        events = setting_changes(
            previous, saved, principal.user_id,
            {"requestId": request.headers.get("x-request-id"), "ip": _client_ip(request),
             "userAgent": (request.headers.get("user-agent") or "")[:256]},
        )
        try:
            await forward_setting_events(principal.org_id, events)
        except AuditRefused:
            raise HTTPException(status.HTTP_403_FORBIDDEN, "not authorised to change this setting") from None
        except AuditForwardError:
            raise HTTPException(status.HTTP_503_SERVICE_UNAVAILABLE, "audit record unavailable, retry") from None
        await db.commit()
    return saved
