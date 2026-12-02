"""BlissWork-owned donations: Razorpay USD orders, independent verification, settlement, refunds, reconciliation.

Principles (see docs/operations/BLISSWORK_DONATION_*.md):
  * billing-svc creates the Razorpay order from the amount IT recorded (integer cents, generated column
    `amount_minor`); the browser never supplies an amount, currency or status;
  * a donation changes state ONLY from what Razorpay itself reports for ITS order (`sync_donation`). The browser
    callback, an AEIV event and the reconciliation job are all just *triggers* for that one function, so the
    rules cannot drift between the paths and a forged or stale trigger cannot settle anything;
  * no network call is made while a row lock is held, except order creation (one row, serialised on purpose so a
    donation can never own two orders);
  * every status or refund change writes an audit row (support_donation_transitions).
"""
from __future__ import annotations

import asyncio
import re
import uuid
from dataclasses import dataclass
from datetime import datetime, timezone

import httpx
from fastapi import HTTPException
from sqlalchemy import text

from . import donation_contract, donation_state as ds, razorpay as rz
from .auth import Principal
from .config import settings
from .db import session
from .donation_metrics import ANOMALIES, ORDERS, REFUNDS, SIGNATURE_REJECTED, SYNCS
from .logging_setup import log

PROVIDER = "razorpay_usd"
CURRENCY = "USD"
DESCRIPTION = "Donation to BlissWork"
_PAY_RE = donation_contract.PAYMENT_RE
_ORDER_RE = donation_contract.ORDER_RE
_SIG_RE = re.compile(r"^[A-Za-z0-9]{16,256}$")


# ── errors ─────────────────────────────────────────────────────────────────────────────────────────────
class DonationAPIError(HTTPException):
    """HTTPException with a machine-readable `code` (see errors.py), so clients switch on a code, not a sentence."""

    def __init__(self, status_code: int, code: str, message: str, headers: dict | None = None) -> None:
        super().__init__(status_code=status_code, detail=message, headers=headers)
        self.code = code


class ProviderUnavailable(Exception):
    """Razorpay could not be asked (network, 5xx, 429, or credentials absent). Transient: keep the work queued."""


class ProviderRejected(Exception):
    """Razorpay answered 4xx: the id/amount is not acceptable. Retrying the same call will not help."""

    def __init__(self, status: int, body: str = "") -> None:
        super().__init__(f"razorpay {status}")
        self.status, self.body = status, body


async def _provider(call):
    try:
        return await call
    except rz.RazorpayDisabledError as exc:
        raise ProviderUnavailable("not_configured") from exc
    except httpx.HTTPError as exc:
        raise ProviderUnavailable(type(exc).__name__) from exc
    except rz.RazorpayApiError as exc:
        if exc.status_code >= 500 or exc.status_code in (408, 429):
            raise ProviderUnavailable(f"http_{exc.status_code}") from exc
        raise ProviderRejected(exc.status_code, exc.body) from exc


def _not_configured() -> DonationAPIError:
    return DonationAPIError(503, "DONATIONS_NOT_CONFIGURED", "donations are temporarily unavailable")


def require_checkout_enabled() -> None:
    enabled, _reason, _mode = settings.donations_checkout_state
    if not enabled:
        raise _not_configured()


# ── provider data -> views ─────────────────────────────────────────────────────────────────────────────
def _int(v, default: int = 0) -> int:
    if isinstance(v, bool):
        return default
    if isinstance(v, int):
        return v
    return default


def _payment_view(d: dict) -> ds.PaymentView | None:
    if not isinstance(d, dict) or not isinstance(d.get("id"), str) or not isinstance(d.get("status"), str):
        return None
    return ds.PaymentView(
        id=d["id"], status=d["status"], amount=_int(d.get("amount"), -1), currency=str(d.get("currency") or ""),
        order_id=d.get("order_id") if isinstance(d.get("order_id"), str) else None,
        method=d.get("method") if isinstance(d.get("method"), str) else None,
        error_code=d.get("error_code") if isinstance(d.get("error_code"), str) else None,
        error_description=d.get("error_description") if isinstance(d.get("error_description"), str) else None,
        amount_refunded=_int(d.get("amount_refunded")), created_at=_int(d.get("created_at")))


def _refund_view(d: dict, payment_id: str) -> ds.RefundView | None:
    if not isinstance(d, dict) or not isinstance(d.get("id"), str):
        return None
    notes = d.get("notes") if isinstance(d.get("notes"), dict) else {}  # Razorpay sends [] for "no notes"
    return ds.RefundView(id=d["id"], payment_id=str(d.get("payment_id") or payment_id), amount=_int(d.get("amount")),
                         status=str(d.get("status") or ""), notes=notes)


def _dispute_view(d: dict) -> ds.DisputeView | None:
    if not isinstance(d, dict) or not isinstance(d.get("id"), str) or not isinstance(d.get("payment_id"), str):
        return None
    ps = d.get("status") if isinstance(d.get("status"), str) else None
    amt = d.get("amount")
    return ds.DisputeView(
        id=d["id"], payment_id=d["payment_id"], status=ds.summarise_dispute_status(ps), provider_status=ps,
        amount=amt if isinstance(amt, int) and not isinstance(amt, bool) and amt > 0 else None,
        reason_code=str(d["reason_code"])[:64] if d.get("reason_code") else None,
        phase=str(d["phase"])[:32] if d.get("phase") else None)


