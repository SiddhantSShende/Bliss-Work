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
They are kept (never discarded) and marked for a person; see `_apply_other`. In particular BlissWork has no donation
feature: a `donation.*` event from AEIV is recorded and ignored, never applied, forwarded or acted on.
"""
from __future__ import annotations

import json
import uuid
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from ..config import settings
from ..db import engine
from ..logging_config import log
from .. import service
from . import entitlement, lifecycle, notify, snapshot_rules
from .state_machine import ENDED_AEIV, Status

RECEIVED, PROCESSED, STALE, CONFLICT, ORPHANED, FAILED = (
    "received", "processed", "stale", "conflict", "orphaned", "failed")
_TERMINAL = {PROCESSED, STALE, CONFLICT, ORPHANED}
_LAPSED = frozenset({Status.TRIAL_EXPIRED, Status.CANCELLED, Status.PAYMENT_PENDING, Status.PAST_DUE, Status.SUSPENDED,
                    Status.DELETION_PENDING})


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


async def _apply_other(event_id: str) -> Outcome:
    """A signed event that is not a subscription event.

    * a `donation.*` event (a flow BlissWork does not support) -> kept, status `stale`: it is never settled, updated or
      looked up, and nothing is sent anywhere;
    * anything else -> kept, `conflict` "unsupported event type": a person should see it, nothing is guessed.
    There is no network call on this path and no billing-svc involvement."""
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
    if etype.startswith("donation."):
        status, note = STALE, "ignored: BlissWork does not support donations; the AEIV donation event is recorded, never applied"
    else:
        status, note = CONFLICT, f"unsupported event type: {etype[:60]}"
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await _mark(conn, event_id, status, note)
    log.warning("billing_event_not_applicable", event_id=event_id, type=etype[:60], status=status)
    return Outcome(status, etype, detail="not_a_subscription_event")


# After BlissWork deletes an organisation it tells AEIV, and AEIV then sends `subscription.cancelled` and `subscription.deleted` for
# the subscriptions it held (AEIV handoff 3/5/7, test 11). Those are EXPECTED. Everything else about a deleted or unknown organisation
# (money arriving, an unknown id, an id that is not the one BlissWork recorded) stays loud.
_EXPECTED_AFTER_DELETION = frozenset({"subscription.cancelled", "subscription.deleted"})


async def _expected_after_deletion(conn: AsyncConnection, event_id: str, org_id: str, sub_id, version, etype: str) -> Outcome | None:
    """If this authenticated event is the AEIV-side echo of an organisation BlissWork already deleted, record it quietly (audit row =
    the inbox row) and return the Outcome; otherwise None and the caller treats it as the orphan / conflict it is.
    Requires ALL of: an allowed event type; a deleted organisation (`orgs.deleted_at`); whose RECORDED AEIV subscription id is exactly
    the event's; a valid version. A newer version advances the recorded version (ordering/idempotency); an old one is `stale`."""
    if etype not in _EXPECTED_AFTER_DELETION or not isinstance(sub_id, str) or not sub_id \
            or not isinstance(version, int) or isinstance(version, bool) or version < 1:
        return None
    ok = (await conn.execute(
        text("SELECT 1 FROM orgs o JOIN organization_subscriptions s ON s.org_id = o.id "
             "WHERE o.id=:o AND o.deleted_at IS NOT NULL AND s.aeiv_subscription_id=:s"), {"o": org_id, "s": sub_id})).first()
    if ok is None:
        return None
    await conn.execute(text("UPDATE billing_events SET org_id=:o WHERE event_id=:e"), {"o": org_id, "e": event_id})
    moved = await conn.execute(
        text("UPDATE organization_subscriptions SET last_event_id=:e, last_event_version=:v WHERE org_id=:o AND aeiv_subscription_id=:s "
             "AND last_event_version < :v"), {"e": event_id, "v": version, "o": org_id, "s": sub_id})
    if moved.rowcount == 0:
        await _mark(conn, event_id, STALE, f"version {version} not above the recorded one (organization already deleted by BlissWork)")
        return Outcome(STALE, etype, org_id, detail="post_deletion_stale")
    await _mark(conn, event_id, PROCESSED, "expected after BlissWork deleted the organization: recorded, nothing applied")
    log.info("billing_event_post_deletion_expected", event_id=event_id, org_id=org_id, type=etype, subscription=sub_id[:64])
    return Outcome(PROCESSED, etype, org_id, detail="expected_post_deletion")


