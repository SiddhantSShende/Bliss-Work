"""Service-to-service donation endpoints -- auth-svc only, validated by X-Internal-Token (the same
model as routes/internal.py; never JWT/principal authenticated). They are called only over the private
compose network; the edge Caddy answers 404 to any public path containing an /internal/ segment, and the
token check below is the second, independent gate.

auth-svc owns the AEIV credentials, the public webhook and the reconciliation job. It calls here to:
  * read a donation's own record, before signing a hand-over token for it (GET /{id});
  * list donations still pending after a few minutes, for reconciliation (GET /pending);
  * apply an authoritative AEIV snapshot, from a verified event or from the pull API (POST /apply).

Applying is idempotent and ordered by version (app/donation_sync.py), so a retried call or a replayed
event is harmless. HTTP 200 + an `outcome` word is the answer for anything semantic (stale, mismatch,
orphaned, invalid): only a failure to store or reach us is an error status, because auth-svc keeps an
event queued and retries when it sees one -- and retrying a mismatch would never change the answer.
"""
from __future__ import annotations

import uuid
from typing import Any, Literal

from fastapi import APIRouter, Header, HTTPException, Query, status
from internal_auth import internal_token_matches
from pydantic import BaseModel, Field
from sqlalchemy import text

from ..config import settings
from ..db import session
from .. import donation_events
from ..donation_metrics import SNAPSHOTS
from ..donation_service import ProviderUnavailable
from ..donation_sync import EVENT_TYPES, InvalidSnapshot, apply_snapshot, parse_snapshot
from ..logging_setup import log

router = APIRouter(prefix="/internal/v1/billing/donations")


def _require_internal(token: str | None) -> None:
    if not internal_token_matches(token, settings.internal_token):
        raise HTTPException(status.HTTP_401_UNAUTHORIZED, "invalid internal token")


def _require_hosted_sync() -> None:
    """The AEIV-hosted checkout is retired: its pull/apply endpoints answer 410 unless explicitly re-enabled."""
    if not settings.donations_aeiv_hosted_sync_enabled:
        raise HTTPException(status.HTTP_410_GONE, "AEIV-hosted donation sync is retired")


class EventRequest(BaseModel):
    """A signature-verified AEIV event forwarded by auth-svc. `eventId` is the envelope id exactly as delivered."""

    eventId: str = Field(min_length=1, max_length=200)
    eventType: str = Field(default="", max_length=200)
    data: Any = None


@router.post("/events")
async def provider_event(body: EventRequest, x_internal_token: str | None = Header(default=None)) -> dict:
    """Apply a forwarded event. 200 + outcome (processed | ignored | duplicate | failed) means "done, do not
    resend"; 503 means Razorpay could not be asked, so auth-svc keeps the event queued and retries. The event is
    stored before anything else and never settles a donation by itself (app/donation_events.py)."""
    _require_internal(x_internal_token)
    try:
        return await donation_events.process_event(body.eventId, body.eventType, body.data)
    except ProviderUnavailable:
        raise HTTPException(status.HTTP_503_SERVICE_UNAVAILABLE, "payment provider unavailable; retry") from None


@router.get("/pending")
async def list_pending(
    min_age_minutes: int = Query(default=5, ge=1, le=1440),
    max_age_days: int = Query(default=30, ge=1, le=365),
    limit: int = Query(default=200, ge=1, le=500),
    x_internal_token: str | None = Header(default=None),
) -> dict:
    """AEIV-owned donations still `pending`, older than `min_age_minutes` (the donor may still be paying
    before that) and younger than `max_age_days` (an abandoned checkout is not worth asking about forever)."""
    _require_internal(x_internal_token)
    _require_hosted_sync()
    async with session() as db:
        rows = (
            await db.execute(
                text(
                    "SELECT id, org_id, created_at FROM support_donations "
                    "WHERE status = 'pending' AND payment_provider = 'aeiv' "
                    "AND created_at <= now() - make_interval(mins => :min_age) "
                    "AND created_at > now() - make_interval(days => :max_age) "
                    "ORDER BY created_at LIMIT :limit"
                ),
                {"min_age": min_age_minutes, "max_age": max_age_days, "limit": limit},
            )
        ).all()
    return {"donations": [{"id": str(r.id), "orgId": str(r.org_id), "createdAt": r.created_at.isoformat()} for r in rows]}


@router.get("/{donation_id}")
async def get_donation(donation_id: str, x_internal_token: str | None = Header(default=None)) -> dict:
    """The facts auth-svc signs into a hand-over token. It reads them here rather than trusting the
    browser, so the amount in a token is always the amount billing-svc recorded."""
    _require_internal(x_internal_token)
    try:
        key = str(uuid.UUID(donation_id))
    except ValueError:
        raise HTTPException(status.HTTP_404_NOT_FOUND, "donation not found") from None
    async with session() as db:
        row = (await db.execute(text("SELECT * FROM support_donations WHERE id = :id"), {"id": key})).first()
    if row is None:
        raise HTTPException(status.HTTP_404_NOT_FOUND, "donation not found")
    return {"id": str(row.id), "orgId": str(row.org_id), "userId": str(row.user_id), "provider": row.payment_provider,
            "status": row.status, "amountMinor": int(row.amount_minor), "currency": row.currency}


class ApplyRequest(BaseModel):
    trigger: Literal["event", "pull"]
    data: dict
    eventId: str | None = None
    eventType: str | None = None


@router.post("/apply")
async def apply(body: ApplyRequest, x_internal_token: str | None = Header(default=None)) -> dict:
    _require_internal(x_internal_token)
    _require_hosted_sync()
    try:
        if body.trigger == "event" and body.eventType not in EVENT_TYPES:
            raise InvalidSnapshot("unsupported event type")
        # An event can never describe a pending donation; only the pull API can.
        snap = parse_snapshot(body.data, allow_pending=body.trigger == "pull")
    except InvalidSnapshot as exc:
        SNAPSHOTS.labels(outcome="invalid", trigger=body.trigger).inc()
        log.error("aeiv_donation_snapshot_invalid", event_id=body.eventId, trigger=body.trigger, reason=str(exc))
        return {"outcome": "invalid"}
    async with session() as db:
        outcome = await apply_snapshot(db, snap, trigger=body.trigger, event_id=body.eventId)
        await db.commit()
    return {"outcome": outcome}
