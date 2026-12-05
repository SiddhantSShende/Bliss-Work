"""Reliable, idempotent notice to AEIV that BlissWork deleted an organisation.

* Written by `enqueue` INSIDE the purge transaction (`jobs.purge_orgs.purge_one`, which BOTH deletion paths use: the user-requested
  purge and the billing-driven executor), so the intent commits or rolls back together with the deletion and survives a crash.
* Delivered by `deliver_due` (called from billing-sync): authenticated `POST /organizations/{ref}/deleted` (handoff section 3; body `{}`;
  AEIV documents it as idempotent), outside any database transaction. A row is claimed with a lease (`next_attempt_at`), so a sender
  that dies mid-call is retried; a delivered row is never sent again; one row per organisation means no duplicate or contradictory
  notices. Failures back off (60 s doubling, capped at 6 h) up to BILLING_AEIV_NOTICE_MAX_ATTEMPTS, then `failed_permanent` with an
  alertable log and metric.
* Only organisations AEIV can know about get a notice: a subscription id on record, a handover token ever issued, or an AEIV event.
* The notice is an announcement only. It gives AEIV no say over BlissWork's data and BlissWork never waits for it before deleting.
"""
from __future__ import annotations

import json
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .. import service
from ..config import settings
from ..db import engine
from ..logging_config import log
from . import aeiv_client, signing

LEASE = timedelta(minutes=5)
BACKOFF_BASE_SECONDS = 60
BACKOFF_CAP = timedelta(hours=6)


def _backoff(attempts: int) -> timedelta:
    return min(BACKOFF_CAP, timedelta(seconds=BACKOFF_BASE_SECONDS * 2 ** max(0, attempts - 1)))


async def enqueue(conn: AsyncConnection, org_id: str) -> bool:
    """Record, in the caller's (purge) transaction, that AEIV must be told. True iff a NEW notice was queued."""
    known = (await conn.execute(text(
        "SELECT 1 WHERE EXISTS (SELECT 1 FROM organization_subscriptions WHERE org_id=:o AND aeiv_subscription_id IS NOT NULL) "
        "OR EXISTS (SELECT 1 FROM billing_handover_tokens WHERE org_id=:o) "
        "OR EXISTS (SELECT 1 FROM billing_events WHERE org_id=:o)"), {"o": str(org_id)})).first()
    if known is None:
        return False  # AEIV has never heard of this organisation: nothing to cancel there
    r = await conn.execute(text("INSERT INTO aeiv_deletion_notices (org_id) VALUES (:o) ON CONFLICT (org_id) DO NOTHING"), {"o": str(org_id)})
    if r.rowcount:
        log.info("aeiv_deletion_notice_queued", org_id=str(org_id))
    return r.rowcount == 1


@dataclass
class NoticeRun:
    delivered: int = 0
    retried: int = 0
    failed_permanent: int = 0
    skipped_unconfigured: bool = False

    @property
    def failures(self) -> int:
        return self.failed_permanent


def _configured() -> bool:
    try:
        return bool(signing.parse_secrets(settings.aeiv_api_secrets))
    except ValueError:
        return False


async def deliver_due(now: datetime | None = None, *, limit: int = 25) -> NoticeRun:
    n = now or datetime.now(timezone.utc)
    out = NoticeRun()
    if not _configured():
        out.skipped_unconfigured = True      # rows stay pending (and visible in the metrics); nothing is dropped or marked delivered
        log.error("aeiv_deletion_notice_not_configured")
        return out
    async with engine.begin() as conn:       # claim: short transaction, then the network call happens with NO transaction open
        await service.set_bypass_rls(conn)
        ids = [str(r[0]) for r in (await conn.execute(
            text("SELECT org_id FROM aeiv_deletion_notices WHERE status IN ('pending', 'sending') AND next_attempt_at <= :n "
                 "ORDER BY next_attempt_at LIMIT :l FOR UPDATE SKIP LOCKED"), {"n": n, "l": limit})).all()]
        if ids:
            await conn.execute(
                text("UPDATE aeiv_deletion_notices SET status='sending', attempts=attempts+1, last_attempt_at=:n, next_attempt_at=:lease "
                     "WHERE org_id = ANY(CAST(:ids AS uuid[]))"), {"n": n, "lease": n + LEASE, "ids": ids})
    for org_id in ids:
        try:
            resp = await aeiv_client.notify_deleted(org_id)
            if not isinstance(resp, dict) or str(resp.get("organization_ref", "")).lower() != org_id.lower():
                raise aeiv_client.AeivError(502, "bad_response")   # an answer about another organisation is not our confirmation
            await _finish(org_id, n, ok=True, response={"cancelled": len(resp.get("cancelled") or []),
                                                        "announced_deleted": len(resp.get("announced_deleted") or [])})
            out.delivered += 1
        except Exception as exc:  # noqa: BLE001 -- any failure is a retry, never a loss
            code = f"{exc.status}_{exc.code}" if isinstance(exc, aeiv_client.AeivError) else type(exc).__name__
            if await _finish(org_id, n, ok=False, error=code):
                out.failed_permanent += 1
            else:
                out.retried += 1
    return out


async def _finish(org_id: str, n: datetime, *, ok: bool, response: dict | None = None, error: str = "") -> bool:
    """Record the attempt's result. Returns True iff the notice has now failed PERMANENTLY."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        if ok:
            await conn.execute(text("UPDATE aeiv_deletion_notices SET status='delivered', delivered_at=:n, last_error=NULL, "
                                    "response=CAST(:r AS jsonb) WHERE org_id=:o AND status='sending'"),
                               {"n": n, "r": json.dumps(response or {}), "o": org_id})
            log.info("aeiv_deletion_notice_delivered", org_id=org_id)
            return False
        attempts = (await conn.execute(text("SELECT attempts FROM aeiv_deletion_notices WHERE org_id=:o FOR UPDATE"), {"o": org_id})).scalar() or 1
        if attempts >= settings.billing_aeiv_notice_max_attempts:
            await conn.execute(text("UPDATE aeiv_deletion_notices SET status='failed_permanent', last_error=:e WHERE org_id=:o"),
                               {"e": error[:300], "o": org_id})
            log.error("aeiv_deletion_notice_failed_permanently", org_id=org_id, attempts=attempts, error=error[:80])
            return True
        await conn.execute(text("UPDATE aeiv_deletion_notices SET status='pending', last_error=:e, next_attempt_at=:t WHERE org_id=:o"),
                           {"e": error[:300], "t": n + _backoff(attempts), "o": org_id})
        log.warning("aeiv_deletion_notice_retry_scheduled", org_id=org_id, attempts=attempts, error=error[:80])
        return False


async def collect_metrics(now: datetime | None = None) -> dict:
    """Counts and ages only: no tenant identifiers."""
    n = now or datetime.now(timezone.utc)
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        r = (await conn.execute(text(
            "SELECT count(*) FILTER (WHERE status IN ('pending','sending')) AS pending, "
            "count(*) FILTER (WHERE status = 'failed_permanent') AS failed_permanent, "
            "count(*) FILTER (WHERE status IN ('pending','sending') AND attempts > 0) AS retrying, "
            "COALESCE(extract(epoch FROM (:n - min(created_at) FILTER (WHERE status IN ('pending','sending')))), 0) AS oldest "
            "FROM aeiv_deletion_notices"), {"n": n})).mappings().one()
    return {"pending": int(r["pending"]), "failed_permanent": int(r["failed_permanent"]), "retrying": int(r["retrying"]),
            "oldest_pending_seconds": int(r["oldest"])}
