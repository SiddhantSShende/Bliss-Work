"""AEIV event inbox: store first, then apply as an idempotent snapshot.

Rules (Appendix A.4):
  * unique event_id; a duplicate is a no-op;
  * every event carries the WHOLE current state, so apply it as a snapshot;
  * ignore any event whose version is not above the last applied one for the
    same aeiv_subscription_id (recorded `stale`);
  * a DIFFERENT subscription id while the stored one is still live is a
    `conflict` (AEIV may have charged twice): never overwritten, alert;
  * an organization on a LIVE complimentary grant is likewise a `conflict`: the
    owner-authorized grant is never overwritten by an event, and a paid
    subscription only takes over once the grant has ended or been revoked;
  * unknown organization => `orphaned`; a bug => `failed` (retried by the
    worker). None of these ever turns into an HTTP 4xx for AEIV.

Events that are NOT `subscription.*` are not subscription snapshots and never touch the subscription state machine.
If they name Razorpay donation ids (BlissWork-owned donations; AEIV only relays the one Razorpay webhook) they are
forwarded, stored-first, to billing-svc, which re-fetches the payment from Razorpay and settles; see `_apply_other`.
"""
from __future__ import annotations

import json
import uuid
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from ..db import engine
from ..logging_config import log
from .. import service
from . import billing_svc_client, donation_hints, entitlement, lifecycle, notify
from .state_machine import ENDED_AEIV, Status

RECEIVED, PROCESSED, STALE, CONFLICT, ORPHANED, FAILED = (
    "received", "processed", "stale", "conflict", "orphaned", "failed")
_TERMINAL = {PROCESSED, STALE, CONFLICT, ORPHANED}


@dataclass(frozen=True)
class Outcome:
    status: str
    event_type: str | None = None
    org_id: str | None = None
    transition: lifecycle.Transition | None = None
    detail: str | None = None


def _dt(v):
    if not v:
        return None
    return datetime.fromisoformat(str(v).replace("Z", "+00:00"))


def _uuid_or_none(v) -> str | None:
    try:
        return str(uuid.UUID(str(v)))
    except (ValueError, AttributeError, TypeError):
        return None


async def store_event(conn: AsyncConnection, envelope: dict, *, signature_status: str = "verified") -> bool:
    """INSERT ... ON CONFLICT DO NOTHING. True iff this call stored it."""
    data = envelope.get("data") if isinstance(envelope.get("data"), dict) else {}
    ref = data.get("organization_ref")
    r = await conn.execute(
        text("INSERT INTO billing_events (event_id, org_id, organization_ref, aeiv_subscription_id, "
             "event_type, version, payload, signature_status) "
             "VALUES (:id, :org, :ref, :sub, :type, :ver, CAST(:p AS jsonb), :sig) "
             "ON CONFLICT (event_id) DO NOTHING"),
        {"id": str(envelope["id"]), "org": _uuid_or_none(ref), "ref": None if ref is None else str(ref)[:200],
         "sub": data.get("aeiv_subscription_id"), "type": str(envelope.get("type", "unknown"))[:100],
         "ver": data.get("version") if isinstance(data.get("version"), int) else None,
         "p": json.dumps(envelope), "sig": signature_status})
    return r.rowcount == 1


async def _mark(conn: AsyncConnection, event_id: str, status: str, error: str | None = None) -> None:
    await conn.execute(
        text("UPDATE billing_events SET processing_status=:s, processed_at=now(), error=:e, "
             "next_retry_at=NULL WHERE event_id=:id"),
        {"s": status, "e": error, "id": event_id})


def _complimentary_live(row, now: datetime) -> bool:
    """An owner-authorized grant that has not ended. Asks the resolver (revoking sets
    the period end to the revocation time), so this can never disagree with it."""
    return row["complimentary_grant_id"] is not None and entitlement._resolution(row, now).status == Status.ACTIVE


def _is_live(row, now: datetime) -> bool:
    return bool(row["aeiv_subscription_id"]) and bool(row["grants_access"]) \
        and row["aeiv_status"] not in ENDED_AEIV


