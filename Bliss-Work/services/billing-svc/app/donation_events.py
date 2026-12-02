"""AEIV -> auth-svc -> billing-svc: applying a forwarded, ALREADY-SIGNATURE-VERIFIED event to a donation.

An event is a HINT, never evidence. The only thing it can do is name Razorpay ids; each id is resolved to one of
OUR donations (by order id / payment id / refund id / dispute id / donation id -- never by amount or by trusting a
"status" the event carries) and then `donation_service.sync_donation` asks Razorpay what really happened to that
donation's order. So:
  * an event claiming "captured" for an order Razorpay shows unpaid changes nothing;
  * an event for an order that is not ours (a credit purchase, another product) is `ignored` and kept;
  * a duplicate / replayed delivery is a no-op (support_donation_provider_events.event_id is the key);
  * if Razorpay cannot be asked, the event stays `retry` and the caller gets a 503 so auth-svc keeps it queued;
    a background sweep (reprocess_open_events) is the second safety net. Nothing is ever discarded.

Event names are NOT interpreted (AEIV's real names are not verifiable from this repo): see donation_contract.py.
"""
from __future__ import annotations

import json
from dataclasses import dataclass, field

from sqlalchemy import text

from . import donation_contract, donation_state as ds, razorpay as rz
from .db import session
from .donation_metrics import PROVIDER_EVENTS
from .donation_service import (
    PROVIDER, ProviderRejected, ProviderUnavailable, _dispute_view, _provider, sync_donation,
)
from .logging_setup import log

MAX_PROVIDER_LOOKUPS = 6      # per event: bounds Razorpay calls a (signed but hostile/buggy) event can cause
PARK_AFTER_ATTEMPTS = 25      # unexpected (non-provider) failures only; provider outages never park an event
REPROCESS_AFTER_MINUTES = 2
REPROCESS_BATCH = 20


@dataclass
class Resolution:
    donations: dict[str, list[ds.DisputeView]] = field(default_factory=dict)  # donation id -> disputes the event named
    order_id: str | None = None
    payment_id: str | None = None
    foreign: int = 0  # ids that resolved to something that is not one of our donations


async def _ids(db, sql: str, values: list[str], cast: str = "text[]") -> list[tuple]:
    """Run `sql` (which names the array parameter `:v`) for a non-empty list of ids; an empty list costs no query."""
    if not values:
        return []
    return (await db.execute(text(sql.replace(":v", f"CAST(:v AS {cast})")), {"v": values})).all()


async def _lookup_order_donation(db, order_id: str) -> str | None:
    row = (await db.execute(
        text("SELECT id FROM support_donations WHERE payment_provider = :p AND gateway_order_id = :o"),
        {"p": PROVIDER, "o": order_id})).first()
    return str(row.id) if row else None