async def fetch_order_view(order_id: str, *, want_refunds: bool) -> tuple[list[ds.PaymentView], list[ds.RefundView]]:
    items = await _provider(rz.list_order_payments(order_id, api_only=True))
    payments = [v for v in (_payment_view(i) for i in items) if v is not None and v.order_id in (None, order_id)]
    refunds: list[ds.RefundView] = []
    for p in payments:
        if p.status in ("captured", "refunded") and (want_refunds or p.amount_refunded > 0 or p.status == "refunded"):
            raw = await _provider(rz.list_payment_refunds(p.id))
            refunds += [r for r in (_refund_view(x, p.id) for x in raw) if r is not None]
    return payments, refunds


# ── reads ──────────────────────────────────────────────────────────────────────────────────────────────
async def _get(db, donation_id: str, *, lock: bool = False):
    return (await db.execute(
        text("SELECT * FROM support_donations WHERE id = :id" + (" FOR UPDATE" if lock else "")),
        {"id": donation_id})).first()


async def _owned(db, donation_id: str, principal: Principal, *, lock: bool = False):
    from .donation_queries import parse_donation_id
    return (await db.execute(
        text("SELECT * FROM support_donations WHERE id = :id AND user_id = :u AND org_id = :o"
             + (" FOR UPDATE" if lock else "")),
        {"id": parse_donation_id(donation_id), "u": principal.user_id, "o": principal.org_id})).first()


async def _transition(db, row, to_status: str, *, trigger: str, event_id: str | None = None, refunded: int | None = None,
                      payment_id: str | None = None, provider_status: str | None = None, actor: str | None = None,
                      note: str | None = None) -> None:
    await db.execute(
        text("INSERT INTO support_donation_transitions (donation_id, from_status, to_status, amount_refunded_minor, "
             "trigger, event_id, razorpay_payment_id, provider_status, actor_user_id, note) "
             "VALUES (:id, :f, :t, :r, :trg, :e, :p, :ps, CAST(:a AS uuid), :n)"),
        {"id": str(row.id), "f": row.status, "t": to_status,
         "r": int(row.amount_refunded_minor) if refunded is None else refunded, "trg": trigger, "e": event_id,
         "p": payment_id, "ps": provider_status, "a": actor, "n": note})


# ── checkout (order creation) ──────────────────────────────────────────────────────────────────────────
@dataclass(frozen=True)
class Checkout:
    donation_id: str
    order_id: str
    amount_minor: int
    status: str
    reused: bool


def checkout_payload(principal: Principal, co: Checkout) -> dict:
    """Only what Checkout needs. The key id is public by design; the key secret and the webhook secret never leave."""
    prefill = {"name": principal.username} if principal.username else {}
    return {"donationId": co.donation_id, "orderId": co.order_id, "keyId": settings.razorpay_key_id,
            "amountMinor": co.amount_minor, "currency": CURRENCY, "name": "BlissWork",
            "description": DESCRIPTION, "prefill": prefill, "status": co.status}


def _valid_created_order(order: object, row) -> str:
    """The order Razorpay returns must be exactly what we asked for; anything else is never used."""
    if (not isinstance(order, dict) or not isinstance(order.get("id"), str) or not _ORDER_RE.match(order["id"])
            or order.get("amount") != int(row.amount_minor) or order.get("currency") != CURRENCY
            or order.get("receipt") not in (None, donation_contract.receipt_for(str(row.id)))):
        ANOMALIES.labels("order_mismatch").inc()
        log.error("donation_anomaly", kind="order_mismatch", donation_id=str(row.id))
        raise DonationAPIError(502, "DONATION_ORDER_INVALID", "the payment provider returned an unexpected order")
    return order["id"]