async def _apply_deleted(conn: AsyncConnection, event_id: str, data: dict, now: datetime) -> Outcome:
    """`subscription.deleted`: AEIV reports that this subscription no longer exists on ITS side.

    Meaning (approved lifecycle; BLISSWORK_SUBSCRIPTION_LIFECYCLE_SPEC.md, section 6): BlissWork owns expiry, grace,
    suspension and organisation deletion, so this event only RECORDS the AEIV state: the subscription is terminal (no
    later snapshot of it can change or renew it) and AEIV no longer attests access. It does NOT cut the stored paid
    period, suspend anything, schedule or run an organisation deletion. Access follows the stored period and the normal
    expiry -> grace (2 days of access, then suspension) -> deletion clock. The contract does not say whether a deletion
    can mean an IMMEDIATE termination (refund, fraud); BlissWork does not infer that (ambiguity register A-2).

    The payload is ONLY {aeiv_subscription_id, version} (contract 5.9): it has no organization_ref, and nothing from the
    request is trusted to name an organisation. The organisation is the one whose STORED row holds this id:
      * exactly one row  -> that organisation; applied only if the version is newer than the stored one;
      * no row           -> `orphaned` (durable, alerted, re-queued automatically if the subscription is attached later);
      * several rows     -> `conflict` + platform alert: no organisation is guessed.
    The matching rows are locked in the same statement (FOR UPDATE, org_id order). No network I/O in this transaction."""
    etype = "subscription.deleted"
    verdict = snapshot_rules.check(etype, data, stored_subscription_id=None, stored_verified=False,
                                   stored_period_end=None, require_evidence=settings.aeiv_require_payment_evidence,
                                   max_seats=settings.aeiv_max_seats)
    if not verdict.valid:  # identity (subscription id, version) is all this event has: without it nothing is applied
        await _mark(conn, event_id, CONFLICT, f"invalid snapshot: {verdict.reason}"[:300])
        log.error("billing_event_invalid_snapshot", event_id=event_id, reason=verdict.reason[:120])
        await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id,
                                     storedSubscription=None, incomingSubscription=str(data.get("aeiv_subscription_id"))[:200],
                                     reason=verdict.reason[:200])
        return Outcome(CONFLICT, etype, detail="invalid_snapshot")
    sub_id, version = data["aeiv_subscription_id"], data["version"]

    holders = [str(r[0]) for r in (await conn.execute(
        text("SELECT org_id FROM organization_subscriptions WHERE aeiv_subscription_id=:s ORDER BY org_id FOR UPDATE"),
        {"s": sub_id})).all()]
    if len(holders) > 1:
        await _mark(conn, event_id, CONFLICT, f"integrity: {len(holders)} organizations hold subscription {sub_id}"[:300])
        log.error("billing_deletion_ambiguous", event_id=event_id, subscription=sub_id[:64], organizations=len(holders))
        await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, storedSubscription=f"orgs:{len(holders)}",
                                     incomingSubscription=sub_id[:200], reason="deletion matches several organizations")
        return Outcome(CONFLICT, etype, detail="ambiguous_subscription")
    live = bool(holders) and (await conn.execute(
        text("SELECT 1 FROM orgs WHERE id=:o AND deleted_at IS NULL"), {"o": holders[0]})).first()
    if holders and not live:
        expected = await _expected_after_deletion(conn, event_id, holders[0], sub_id, version, etype)
        if expected is not None:
            return expected
    if not live:
        why = "no organization holds this subscription" if not holders else "organization no longer exists"
        await _mark(conn, event_id, ORPHANED, why)
        log.error("billing_event_orphaned", event_id=event_id, ref=sub_id[:64], reason=why)
        await notify.notify_platform(conn, notify.PLATFORM_ORPHAN, event_id, reference=sub_id[:64], eventType=etype)
        return Outcome(ORPHANED, etype, detail="no_subscription_mapping")

    org_id = holders[0]
    await service.set_org_guc(conn, org_id)
    sub = await entitlement.lock_row(conn, org_id, now)
    # Tie the event to the organisation the STORED mapping named (never to anything the request claimed).
    await conn.execute(text("UPDATE billing_events SET org_id=:o WHERE event_id=:e"), {"o": org_id, "e": event_id})
    if _complimentary_live(sub, now):
        await _mark(conn, event_id, CONFLICT, f"complimentary grant {sub['complimentary_grant_id']} is live")
        log.error("billing_event_blocked_by_complimentary", org_id=org_id, event_id=event_id, incoming=sub_id)
        await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, org_id,
                                     storedSubscription=f"complimentary:{sub['complimentary_grant_id']}", incomingSubscription=sub_id)
        return Outcome(CONFLICT, etype, org_id)
    last_version = sub["last_event_version"]
    if version <= last_version:
        await _mark(conn, event_id, STALE, f"version {version} <= {last_version}")
        return Outcome(STALE, etype, org_id)
    if sub["aeiv_status"] == "deleted":  # a second, newer notice of the same deletion: nothing destructive repeats
        await conn.execute(
            text("UPDATE organization_subscriptions SET last_event_id=:e, last_event_version=:v, updated_at=now() WHERE org_id=:o"),
            {"e": event_id, "v": version, "o": org_id})
        await _mark(conn, event_id, PROCESSED, "already deleted")
        return Outcome(PROCESSED, etype, org_id, detail="already_deleted")

    # Record AEIV's state only. The stored period (current_period_end) is deliberately NOT touched, and nothing here
    # can create or extend access: BlissWork's own clock decides when the paid period ends.
    await conn.execute(
        text("UPDATE organization_subscriptions SET aeiv_status='deleted', grants_access=false, next_billing_date=NULL, "
             "last_event_id=:e, last_event_version=:v, updated_at=now() "
             "WHERE org_id=:o AND aeiv_subscription_id=:s"),
        {"e": event_id, "v": version, "o": org_id, "s": sub_id})
    tr = await lifecycle.recompute(conn, org_id, now, trigger=etype, event_id=event_id)
    await _mark(conn, event_id, PROCESSED)
    log.warning("billing_subscription_deleted", org_id=org_id, event_id=event_id, subscription=sub_id[:64],
                old=tr.old, new=tr.new)
    return Outcome(PROCESSED, etype, org_id, tr)