async def resolve(hints: donation_contract.Hints) -> Resolution:
    """Hints -> our donations. Raises ProviderUnavailable if an unknown id needs Razorpay and Razorpay is down."""
    res = Resolution()
    lookups = 0

    def add(donation_id: str, dispute: ds.DisputeView | None = None) -> None:
        bucket = res.donations.setdefault(donation_id, [])
        if dispute is not None:
            bucket.append(dispute)

    async with session() as db:
        for r in await _ids(db, "SELECT id FROM support_donations WHERE payment_provider = 'razorpay_usd' "
                                 "AND gateway_order_id IS NOT NULL AND id = ANY(:v)", hints.donations, "uuid[]"):
            add(str(r.id))
        known_orders: set[str] = set()
        for r in await _ids(db, "SELECT id, gateway_order_id FROM support_donations WHERE payment_provider = 'razorpay_usd' "
                                 "AND gateway_order_id = ANY(:v)", hints.orders):
            add(str(r.id)); known_orders.add(r.gateway_order_id); res.order_id = res.order_id or r.gateway_order_id
        known_pays: set[str] = set()
        for r in await _ids(db, "SELECT id, gateway_payment_id FROM support_donations WHERE payment_provider = 'razorpay_usd' "
                                 "AND gateway_payment_id = ANY(:v)", hints.payments):
            add(str(r.id)); known_pays.add(r.gateway_payment_id); res.payment_id = res.payment_id or r.gateway_payment_id
        known_refunds: set[str] = set()
        for r in await _ids(db, "SELECT donation_id, razorpay_refund_id FROM support_donation_refunds WHERE razorpay_refund_id = ANY(:v)",
                            hints.refunds):
            add(str(r.donation_id)); known_refunds.add(r.razorpay_refund_id)
        known_disputes: set[str] = set()
        for r in await _ids(db, "SELECT donation_id, razorpay_dispute_id FROM support_donation_disputes WHERE razorpay_dispute_id = ANY(:v)",
                            hints.disputes):
            add(str(r.donation_id)); known_disputes.add(r.razorpay_dispute_id)

    async def payment_order(pid: str) -> str | None:
        nonlocal lookups
        lookups += 1
        try:
            pay = await _provider(rz.get_payment(pid, api_only=True))
        except ProviderRejected:
            return None
        oid = pay.get("order_id") if isinstance(pay, dict) else None
        return oid if isinstance(oid, str) and donation_contract.ORDER_RE.match(oid) else None

    async def attach_by_order(oid: str | None, dispute: ds.DisputeView | None = None) -> bool:
        if not oid:
            return False
        async with session() as db:
            did = await _lookup_order_donation(db, oid)
        if did:
            add(did, dispute)
            res.order_id = res.order_id or oid
            return True
        return False

    # Ids we have not seen yet: ask Razorpay which order they belong to, then see whether that order is ours.
    for pid in [p for p in hints.payments if p not in known_pays][:MAX_PROVIDER_LOOKUPS]:
        if lookups >= MAX_PROVIDER_LOOKUPS:
            break
        if await attach_by_order(await payment_order(pid)):
            res.payment_id = res.payment_id or pid
        else:
            res.foreign += 1
    for rid in [r for r in hints.refunds if r not in known_refunds]:
        if lookups >= MAX_PROVIDER_LOOKUPS:
            break
        lookups += 1
        try:
            rf = await _provider(rz.get_refund(rid))
        except ProviderRejected:
            res.foreign += 1
            continue
        pid = rf.get("payment_id") if isinstance(rf, dict) else None
        if not (isinstance(pid, str) and lookups < MAX_PROVIDER_LOOKUPS and await attach_by_order(await payment_order(pid))):
            res.foreign += 1
    for did_ in [d for d in hints.disputes if d not in known_disputes]:
        if lookups >= MAX_PROVIDER_LOOKUPS:
            break
        lookups += 1
        try:
            raw = await _provider(rz.get_dispute(did_))
        except ProviderRejected:
            res.foreign += 1
            continue
        view = _dispute_view(raw)
        if view is None or lookups >= MAX_PROVIDER_LOOKUPS or not await attach_by_order(await payment_order(view.payment_id), view):
            res.foreign += 1
    # An order id that is not ours is simply someone else's (a credit purchase, another product).
    res.foreign += len([o for o in hints.orders if o not in known_orders])
    return res


async def _record(event_id: str, event_type: str, hints: donation_contract.Hints) -> tuple[bool, str]:
    """Store the event BEFORE doing anything. Returns (is_new, existing_status)."""
    async with session() as db:
        got = (await db.execute(
            text("INSERT INTO support_donation_provider_events (event_id, event_type, status, hints) "
                 "VALUES (:e, :t, 'received', CAST(:h AS jsonb)) ON CONFLICT (event_id) DO NOTHING RETURNING status"),
            {"e": event_id, "t": event_type[:120], "h": json.dumps(hints.as_json())})).first()
        if got is not None:
            await db.commit()
            return True, "received"
        row = (await db.execute(text("SELECT status FROM support_donation_provider_events WHERE event_id = :e"),
                                {"e": event_id})).first()
        await db.commit()
        return False, row.status if row else "received"


async def _finish(event_id: str, status: str, *, donation_id: str | None, res: Resolution | None, outcome: str | None,
                  error: str | None = None) -> None:
    async with session() as db:
        await db.execute(
            text("UPDATE support_donation_provider_events SET status = :s, donation_id = CAST(:d AS uuid), "
                 "razorpay_order_id = COALESCE(:o, razorpay_order_id), razorpay_payment_id = COALESCE(:p, razorpay_payment_id), "
                 "outcome = :out, last_error = :err, attempts = attempts + 1, "
                 "processed_at = CASE WHEN :s IN ('processed', 'ignored', 'failed') THEN now() ELSE processed_at END "
                 "WHERE event_id = :e"),
            {"s": status, "d": donation_id, "o": res.order_id if res else None, "p": res.payment_id if res else None,
             "out": outcome, "err": error, "e": event_id})
        await db.commit()