async def create_checkout(donation_id: str, principal: Principal) -> Checkout:
    require_checkout_enabled()
    async with session() as db:
        row = await _owned(db, donation_id, principal, lock=True)  # serialises concurrent checkouts of ONE donation
        if row is None:
            raise DonationAPIError(404, "DONATION_NOT_FOUND", "donation not found")
        if row.payment_provider != PROVIDER:
            raise DonationAPIError(409, "DONATION_NOT_PAYABLE", "this donation cannot be paid")
        if row.status not in (ds.PENDING, ds.PROCESSING, ds.FAILED):
            raise DonationAPIError(409, "DONATION_NOT_PAYABLE", "this donation cannot be paid")
        if row.gateway_order_id:
            order_id, reused = row.gateway_order_id, True
        else:
            receipt = donation_contract.receipt_for(str(row.id))
            order = None
            try:
                order = await _provider(rz.create_order(
                    amount_paise=int(row.amount_minor), receipt=receipt, currency=CURRENCY, api_only=True,
                    notes=donation_contract.order_notes(str(row.id), str(row.org_id))))
                recovered = False
            except ProviderRejected as exc:
                if not rz.is_duplicate_receipt_error(rz.RazorpayApiError(exc.status, exc.body)):
                    ORDERS.labels("failed").inc()
                    log.error("donation_order_rejected", donation_id=str(row.id), status=exc.status)
                    raise DonationAPIError(502, "DONATION_ORDER_FAILED", "could not start the payment") from exc
                recovered = True
            except ProviderUnavailable as exc:
                # The outcome may be ambiguous (timeout after Razorpay created it): look for it by receipt.
                recovered = True
                try:
                    order = await _provider(rz.find_order_by_receipt(receipt, api_only=True))
                except (ProviderUnavailable, ProviderRejected):
                    order = None
                if order is None:
                    ORDERS.labels("failed").inc()
                    log.error("donation_order_unavailable", donation_id=str(row.id), reason=str(exc))
                    raise DonationAPIError(503, "DONATION_PROVIDER_UNAVAILABLE",
                                           "the payment provider is unavailable; try again shortly") from exc
            if recovered and order is None:
                try:
                    order = await _provider(rz.find_order_by_receipt(receipt, api_only=True))
                except (ProviderUnavailable, ProviderRejected) as exc:
                    raise DonationAPIError(503, "DONATION_PROVIDER_UNAVAILABLE",
                                           "the payment provider is unavailable; try again shortly") from exc
                if order is None:
                    raise DonationAPIError(502, "DONATION_ORDER_FAILED", "could not start the payment")
            order_id = _valid_created_order(order, row)
            reused = False
            ORDERS.labels("recovered" if recovered else "created").inc()
        new_status = ds.PROCESSING
        if row.status != new_status:
            await _transition(db, row, new_status, trigger="checkout", note="reused order" if reused else "order created")
        await db.execute(
            text("UPDATE support_donations SET gateway_order_id = COALESCE(gateway_order_id, :o), "
                 "order_created_at = COALESCE(order_created_at, now()), "
                 "provider_order_status = COALESCE(provider_order_status, 'created'), status = :s, "
                 "failure_code = NULL, failure_reason = NULL, updated_at = now() WHERE id = :id"),
            {"o": order_id, "s": new_status, "id": str(row.id)})
        await db.commit()
        if reused:
            ORDERS.labels("reused").inc()
    return Checkout(str(row.id), order_id, int(row.amount_minor), new_status, reused)


# ── the one place a donation changes state ────────────────────────────────────────────────────────────
async def _db_disputes(db, donation_id: str) -> list[ds.DisputeView]:
    rows = (await db.execute(text("SELECT * FROM support_donation_disputes WHERE donation_id = :d"),
                             {"d": donation_id})).all()
    return [ds.DisputeView(r.razorpay_dispute_id, r.razorpay_payment_id, r.status, r.provider_status,
                           int(r.amount_minor) if r.amount_minor else None, r.reason_code, r.phase) for r in rows]


async def upsert_dispute(db, donation_id: str, d: ds.DisputeView, *, event_id: str | None = None) -> None:
    await db.execute(
        text("INSERT INTO support_donation_disputes (donation_id, razorpay_dispute_id, razorpay_payment_id, status, "
             "provider_status, amount_minor, reason_code, phase, closed_at, last_event_id) "
             "VALUES (:d, :id, :p, :s, :ps, :a, :rc, :ph, CASE WHEN :s = 'open' THEN NULL ELSE now() END, :e) "
             "ON CONFLICT (razorpay_dispute_id) DO UPDATE SET status = EXCLUDED.status, "
             "provider_status = EXCLUDED.provider_status, amount_minor = COALESCE(EXCLUDED.amount_minor, "
             "support_donation_disputes.amount_minor), reason_code = COALESCE(EXCLUDED.reason_code, "
             "support_donation_disputes.reason_code), phase = EXCLUDED.phase, "
             "closed_at = CASE WHEN EXCLUDED.status = 'open' THEN NULL ELSE COALESCE(support_donation_disputes.closed_at, now()) END, "
             "last_event_id = COALESCE(EXCLUDED.last_event_id, support_donation_disputes.last_event_id), updated_at = now() "
             "WHERE support_donation_disputes.donation_id = EXCLUDED.donation_id"),
        {"d": donation_id, "id": d.id, "p": d.payment_id, "s": d.status, "ps": d.provider_status, "a": d.amount,
         "rc": d.reason_code, "ph": d.phase, "e": event_id})


_REFUND_STATUS = {"pending": "pending", "processed": "processed", "failed": "failed"}