async def process_event(event_id: str, now: datetime | None = None) -> Outcome:
    """Apply one stored event. Never raises: failures are recorded and retried."""
    n = now or datetime.now(timezone.utc)
    try:
        if not await _is_subscription_event(event_id):
            return await _apply_other(event_id)
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)
            out = await _apply(conn, event_id, n)
        return out
    except Exception as exc:  # noqa: BLE001 — the inbox must absorb any bug
        log.error("billing_event_failed", event_id=event_id, error=type(exc).__name__)
        try:
            async with engine.begin() as conn:
                await service.set_bypass_rls(conn)
                await conn.execute(
                    text("UPDATE billing_events SET processing_status='failed', retry_count=retry_count+1, "
                         "error=:e, next_retry_at=:t WHERE event_id=:id AND processing_status IN ('received','failed')"),
                    {"e": f"{type(exc).__name__}: {str(exc)[:300]}", "id": event_id,
                     "t": n + timedelta(seconds=min(3600, 30 * 2 ** 3))})
        except Exception:  # noqa: BLE001
            log.error("billing_event_failure_unrecorded", event_id=event_id)
        return Outcome(FAILED, detail=type(exc).__name__)


async def _is_subscription_event(event_id: str) -> bool:
    """Everything AEIV has ever sent for subscriptions is `subscription.*`; those keep their original path.
    A row that is missing is left to `_apply`, which reports it."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        t = (await conn.execute(text("SELECT event_type FROM billing_events WHERE event_id=:i"),
                                {"i": event_id})).scalar()
    return t is None or str(t).startswith("subscription.")


class DonationEventRetry(Exception):
    """billing-svc could not conclude (e.g. Razorpay was unavailable): keep the event queued, never discard it."""


# billing-svc's word -> the inbox status. `ignored` (it recognised nothing of ours in the event) and `duplicate`
# (it already handled this event id) are done: re-sending would not change the answer.
_FORWARD_OUTCOME = {"processed": PROCESSED, "duplicate": PROCESSED, "ignored": PROCESSED}
_REJECTED_BY_BILLING = (400, 413, 422)  # a permanent refusal of THIS payload: park it for a person, do not loop


async def _apply_other(event_id: str) -> Outcome:
    """A signed event that is not a subscription event.

    * names Razorpay donation ids (see donation_hints) -> hand the STORED envelope to billing-svc, which records
      it (idempotent on the event id), independently fetches the payment/refund/dispute from Razorpay and applies
      the verified result. The event is marked done only AFTER billing-svc answers; an outage, a 5xx, an unknown
      route during a rolling deploy or an answer of `retry` leaves it queued for the worker (never discarded);
    * a retired AEIV-hosted-checkout `donation.*` event without any Razorpay id -> kept, status `stale`, with a
      note that the hosted flow is retired (it is NOT applied to any donation);
    * anything else -> kept, `conflict` "unsupported event type": a person should see it, nothing is guessed."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        row = (await conn.execute(
            text("SELECT payload, processing_status FROM billing_events WHERE event_id=:i"),
            {"i": event_id})).mappings().first()
    if row is None:
        return Outcome(FAILED, detail="missing")
    if row["processing_status"] in _TERMINAL:
        return Outcome(row["processing_status"], detail="already_done")
    payload = row["payload"] if isinstance(row["payload"], dict) else json.loads(row["payload"])
    etype = str(payload.get("type", ""))
    data = payload.get("data") if isinstance(payload.get("data"), dict) else None
    hints = donation_hints.harvest_hints(data) if data is not None else donation_hints.Hints()
    if hints.empty():
        if etype.startswith("donation."):
            status, note = STALE, "retired: AEIV-hosted donation event recorded, not applied (donations are BlissWork-owned)"
        else:
            status, note = CONFLICT, f"unsupported event type: {etype[:60]}"
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)
            await _mark(conn, event_id, status, note)
        log.warning("billing_event_not_applicable", event_id=event_id, type=etype[:60], status=status)
        return Outcome(status, etype, detail="no_donation_hints")
    try:
        out = await billing_svc_client.forward_donation_event(event_id=event_id, event_type=etype, data=data)
    except billing_svc_client.BillingSvcError as exc:
        if exc.status not in _REJECTED_BY_BILLING:
            raise  # transient or skew: process_event records `failed` + back-off, the worker retries
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)
            await _mark(conn, event_id, CONFLICT, f"billing-svc rejected the event: {exc.status}")
        log.error("billing_donation_event_rejected", event_id=event_id, status=exc.status)
        return Outcome(CONFLICT, etype, detail="rejected")
    word = str(out["outcome"])
    if word == "retry":
        raise DonationEventRetry(f"billing-svc could not conclude {event_id}")
    status = _FORWARD_OUTCOME[word]
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await _mark(conn, event_id, status, None if word == "processed" else f"billing-svc: {word}")
    return Outcome(status, etype, detail=word)