async def _requeue_orphaned_deletions(conn: AsyncConnection, sub_id: str, applied_version: int) -> int:
    """A deletion that arrived BEFORE the event that attaches its subscription (out-of-order delivery) was recorded
    `orphaned`. Once the subscription is attached, put any such NEWER deletion back in the inbox: the worker applies
    it (recording the deletion) instead of leaving the subscription un-terminated. Same transaction as the attaching event."""
    r = await conn.execute(
        text("UPDATE billing_events SET processing_status='received', error=NULL, next_retry_at=NULL, processed_at=NULL "
             "WHERE aeiv_subscription_id=:s AND event_type='subscription.deleted' AND processing_status='orphaned' "
             "AND version > :v"), {"s": sub_id, "v": applied_version})
    if r.rowcount:
        log.warning("billing_orphaned_deletion_requeued", subscription=sub_id[:64], count=r.rowcount)
    return r.rowcount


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

    if etype == "subscription.deleted":
        # The contract's deletion payload is ONLY {aeiv_subscription_id, version} (contract 5.9): it has no
        # organization_ref, so the organisation can only come from BlissWork's own stored mapping.
        return await _apply_deleted(conn, event_id, data, now)

    org_id = _uuid_or_none(data.get("organization_ref"))
    exists = org_id and (await conn.execute(
        text("SELECT 1 FROM orgs WHERE id=:o AND deleted_at IS NULL"), {"o": org_id})).first()
    if not exists:
        if org_id:
            expected = await _expected_after_deletion(conn, event_id, org_id, data.get("aeiv_subscription_id"), data.get("version"), etype)
            if expected is not None:
                return expected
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
    verified_stored = bool(stored_sub) and sub["payment_verified_subscription_id"] == stored_sub

    verdict: snapshot_rules.Verdict | None = None
    if etype != "subscription.refunded":
        # Authentic is not the same as valid or paid for: see snapshot_rules. Nothing below runs for a snapshot that
        # is inconsistent (a person looks at it) or not entitled (recorded, changes nothing).
        verdict = snapshot_rules.check(
            etype, data, stored_subscription_id=stored_sub, stored_verified=verified_stored,
            stored_period_end=sub["current_period_end"], stored_period_start=sub["current_period_start"],
            require_evidence=settings.aeiv_require_payment_evidence,
            max_seats=settings.aeiv_max_seats, reference_pattern=settings.aeiv_payment_reference_pattern)
        if not verdict.valid:
            await _mark(conn, event_id, CONFLICT, f"invalid snapshot: {verdict.reason}"[:300])
            log.error("billing_event_invalid_snapshot", org_id=org_id, event_id=event_id, reason=verdict.reason[:120])
            await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, org_id,
                                         storedSubscription=stored_sub, incomingSubscription=sub_id, reason=verdict.reason[:200])
            return Outcome(CONFLICT, etype, org_id, detail="invalid_snapshot")
        if not (verdict.entitled or (stored_sub == sub_id and verified_stored)):
            await _mark(conn, event_id, PROCESSED, (verdict.reason or "not applied: subscription is not verified as paid")[:300])
            log.warning("billing_event_not_entitled", org_id=org_id, event_id=event_id, status=verdict.status, reason=verdict.reason[:120])
            return Outcome(PROCESSED, etype, org_id, detail="not_entitled")

    other = (await conn.execute(
        text("SELECT org_id FROM organization_subscriptions WHERE aeiv_subscription_id=:s AND org_id<>:o LIMIT 1"),
        {"s": sub_id, "o": org_id})).first()
    if other is not None:  # one AEIV subscription pays for ONE organisation; a second claim is never applied
        await _mark(conn, event_id, CONFLICT, "subscription is already attached to another organization")
        log.error("billing_subscription_other_org", org_id=org_id, event_id=event_id, incoming=sub_id)
        await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, org_id,
                                     storedSubscription=f"org:{other[0]}", incomingSubscription=sub_id)
        return Outcome(CONFLICT, etype, org_id, detail="other_org")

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

    if stored_sub == sub_id and sub["aeiv_status"] == "deleted" and etype != "subscription.refunded" \
            and not (verdict is not None and verdict.status == "deleted"):
        # Deleted is terminal (contract 5.9): a later snapshot of the same subscription never brings it back.
        await _mark(conn, event_id, CONFLICT, f"subscription {sub_id} was deleted; it cannot be changed or reactivated")
        log.error("billing_event_for_deleted_subscription", org_id=org_id, event_id=event_id, subscription=sub_id[:64])
        await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, org_id,
                                     storedSubscription=f"{stored_sub}:deleted", incomingSubscription=sub_id)
        return Outcome(CONFLICT, etype, org_id, detail="deleted_is_terminal")

    if verdict is not None and verified_stored and stored_sub == sub_id:
        extends = verdict.period_end is not None and sub["current_period_end"] is not None \
            and verdict.period_end > sub["current_period_end"]
        more_seats = verdict.quantity is not None and verdict.quantity > sub["member_limit"] and verdict.status != "deleted"
        if extends or more_seats:
            # Time and seats are added only against a NEW payment (contract 5.2). A reference already on this
            # subscription's ledger paid for something already granted: replaying it must not buy more.
            used = verdict.evidence is not None and (await conn.execute(
                text("SELECT 1 FROM subscription_payments WHERE aeiv_subscription_id=:s AND payment_reference=:r"),
                {"s": sub_id, "r": verdict.evidence.reference})).first() is not None
            why = None
            if extends and used:
                why = "period extended with a payment reference that was already used"
            elif more_seats and (verdict.evidence is None or used):
                why = (f"seats raised {sub['member_limit']} -> {verdict.quantity} without new payment evidence"
                       if verdict.evidence is None else "seats raised with a payment reference that was already used")
            if why:
                await _mark(conn, event_id, CONFLICT, why)
                log.error("billing_unpaid_entitlement_change", org_id=org_id, event_id=event_id, subscription=sub_id[:64], reason=why[:80])
                await notify.notify_platform(conn, notify.PLATFORM_CONFLICT, event_id, org_id, storedSubscription=sub_id,
                                             incomingSubscription=sub_id, reason=why[:200])
                return Outcome(CONFLICT, etype, org_id, detail="unpaid_entitlement_change")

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

    assert verdict is not None
    before_status = entitlement._resolution(sub, now).status  # what the clock said BEFORE this payment
    deleted = verdict.status == "deleted"  # a full snapshot reporting the subscription deleted (4.3): recorded like a deletion event, terminal
    status_val = verdict.status
    grants = False if deleted else bool(data.get("grants_access"))
    pay = data.get("payment") if isinstance(data.get("payment"), dict) else {}
    if sub["complimentary_grant_id"] is not None:
        # A real, PAID subscription takes over from a grant that has ended: the grant is history, no longer the
        # org's entitlement.
        await conn.execute(
            text("UPDATE complimentary_grants SET status='expired' WHERE id=:g AND status='active'"),
            {"g": str(sub["complimentary_grant_id"])})
    verified_sub = sub_id if (verified_stored and stored_sub == sub_id) or (verdict.entitled and not deleted) else None
    await conn.execute(
        text("""UPDATE organization_subscriptions SET complimentary_grant_id=NULL,
              aeiv_customer_id=:cus, aeiv_subscription_id=:sub, plan_type=COALESCE(:plan, plan_type), aeiv_status=:st,
              grants_access=:g, member_limit=COALESCE(:qty, member_limit),
              current_period_start=COALESCE(:ps, current_period_start),
              current_period_end=COALESCE(:pe, current_period_end),
              next_billing_date=:nb, cancel_at_period_end=:cap,
              last_payment_reference=COALESCE(:pref, last_payment_reference),
              payment_verified_subscription_id=:ver,
              last_event_id=:eid, last_event_version=:ver_n, updated_at=now()
            WHERE org_id=:o"""),
        {"cus": data.get("aeiv_customer_id"), "sub": sub_id, "plan": verdict.plan_type, "st": status_val,
         "g": grants, "qty": verdict.quantity, "ps": verdict.period_start, "pe": verdict.period_end,
         "nb": _dt(data.get("next_billing_date")), "cap": bool(data.get("cancel_at_period_end")),
         "pref": verdict.evidence.reference if verdict.evidence else None, "ver": verified_sub,
         "eid": event_id, "ver_n": version, "o": org_id})
    if verdict.evidence and verdict.entitled and not deleted:
        # The verified payment, once per (subscription, reference): a replay or a second pull records nothing new.
        await conn.execute(
            text("INSERT INTO subscription_payments (org_id, aeiv_subscription_id, payment_reference, event_id, event_type, "
                 "plan_type, quantity, currency, amount_minor, invoice_number, period_start, period_end) "
                 "VALUES (:o, :s, :r, :e, :t, :plan, :q, :cur, :amt, :inv, :ps, :pe) "
                 "ON CONFLICT (aeiv_subscription_id, payment_reference) DO NOTHING"),
            {"o": org_id, "s": sub_id, "r": verdict.evidence.reference, "e": event_id, "t": etype[:100],
             "plan": verdict.plan_type, "q": verdict.quantity, "cur": verdict.currency, "amt": verdict.amount_minor,
             "inv": verdict.evidence.invoice_number, "ps": verdict.period_start, "pe": verdict.period_end})
    tr = await lifecycle.recompute(conn, org_id, now, trigger=etype or "event", event_id=event_id)
    if before_status in _LAPSED and Status(tr.new) in (Status.ACTIVE, Status.RENEWAL_DUE) and verdict.entitled:
        # A verified payment brought an organisation back from expiry / grace / suspension: same organisation, access
        # restored, any pending deletion cancelled by `recompute`. Recorded as its own audit row.
        await conn.execute(
            text("INSERT INTO subscription_transitions (org_id, from_status, to_status, trigger, event_id) "
                 "VALUES (:o, :f, :t, 'payment_recovery', :e)"), {"o": org_id, "f": before_status.value, "t": tr.new, "e": event_id})
        log.warning("billing_payment_recovery", org_id=org_id, event_id=event_id, was=before_status.value, now=tr.new)
    await _event_notices(conn, org_id, etype, event_id, data, sub, pay)
    await _requeue_orphaned_deletions(conn, sub_id, version)  # a deletion that overtook this event is applied next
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