async def _record_provider_refunds(db, row, refunds: list[ds.RefundView], payment_id: str) -> None:
    for r in refunds:
        if r.payment_id != payment_id:
            continue
        status = _REFUND_STATUS.get(r.status, "pending")
        got = (await db.execute(
            text("UPDATE support_donation_refunds SET status = :s, updated_at = now(), "
                 "processed_at = CASE WHEN :s = 'processed' THEN COALESCE(processed_at, now()) ELSE processed_at END "
                 "WHERE razorpay_refund_id = :rid AND donation_id = :d RETURNING id"),
            {"s": status, "rid": r.id, "d": str(row.id)})).first()
        if got:
            continue
        key = r.notes.get("blisswork_refund_key") if isinstance(r.notes, dict) else None
        if isinstance(key, str):
            matched = (await db.execute(
                text("UPDATE support_donation_refunds SET razorpay_refund_id = :rid, status = :s, updated_at = now(), "
                     "processed_at = CASE WHEN :s = 'processed' THEN now() ELSE NULL END "
                     "WHERE donation_id = :d AND idempotency_key = :k AND razorpay_refund_id IS NULL RETURNING id"),
                {"rid": r.id, "s": status, "d": str(row.id), "k": key})).first()
            if matched:
                continue
        # A refund nobody here requested (made in the Razorpay dashboard, or by AEIV): record it, never ignore it.
        await db.execute(
            text("INSERT INTO support_donation_refunds (donation_id, razorpay_refund_id, razorpay_payment_id, amount_minor, "
                 "status, source, processed_at) VALUES (:d, :rid, :p, :a, :s, 'provider', "
                 "CASE WHEN :s = 'processed' THEN now() END) ON CONFLICT (razorpay_refund_id) DO NOTHING"),
            {"d": str(row.id), "rid": r.id, "p": payment_id, "a": max(r.amount, 1), "s": status})


async def _apply(db, row, target: ds.Target, refunds: list[ds.RefundView], *, trigger: str, event_id: str | None,
                 actor: str | None, note: str | None = None) -> str:
    """Apply a derived target to a LOCKED row. Returns applied | unchanged | refused | anomaly."""
    sets: dict = {"provider_payment_status": target.provider_payment_status, "method": target.method}
    outcome = "unchanged"
    if target.anomaly:
        kind = target.anomaly.split(":")[0]
        ANOMALIES.labels(kind).inc()
        log.error("donation_anomaly", kind=kind, detail=target.anomaly, donation_id=str(row.id), trigger=trigger)
        outcome = "anomaly"

    new_status = target.status
    if new_status is None and row.status in ds.SETTLED and target.provider_payment_status is None and not target.anomaly:
        # The row says money was kept, the provider shows no payment on its own order: a person must look.
        target = ds.Target(None, anomaly="settled_without_provider_capture")
        ANOMALIES.labels("settled_without_provider_capture").inc()
        log.error("donation_anomaly", kind="settled_without_provider_capture", donation_id=str(row.id), trigger=trigger)
        outcome = "anomaly"

    refunded = max(int(row.amount_refunded_minor), target.refunded_minor)
    changed_status = False
    if new_status is not None and new_status != row.status:
        if ds.can_transition(row.status, new_status):
            changed_status = True
        else:
            outcome = outcome if outcome == "anomaly" else "refused"
            if row.status in ds.SETTLED and new_status in (ds.PROCESSING, ds.FAILED, ds.PENDING):
                ANOMALIES.labels("provider_regressed").inc()
                log.error("donation_anomaly", kind="provider_regressed", donation_id=str(row.id),
                          frm=row.status, to=new_status, trigger=trigger)
                outcome = "anomaly"
            else:
                log.info("donation_transition_refused", donation_id=str(row.id), frm=row.status, to=new_status, trigger=trigger)
            new_status = None

    updates = ["last_synced_at = now()", "updated_at = now()"]
    params: dict = {"id": str(row.id)}
    if target.provider_payment_status:
        updates.append("provider_payment_status = :pps"); params["pps"] = target.provider_payment_status
    if target.method:
        updates.append("payment_method = :pm"); params["pm"] = target.method
    if target.anomaly:
        updates.append("anomaly = :an"); params["an"] = target.anomaly[:200]
    if target.dispute_status is not None:
        updates.append("dispute_status = :ds"); params["ds"] = target.dispute_status

    if changed_status:
        assert new_status is not None
        updates.append("status = :st"); params["st"] = new_status
        if new_status in (ds.COMPLETED, ds.PARTIALLY_REFUNDED, ds.REFUNDED, ds.DISPUTED) and target.payment_id:
            updates += ["gateway_payment_id = COALESCE(gateway_payment_id, :gp)", "payment_reference = COALESCE(payment_reference, :gp)",
                        "provider_order_status = 'paid'", "completed_at = COALESCE(completed_at, now())",
                        "failure_code = NULL", "failure_reason = NULL"]
            params["gp"] = target.payment_id
        if new_status == ds.FAILED:
            updates += ["failure_code = :fc", "failure_reason = :fr"]
            params["fc"], params["fr"] = target.failure_code, target.failure_reason
        if new_status == ds.DISPUTED and row.status != ds.DISPUTED:
            updates.append("status_before_dispute = :sbd"); params["sbd"] = row.status
        updates.append("amount_refunded_minor = :rf"); params["rf"] = refunded
        outcome = "applied" if outcome != "anomaly" else "anomaly"
        await _transition(db, row, new_status, trigger=trigger, event_id=event_id, refunded=refunded,
                          payment_id=target.payment_id, provider_status=target.provider_payment_status, actor=actor, note=note)
    elif refunded != int(row.amount_refunded_minor):
        updates.append("amount_refunded_minor = :rf"); params["rf"] = refunded
        await _transition(db, row, row.status, trigger=trigger, event_id=event_id, refunded=refunded,
                          payment_id=target.payment_id, provider_status=target.provider_payment_status, actor=actor,
                          note="refund total changed")
        outcome = "applied" if outcome != "anomaly" else "anomaly"
    elif target.dispute_status is not None and target.dispute_status != row.dispute_status:
        outcome = "applied" if outcome != "anomaly" else "anomaly"
    if target.payment_id and refunds:
        await _record_provider_refunds(db, row, refunds, target.payment_id)
    await db.execute(text("UPDATE support_donations SET " + ", ".join(updates) + " WHERE id = :id"), params)
    return outcome