async def _attempts(event_id: str) -> int:
    async with session() as db:
        row = (await db.execute(text("SELECT attempts FROM support_donation_provider_events WHERE event_id = :e"),
                                {"e": event_id})).first()
    return int(row.attempts) if row else 0


async def apply_hints(event_id: str, event_type: str, hints: donation_contract.Hints) -> dict:
    """Resolve + verify + apply one stored event. Returns the answer for auth-svc; raises ProviderUnavailable
    (-> HTTP 503, event stays queued) when Razorpay cannot be asked."""
    try:
        res = await resolve(hints)
        outcomes: list[str] = []
        for donation_id, disputes in res.donations.items():
            outcomes.append(await sync_donation(donation_id, trigger="event", event_id=event_id,
                                                note=f"event {event_type[:60]}", extra_disputes=disputes or None))
    except ProviderUnavailable as exc:
        await _finish(event_id, "retry", donation_id=None, res=None, outcome=None, error=f"provider_unavailable:{exc}"[:200])
        PROVIDER_EVENTS.labels("retry").inc()
        raise
    except Exception as exc:  # noqa: BLE001 - keep the event; never lose it to our own bug
        n = await _attempts(event_id) + 1
        parked = n >= PARK_AFTER_ATTEMPTS
        await _finish(event_id, "failed" if parked else "retry", donation_id=None, res=None, outcome=None,
                      error=type(exc).__name__)
        PROVIDER_EVENTS.labels("failed" if parked else "retry").inc()
        log.error("donation_event_failed", event_id=event_id, error=type(exc).__name__, attempts=n, parked=parked)
        if parked:
            return {"outcome": "failed"}
        raise ProviderUnavailable("internal_error") from exc

    first = next(iter(res.donations), None)
    if not res.donations:
        await _finish(event_id, "ignored", donation_id=None, res=res,
                      outcome="not_a_donation" if res.foreign or not hints.empty() else "no_hints")
        PROVIDER_EVENTS.labels("ignored").inc()
        return {"outcome": "ignored"}
    outcome = ",".join(sorted(set(outcomes)))
    await _finish(event_id, "processed", donation_id=first, res=res, outcome=outcome)
    PROVIDER_EVENTS.labels("processed").inc()
    return {"outcome": "processed", "donationId": first, "results": outcomes}


async def process_event(event_id: str, event_type: str, data: object) -> dict:
    """Entry point for POST /internal/v1/billing/donations/events."""
    hints = donation_contract.harvest_hints(data)
    is_new, existing = await _record(event_id, event_type, hints)
    if not is_new and existing in ("processed", "ignored", "failed"):
        PROVIDER_EVENTS.labels("duplicate").inc()
        return {"outcome": "duplicate"}
    return await apply_hints(event_id, event_type, hints)


async def reprocess_open_events(*, dry_run: bool = False) -> dict:
    """Second safety net: events stored here but never finished (auth-svc lost its copy, or Razorpay was down for
    longer than auth-svc retries). Re-applied from the stored hints; each goes through the same verification."""
    stats = {"found": 0, "processed": 0, "ignored": 0, "unavailable": 0}
    async with session() as db:
        rows = (await db.execute(
            text("SELECT event_id, event_type, hints FROM support_donation_provider_events WHERE status IN ('received', 'retry') "
                 "AND received_at <= now() - make_interval(mins => :m) ORDER BY received_at LIMIT :l"),
            {"m": REPROCESS_AFTER_MINUTES, "l": REPROCESS_BATCH})).all()
    for r in rows:
        stats["found"] += 1
        if dry_run:
            continue
        h = r.hints if isinstance(r.hints, dict) else json.loads(r.hints or "{}")
        hints = donation_contract.Hints(
            orders=list(h.get("orders", [])), payments=list(h.get("payments", [])), refunds=list(h.get("refunds", [])),
            disputes=list(h.get("disputes", [])), donations=list(h.get("donations", [])))
        try:
            out = await apply_hints(r.event_id, r.event_type, hints)
            stats["ignored" if out["outcome"] == "ignored" else "processed"] += 1
        except ProviderUnavailable:
            stats["unavailable"] += 1
            if stats["unavailable"] >= 3:
                break
    return stats