async def _apply(conn: AsyncConnection, event_id: str, now: datetime) -> Outcome:
    row = (await conn.execute(
        text("SELECT event_id, payload, processing_status, retry_count FROM billing_events "
             "WHERE event_id=:id FOR UPDATE"), {"id": event_id})).mappings().first()
    if row is None:
        return Outcome(FAILED, detail="missing")
    if row["processing_status"] in _TERMINAL:
        return Outcome(row["processing_status"], detail="already_done")
    payload = row["payload"] if isinstance(row["payload"], dict) else json.loads(row["payload"])
    etype = str(payload.get("type", ""))
    data = payload.get("data") if isinstance(payload.get("data"), dict) else {}

    org_id = _uuid_or_none(data.get("organization_ref"))
    exists = org_id and (await conn.execute(
        text("SELECT 1 FROM orgs WHERE id=:o AND deleted_at IS NULL"), {"o": org_id})).first()
    if not exists:
        await _mark(conn, event_id, ORPHANED, "unknown organization")
        log.error("billing_event_orphaned", event_id=event_id, ref=str(data.get("organization_ref"))[:64])
        await notify.notify_platform(conn, notify.PLATFORM_ORPHAN, event_id,
                                     reference=str(data.get("organization_ref"))[:64], eventType=etype)
        return Outcome(ORPHANED, etype)

    await service.set_org_guc(conn, org_id)
    sub = await entitlement.lock_row(conn, org_id, now)
    version = data.get("version")
    sub_id = data.get("aeiv_subscription_id")
    if not isinstance(version, int) or not sub_id:
        await _mark(conn, event_id, FAILED, "malformed event data")
        return Outcome(FAILED, etype, org_id, detail="malformed")

    if _complimentary_live(sub, now):
        await _mark(conn, event_id, CONFLICT, f"complimentary grant {sub['complimentary_grant_id']} is live")
        log.error("billing_event_blocked_by_complimentary", org_id=org_id, event_id=event_id, incoming=sub_id)
        await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, org_id,
                                     storedSubscription=f"complimentary:{sub['complimentary_grant_id']}",
                                     incomingSubscription=sub_id)
        return Outcome(CONFLICT, etype, org_id)

    stored_sub = sub["aeiv_subscription_id"]
    last_version = sub["last_event_version"]
    if stored_sub and stored_sub != sub_id:
        if _is_live(sub, now):
            await _mark(conn, event_id, CONFLICT, f"live subscription {stored_sub} != {sub_id}")
            log.error("billing_subscription_conflict", org_id=org_id, event_id=event_id,
                      stored=stored_sub, incoming=sub_id)
            await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, org_id,
                                         storedSubscription=stored_sub, incomingSubscription=sub_id)
            return Outcome(CONFLICT, etype, org_id)
        last_version = 0  # the stored one ended: versions count per subscription
    elif version <= last_version:
        await _mark(conn, event_id, STALE, f"version {version} <= {last_version}")
        return Outcome(STALE, etype, org_id)

    if etype == "subscription.refunded":
        # Record only: a human decides what a refund means for access.
        await conn.execute(
            text("UPDATE organization_subscriptions SET last_event_id=:e, last_event_version=:v, updated_at=now() "
                 "WHERE org_id=:o AND aeiv_subscription_id = :s"), {"e": event_id, "v": version, "o": org_id, "s": sub_id})
        await _mark(conn, event_id, PROCESSED)
        log.error("billing_refund_recorded", org_id=org_id, event_id=event_id)  # alert the platform owner
        refund = data.get("refund") if isinstance(data.get("refund"), dict) else {}
        await notify.notify(conn, org_id, notify.REFUNDED, event_id, refundedMinor=refund.get("refunded_minor"),
                            currency=refund.get("currency"))
        await notify.notify_platform(conn, notify.PLATFORM_REFUND, event_id, org_id,
                                     refundedMinor=refund.get("refunded_minor"), currency=refund.get("currency"))
        return Outcome(PROCESSED, etype, org_id)

    status_val = "deleted" if etype == "subscription.deleted" else data.get("status")
    grants = False if etype == "subscription.deleted" else bool(data.get("grants_access"))
    qty = data.get("quantity")
    pay = data.get("payment") if isinstance(data.get("payment"), dict) else {}
    if sub["complimentary_grant_id"] is not None:
        # A real subscription takes over from a grant that has ended: the grant is
        # history, no longer the org's entitlement.
        await conn.execute(
            text("UPDATE complimentary_grants SET status='expired' WHERE id=:g AND status='active'"),
            {"g": str(sub["complimentary_grant_id"])})
    await conn.execute(
        text("""UPDATE organization_subscriptions SET complimentary_grant_id=NULL,
              aeiv_customer_id=:cus, aeiv_subscription_id=:sub, plan_type=:plan, aeiv_status=:st,
              grants_access=:g, member_limit=COALESCE(:qty, member_limit),
              current_period_start=:ps, current_period_end=:pe, next_billing_date=:nb,
              cancel_at_period_end=:cap, last_payment_reference=COALESCE(:pref, last_payment_reference),
              last_event_id=:eid, last_event_version=:ver, updated_at=now()
            WHERE org_id=:o"""),
        {"cus": data.get("aeiv_customer_id"), "sub": sub_id, "plan": data.get("plan_type"), "st": status_val,
         "g": grants, "qty": qty if isinstance(qty, int) and qty >= 0 else None,
         "ps": _dt(data.get("period_start")), "pe": _dt(data.get("period_end")),
         "nb": _dt(data.get("next_billing_date")), "cap": bool(data.get("cancel_at_period_end")),
         "pref": pay.get("reference"), "eid": event_id, "ver": version, "o": org_id})
    tr = await lifecycle.recompute(conn, org_id, now, trigger=etype or "event", event_id=event_id)
    await _event_notices(conn, org_id, etype, event_id, data, sub, pay)
    await _mark(conn, event_id, PROCESSED)
    return Outcome(PROCESSED, etype, org_id, tr)