async def sync_donation(donation_id: str, *, trigger: str, event_id: str | None = None, actor: str | None = None,
                        note: str | None = None, extra_disputes: list[ds.DisputeView] | None = None) -> str:
    """Ask Razorpay what really happened to this donation's order and apply it. Returns the outcome word.
    Raises ProviderUnavailable when Razorpay cannot be asked: the caller keeps its work queued and retries."""
    async with session() as db:
        row = await _get(db, donation_id)
        db_disputes = await _db_disputes(db, donation_id) if row is not None else []
        unresolved = (await db.execute(
            text("SELECT 1 FROM support_donation_refunds WHERE donation_id = :d AND status IN ('requested', 'pending') LIMIT 1"),
            {"d": donation_id})).first() is not None if row is not None else False
    if row is None:
        SYNCS.labels(trigger, "not_found").inc()
        return "not_found"
    if row.payment_provider != PROVIDER or not row.gateway_order_id:
        SYNCS.labels(trigger, "not_applicable").inc()
        return "not_applicable"
    try:
        payments, refunds = await fetch_order_view(row.gateway_order_id, want_refunds=unresolved or row.status in (
            ds.PARTIALLY_REFUNDED, ds.REFUNDED, ds.DISPUTED))
        disputes = {d.id: d for d in db_disputes}
        for d in (extra_disputes or []):
            disputes[d.id] = d
        fresh_ids: set[str] = {d.id for d in (extra_disputes or [])}  # read from Razorpay during THIS sync
        for d in [d for d in disputes.values() if d.status == "open"][:3]:  # an open dispute may have been decided
            try:
                fresh = _dispute_view(await _provider(rz.get_dispute(d.id)))
                if fresh is not None and fresh.payment_id == d.payment_id:
                    disputes[d.id] = fresh
                    fresh_ids.add(d.id)
            except ProviderRejected:
                pass
    except ProviderUnavailable:
        SYNCS.labels(trigger, "provider_unavailable").inc()
        raise
    async with session() as db:
        locked = await _get(db, donation_id, lock=True)
        # The provider calls above ran without the lock, so a dispute event may have been applied meanwhile. Merge
        # what the database holds NOW: a dispute we never saw is added; one we did not just re-read from Razorpay
        # defers to the database copy. Otherwise a slow sync could move `disputed` back to `completed`.
        for d in await _db_disputes(db, donation_id):
            if d.id not in disputes or d.id not in fresh_ids:
                disputes[d.id] = d
        target = ds.derive_target(amount_minor=int(row.amount_minor), currency=row.currency, payments=payments,
                                  refunds=refunds, disputes=list(disputes.values()),
                                  current_refunded_minor=int(locked.amount_refunded_minor))
        for d in disputes.values():
            if d.payment_id == (target.payment_id or locked.gateway_payment_id):
                await upsert_dispute(db, donation_id, d, event_id=event_id)
        outcome = await _apply(db, locked, target, refunds, trigger=trigger, event_id=event_id, actor=actor, note=note)
        await db.commit()
    SYNCS.labels(trigger, outcome).inc()
    return outcome


async def touch_reconcile(donation_id: str, *, failed: bool) -> None:
    async with session() as db:
        await db.execute(
            text("UPDATE support_donations SET last_reconciled_at = now(), reconcile_attempts = "
                 "CASE WHEN :f THEN reconcile_attempts + 1 ELSE 0 END WHERE id = :id"), {"id": donation_id, "f": failed})
        await db.commit()


# ── donor-facing verification / refresh / cancel ───────────────────────────────────────────────────────
async def verify_checkout(donation_id: str, principal: Principal, *, order_id: str, payment_id: str, signature: str):
    """The browser says it paid. We check the signature with OUR order id, then ask Razorpay; only a captured
    payment of exactly our amount settles. If Razorpay cannot be asked the donation stays `processing`."""
    if not (_ORDER_RE.match(order_id or "") and _PAY_RE.match(payment_id or "") and _SIG_RE.match(signature or "")):
        raise DonationAPIError(400, "INVALID_PAYMENT_SIGNATURE", "payment could not be verified")
    async with session() as db:
        row = await _owned(db, donation_id, principal)
    if row is None:
        raise DonationAPIError(404, "DONATION_NOT_FOUND", "donation not found")
    if row.payment_provider != PROVIDER or not row.gateway_order_id:
        raise DonationAPIError(409, "DONATION_NOT_PAYABLE", "this donation has no payment in progress")
    if order_id != row.gateway_order_id or not rz.verify_checkout_signature(
            order_id=row.gateway_order_id, payment_id=payment_id, signature=signature):
        SIGNATURE_REJECTED.inc()
        log.warning("donation_checkout_signature_rejected", donation_id=str(row.id))
        raise DonationAPIError(400, "INVALID_PAYMENT_SIGNATURE", "payment could not be verified")
    try:
        await sync_donation(str(row.id), trigger="verify", actor=principal.user_id)
    except ProviderUnavailable:
        log.warning("donation_verify_deferred", donation_id=str(row.id))  # reconciliation / the AEIV event will finish it
    async with session() as db:
        return await _owned(db, donation_id, principal)


async def refresh(donation_id: str, principal: Principal, *, trigger: str = "refresh"):
    async with session() as db:
        row = await _owned(db, donation_id, principal)
    if row is None:
        raise DonationAPIError(404, "DONATION_NOT_FOUND", "donation not found")
    if row.payment_provider == PROVIDER and row.gateway_order_id and row.status in (
            ds.PROCESSING, ds.FAILED, ds.CANCELLED, ds.PENDING, ds.COMPLETED, ds.PARTIALLY_REFUNDED, ds.DISPUTED):
        age = (datetime.now(timezone.utc) - row.last_synced_at).total_seconds() if row.last_synced_at else 1e9
        if age >= 2:  # a polling client must not turn into a Razorpay request storm
            try:
                await sync_donation(str(row.id), trigger=trigger, actor=principal.user_id)
            except ProviderUnavailable:
                pass
    async with session() as db:
        return await _owned(db, donation_id, principal)


async def cancel(donation_id: str, principal: Principal):
    """The donor dismissed Checkout. Cancelled only if Razorpay holds no payment for the order; a captured or
    authorised payment wins (it is settled / processing instead)."""
    async with session() as db:
        row = await _owned(db, donation_id, principal)
    if row is None:
        raise DonationAPIError(404, "DONATION_NOT_FOUND", "donation not found")
    if row.payment_provider != PROVIDER or row.status not in (ds.PENDING, ds.PROCESSING, ds.FAILED):
        return row
    if row.gateway_order_id:
        age = (datetime.now(timezone.utc) - row.last_synced_at).total_seconds() if row.last_synced_at else 1e9
        if age < 2:
            return row  # just re-read from Razorpay: a cancel loop must not drain the API quota shared with AEIV
        try:
            await sync_donation(str(row.id), trigger="cancel", actor=principal.user_id)
        except ProviderUnavailable:
            return row  # cannot prove nothing was paid: leave it for reconciliation
    async with session() as db:
        locked = await _owned(db, donation_id, principal, lock=True)
        if locked.status in (ds.PENDING, ds.PROCESSING, ds.FAILED) and ds.can_transition(locked.status, ds.CANCELLED) \
                and locked.provider_payment_status not in ("authorized", "captured", "refunded"):
            await _transition(db, locked, ds.CANCELLED, trigger="cancel", actor=principal.user_id, note="donor dismissed checkout")
            await db.execute(text("UPDATE support_donations SET status = 'cancelled', updated_at = now() WHERE id = :id"),
                             {"id": str(locked.id)})
            await db.commit()
        else:
            await db.rollback()
    async with session() as db:
        return await _owned(db, donation_id, principal)