async def process_pending(limit: int = 50, now: datetime | None = None) -> int:
    """Worker: retry rows stuck in received/failed whose back-off elapsed."""
    n = now or datetime.now(timezone.utc)
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        ids = [r[0] for r in (await conn.execute(
            text("SELECT event_id FROM billing_events WHERE processing_status IN ('received','failed') "
                 "AND (next_retry_at IS NULL OR next_retry_at <= :n) ORDER BY event_id LIMIT :l"),
            {"n": n, "l": limit})).all()]
    for eid in ids:
        out = await process_event(eid, n)
        if out.status == FAILED:
            await _backoff(eid, n)
    return len(ids)


async def _backoff(event_id: str, now: datetime) -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rc = (await conn.execute(text("SELECT retry_count FROM billing_events WHERE event_id=:i"),
                                 {"i": event_id})).scalar() or 1
        await conn.execute(
            text("UPDATE billing_events SET next_retry_at=:t WHERE event_id=:i AND processing_status='failed'"),
            {"t": now + timedelta(seconds=min(3600, 30 * 2 ** min(rc, 7))), "i": event_id})
        if rc >= 5:
            log.error("billing_event_stuck", event_id=event_id, retry_count=rc)


async def _event_notices(conn: AsyncConnection, org_id: str, etype: str, event_id: str,
                         data: dict, before, pay: dict) -> None:
    """Notices that belong to the EVENT (not to a clock-driven status change).
    Keyed by event id, so a retried or replayed event never sends twice."""
    facts = dict(periodEnd=_dt(data.get("period_end")), memberLimit=data.get("quantity"),
                 planType=data.get("plan_type"))
    if etype in ("subscription.activated", "subscription.renewed"):
        await notify.notify(conn, org_id, notify.PAYMENT_SUCCEEDED, event_id,
                            renewal=(etype == "subscription.renewed"), invoice=pay.get("invoice_number"), **facts)
    elif etype == "subscription.payment_failed":
        await notify.notify(conn, org_id, notify.PAYMENT_FAILED, event_id, aeivStatus=data.get("status"), **facts)
    elif etype == "subscription.reactivated":
        await notify.notify(conn, org_id, notify.REACTIVATED, event_id, **facts)
    if bool(data.get("cancel_at_period_end")) and not before["cancel_at_period_end"] \
            and etype in ("subscription.updated", "subscription.cancelled"):
        await notify.notify(conn, org_id, notify.CANCELLATION_SCHEDULED, event_id, **facts)
    # Seats lowered below current membership: owners must reconcile (nobody is removed).
    row = await entitlement.lock_row(conn, org_id)
    if row["over_limit"] and not before["over_limit"]:
        await notify.notify(conn, org_id, notify.OVER_LIMIT, event_id, memberLimit=row["member_limit"])