# ── refunds (operator) ─────────────────────────────────────────────────────────────────────────────────
async def refund_donation(donation_id: str, *, amount_minor: int | None, reason: str, idempotency_key: str, actor: str) -> dict:
    """Ask Razorpay to refund a settled donation. The request is recorded first; the donation's refunded amount
    only grows when Razorpay reports the refund `processed` (sync_donation), never because we asked."""
    if not (1 <= len(idempotency_key) <= 100):
        raise DonationAPIError(400, "BAD_REQUEST", "idempotencyKey must be 1-100 characters")
    async with session() as db:
        row = await _get(db, donation_id, lock=True)
        if row is None or row.payment_provider != PROVIDER:
            raise DonationAPIError(404, "DONATION_NOT_FOUND", "donation not found")
        existing = (await db.execute(
            text("SELECT * FROM support_donation_refunds WHERE donation_id = :d AND idempotency_key = :k"),
            {"d": donation_id, "k": idempotency_key})).first()
        if existing is not None:
            return {"refundId": existing.razorpay_refund_id, "status": existing.status, "amountMinor": int(existing.amount_minor),
                    "duplicate": True}
        if row.status not in (ds.COMPLETED, ds.PARTIALLY_REFUNDED) or not row.gateway_payment_id:
            raise DonationAPIError(409, "DONATION_NOT_REFUNDABLE", "only a settled, undisputed donation can be refunded")
        committed = (await db.execute(
            text("SELECT COALESCE(sum(amount_minor), 0) FROM support_donation_refunds WHERE donation_id = :d "
                 "AND status IN ('requested', 'pending')"), {"d": donation_id})).scalar() or 0
        remaining = int(row.amount_minor) - int(row.amount_refunded_minor) - int(committed)
        amount = remaining if amount_minor is None else amount_minor
        if amount < 1 or amount > remaining:
            raise DonationAPIError(422, "REFUND_AMOUNT_INVALID", f"refund must be between 1 and {max(remaining, 0)} cents")
        rid = (await db.execute(
            text("INSERT INTO support_donation_refunds (donation_id, razorpay_payment_id, amount_minor, status, source, "
                 "idempotency_key, requested_by, reason) VALUES (:d, :p, :a, 'requested', 'operator', :k, CAST(:u AS uuid), :r) RETURNING id"),
            {"d": donation_id, "p": row.gateway_payment_id, "a": amount, "k": idempotency_key, "u": actor,
             "r": (reason or "")[:500]})).scalar()
        await db.commit()
        payment_id = row.gateway_payment_id
    REFUNDS.labels("requested").inc()
    try:
        resp = await _provider(rz.create_refund(
            payment_id=payment_id, amount_minor=amount, receipt=f"rf_{uuid.UUID(donation_id).hex[:20]}_{rid}",
            notes={"blisswork_refund_key": idempotency_key, "donation_id": donation_id}))
    except ProviderRejected as exc:
        async with session() as db:
            await db.execute(text("UPDATE support_donation_refunds SET status = 'failed', updated_at = now() WHERE id = :i"), {"i": rid})
            await db.commit()
        REFUNDS.labels("failed").inc()
        log.error("donation_refund_rejected", donation_id=donation_id, status=exc.status)
        raise DonationAPIError(422, "REFUND_REJECTED", "the payment provider rejected the refund") from exc
    except ProviderUnavailable as exc:
        # Ambiguous: Razorpay may have accepted it. The row stays 'requested'; reconciliation matches it by its key.
        REFUNDS.labels("ambiguous").inc()
        raise DonationAPIError(503, "DONATION_PROVIDER_UNAVAILABLE",
                               "refund status unknown; it will be reconciled, do not retry with a new key") from exc
    rf_id = resp.get("id") if isinstance(resp, dict) and isinstance(resp.get("id"), str) else None
    rf_status = _REFUND_STATUS.get(str(resp.get("status")), "pending") if isinstance(resp, dict) else "pending"
    async with session() as db:
        await db.execute(
            text("UPDATE support_donation_refunds SET razorpay_refund_id = :r, status = :s, updated_at = now(), "
                 "processed_at = CASE WHEN :s = 'processed' THEN now() END WHERE id = :i"),
            {"r": rf_id, "s": rf_status, "i": rid})
        await db.commit()
    REFUNDS.labels(rf_status).inc()
    try:
        await sync_donation(donation_id, trigger="refund", actor=actor, note=f"refund {rf_status}")
    except ProviderUnavailable:
        pass
    return {"refundId": rf_id, "status": rf_status, "amountMinor": amount, "duplicate": False}


# ── receipts ───────────────────────────────────────────────────────────────────────────────────────────
def receipt_number(row) -> str:
    when = row.completed_at or row.created_at
    return f"BW-{when:%Y%m}-{str(row.id).replace('-', '')[:8].upper()}"


async def get_receipt(donation_id: str, principal: Principal) -> dict:
    async with session() as db:
        row = await _owned(db, donation_id, principal)
    if row is None:
        raise DonationAPIError(404, "DONATION_NOT_FOUND", "donation not found")
    if row.status not in (ds.COMPLETED, ds.PARTIALLY_REFUNDED, ds.REFUNDED, ds.DISPUTED) or not row.gateway_payment_id:
        raise DonationAPIError(409, "RECEIPT_NOT_AVAILABLE", "a receipt is available once the donation is confirmed")
    return {
        "receiptNumber": receipt_number(row), "donationId": str(row.id), "status": row.status,
        "amountMinor": int(row.amount_minor), "amountRefundedMinor": int(row.amount_refunded_minor), "currency": row.currency,
        "paidAt": row.completed_at.isoformat() if row.completed_at else None,
        "transactionReference": row.gateway_payment_id, "issuer": "BlissWork",
        "donor": {"name": principal.username or None, "email": None}, "organizationName": None,
    }


# ── reconciliation ─────────────────────────────────────────────────────────────────────────────────────
async def reconcile_donations(*, limit: int | None = None, dry_run: bool = False) -> dict:
    """Independent recovery, bounded and paced:
      1. donations abandoned before Checkout (no order, older than DONATION_ABANDON_HOURS) -> cancelled;
      2. unsettled donations WITH an order (processing/failed/cancelled/pending), oldest-checked first;
      3. recently settled donations, for refund/dispute drift (checked at most every 6 hours);
    each re-read from Razorpay by sync_donation, which is idempotent, so running beside live traffic is safe.
    Stops after repeated provider outages. Touches only provider = 'razorpay_usd': credit purchases and the
    two legacy pending rows are never selected."""
    batch = min(limit or settings.donation_reconcile_batch, settings.donation_reconcile_batch)
    stats = {"abandoned": 0, "checked": 0, "applied": 0, "anomalies": 0, "unavailable": 0, "failed": 0, "refunds_resolved": 0}
    async with session() as db:
        abandoned = (await db.execute(
            text("SELECT id FROM support_donations WHERE payment_provider = 'razorpay_usd' AND gateway_order_id IS NULL "
                 "AND status = 'pending' AND created_at <= now() - make_interval(hours => :h) ORDER BY created_at LIMIT :l"),
            {"h": settings.donation_abandon_hours, "l": batch})).all()
        due = (await db.execute(
            text("SELECT id FROM support_donations WHERE payment_provider = 'razorpay_usd' AND gateway_order_id IS NOT NULL "
                 "AND status IN ('processing', 'failed', 'cancelled', 'pending') "
                 "AND created_at <= now() - make_interval(mins => :m) AND created_at > now() - make_interval(days => :d) "
                 "AND (last_reconciled_at IS NULL OR last_reconciled_at <= now() - make_interval(mins => :m)) "
                 "ORDER BY last_reconciled_at NULLS FIRST, created_at LIMIT :l"),
            {"m": settings.donation_reconcile_min_age_minutes, "d": settings.donation_reconcile_max_age_days, "l": batch})).all()
        drift = (await db.execute(
            text("SELECT id FROM support_donations WHERE payment_provider = 'razorpay_usd' "
                 "AND (status IN ('completed', 'partially_refunded', 'disputed') AND completed_at > now() - interval '14 days' "
                 "AND (last_reconciled_at IS NULL OR last_reconciled_at <= now() - interval '6 hours') "
                 "OR EXISTS (SELECT 1 FROM support_donation_refunds r WHERE r.donation_id = support_donations.id "
                 "AND r.status IN ('requested', 'pending'))) "
                 "ORDER BY last_reconciled_at NULLS FIRST LIMIT :l"), {"l": max(batch // 2, 1)})).all()
    for r in abandoned:
        stats["abandoned"] += 1
        if dry_run:
            continue
        async with session() as db:
            locked = await _get(db, str(r.id), lock=True)
            if locked.status == ds.PENDING and not locked.gateway_order_id:
                await _transition(db, locked, ds.CANCELLED, trigger="reconcile", note="abandoned before checkout")
                await db.execute(text("UPDATE support_donations SET status = 'cancelled', updated_at = now() WHERE id = :i"),
                                 {"i": str(locked.id)})
            await db.commit()
    consecutive_unavailable = 0
    for r in [*due, *drift]:
        did = str(r.id)
        if consecutive_unavailable >= 3:
            break  # Razorpay is down: stop hammering it, the next run resumes (oldest-checked first)
        stats["checked"] += 1
        if dry_run:
            continue
        try:
            outcome = await sync_donation(did, trigger="reconcile", note="reconciliation")
            consecutive_unavailable = 0
            await touch_reconcile(did, failed=False)
            if outcome in ("applied",):
                stats["applied"] += 1
            elif outcome == "anomaly":
                stats["anomalies"] += 1
        except ProviderUnavailable:
            stats["unavailable"] += 1
            consecutive_unavailable += 1
            await touch_reconcile(did, failed=True)
        except Exception as exc:  # noqa: BLE001 - one donation never stops the batch
            stats["failed"] += 1
            log.error("donation_reconcile_failed", donation_id=did, error=type(exc).__name__)
            await touch_reconcile(did, failed=True)
        if settings.donation_reconcile_pause_ms:
            await asyncio.sleep(settings.donation_reconcile_pause_ms / 1000)
    try:
        stats["refunds_resolved"] = await resolve_ambiguous_refunds(dry_run=dry_run)
    except ProviderUnavailable:
        pass
    log.info("donation_reconcile_done", **stats)
    return stats


async def resolve_ambiguous_refunds(*, dry_run: bool = False) -> int:
    """A refund request whose outcome we never saw ('requested' for > 5 minutes) is matched to Razorpay's refund
    list by the key we put in its notes; if Razorpay has none it never happened, so it is marked failed."""
    resolved = 0
    async with session() as db:
        rows = (await db.execute(
            text("SELECT id, donation_id, razorpay_payment_id, idempotency_key FROM support_donation_refunds "
                 "WHERE status = 'requested' AND razorpay_refund_id IS NULL AND created_at <= now() - interval '5 minutes' "
                 "ORDER BY created_at LIMIT 20"))).all()
    for r in rows:
        if dry_run:
            continue
        raw = await _provider(rz.list_payment_refunds(r.razorpay_payment_id))
        views = [v for v in (_refund_view(x, r.razorpay_payment_id) for x in raw) if v is not None]
        match = next((v for v in views if v.notes.get("blisswork_refund_key") == r.idempotency_key), None)
        async with session() as db:
            if match is not None:
                await db.execute(
                    text("UPDATE support_donation_refunds SET razorpay_refund_id = :rid, status = :s, updated_at = now(), "
                         "processed_at = CASE WHEN :s = 'processed' THEN now() END WHERE id = :i AND razorpay_refund_id IS NULL"),
                    {"rid": match.id, "s": _REFUND_STATUS.get(match.status, "pending"), "i": r.id})
            else:
                await db.execute(text("UPDATE support_donation_refunds SET status = 'failed', updated_at = now() WHERE id = :i"), {"i": r.id})
            await db.commit()
        resolved += 1
    return resolved
