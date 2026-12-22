"""Validation of an AEIV subscription snapshot BEFORE it may touch BlissWork's subscription record.

A snapshot reaches BlissWork in a signed webhook event or a signed pull answer, so its *origin* is authenticated.
That proves AEIV said it; it does not prove the words are consistent, paid for or sane. Nothing here trusts a single
field on its own -- in particular `grants_access` and `period_end` are never enough:

  * VALID      every field is the right type and shape, and the fields agree with each other (status vs
               grants_access, plan vs period length, SKU vs plan, seats within bounds). Otherwise the event is a
               `conflict` that nobody has applied: a person looks at it.
  * ENTITLED   a snapshot may CREATE or EXTEND access only if AEIV attests access (`grants_access` true), the status
               is one that means money was received (`active`; `cancelled` while the period it paid for runs), and
               it carries payment evidence (`payment.reference`). Without evidence the snapshot is recorded and
               changes nothing: pending, unpaid, failed and incomplete states can never grant access, whatever
               period they carry.
  * VERIFIED   once evidence for subscription S has been recorded, later snapshots of S may change its state
               (past_due, cancelled, seats ...) but can only move `period_end` FORWARD with fresh evidence.

Pure functions, no I/O. AEIV's statuses are not documented in this repository; the sets below are the ones its
behaviour is known to use (see tests/aeiv_sim.py) plus the usual payment-provider words for "not paid yet", and an
unknown status is refused rather than guessed.
"""
from __future__ import annotations

import calendar
import re
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

PLANS = ("monthly", "annual")
SKU_PLAN = {"BLISS_SEAT_MONTHLY": "monthly", "BLISS_SEAT_ANNUAL": "annual"}  # AEIV's public price list for BlissWork

PAID_STATUSES = frozenset({"active"})
FAILING_STATUSES = frozenset({"past_due", "halted"})          # a verified subscription whose renewal payment failed
ENDED_STATUSES = frozenset({"cancelled", "expired", "deleted"})
UNPAID_STATUSES = frozenset({
    "pending", "created", "incomplete", "incomplete_expired", "unpaid", "authenticated", "payment_pending",
    "payment_failed", "failed", "awaiting_payment", "initiated", "draft",
})
KNOWN_STATUSES = PAID_STATUSES | FAILING_STATUSES | ENDED_STATUSES | UNPAID_STATUSES
# A first verification needs one of these: money received, or paid-for time still running after a cancellation.
FIRST_VERIFICATION_STATUSES = frozenset({"active", "cancelled"})

# Period length per interval (days, inclusive). Generous: AEIV may prorate or align to a billing date.
PERIOD_DAYS = {"monthly": (25, 35), "annual": (350, 380)}
# BlissWork CALCULATES the expiry (start + one calendar month / year); AEIV's period_end must agree with it to within this.
EXPIRY_TOLERANCE = timedelta(days=3)
MONTHS = {"monthly": 1, "annual": 12}
DEFAULT_REFERENCE_PATTERN = r"^pay_[A-Za-z0-9]{1,60}$"  # AEIV handoff 5: "pay_ + alphanumerics"; length is ours (Razorpay ids are 14)


def add_interval(start: datetime, plan: str) -> datetime:
    """The subscription expiry BlissWork stores: `start` plus one calendar month (monthly) or twelve (annual), clamped to the
    last day of a shorter month (31 Jan -> 28/29 Feb). UTC in, UTC out."""
    y, m = divmod(start.month - 1 + MONTHS[plan], 12)
    year, month = start.year + y, m + 1
    return start.replace(year=year, month=month, day=min(start.day, calendar.monthrange(year, month)[1]))


@dataclass(frozen=True)
class Evidence:
    reference: str
    invoice_number: str | None = None
    amount_minor: int | None = None
    currency: str | None = None


@dataclass(frozen=True)
class ChangePaymentEvidence:
    """AEIV's evidence for an INCREMENTAL payment: additional seats bought on a running subscription (`change_payment` on a
    `subscription.updated` event). It adds capacity only; it never adds time, but it NAMES the billing period the purchase was made
    in, so a late or deferred emission cannot attach a later period to it. The canonical contract (docs/aeiv-seat-final-remediation.md,
    section 4); every field below is REQUIRED except `invoice_number`.

      reference            the NEW Razorpay payment id (same shape as `payment.reference`)
      status               `captured`: AEIV verified the payment with Razorpay as captured for this order's amount and currency
      amount_minor/currency  what was charged now for the extra seats (> 0; currency = the subscription's); NOT the recurring amount
      checkout_request_id  the hand-over `jti` of the request that created the purchase: ties the payment to BlissWork's request
      operation_id         AEIV's seat-purchase id (`chg_<ULID>`): its business idempotency key
      checkout_reference   AEIV's order for the payment (`ord_<ULID>`), the one its invoice and any refund refer to
      paid_at              when AEIV recorded the capture (audit only; not Razorpay's capture time)
      previous_quantity / additional_qty / new_quantity   previous + additional == new == snapshot.quantity
      period_start / period_end   the billing period the purchase was made in: must equal the snapshot's AND the stored period
    """
    reference: str
    amount_minor: int
    currency: str
    checkout_request_id: str
    operation_id: str
    checkout_reference: str
    paid_at: datetime
    previous_quantity: int
    additional_qty: int
    new_quantity: int
    period_start: datetime
    period_end: datetime
    invoice_number: str | None = None


@dataclass(frozen=True)
class Verdict:
    valid: bool
    reason: str = ""
    entitled: bool = False          # may create/extend access (see module docstring)
    evidence: Evidence | None = None
    change_payment: ChangePaymentEvidence | None = None
    quantity: int | None = None
    period_start: datetime | None = None
    period_end: datetime | None = None
    plan_type: str | None = None
    status: str | None = None
    sku: str | None = None
    currency: str | None = None
    amount_minor: int | None = None


def _bad(reason: str) -> Verdict:
    return Verdict(False, reason)


def parse_dt(v) -> datetime | None:
    if not isinstance(v, str) or not v:
        return None
    try:
        d = datetime.fromisoformat(v.replace("Z", "+00:00"))
    except ValueError:
        return None
    return d if d.tzinfo else d.replace(tzinfo=timezone.utc)


def _int(v) -> int | None:
    return v if isinstance(v, int) and not isinstance(v, bool) else None


def _evidence(pay: object, pattern: str = DEFAULT_REFERENCE_PATTERN) -> Evidence | None:
    """Payment evidence is a verified Razorpay payment id. A reference of any other shape (an AEIV order id, a
    checkout-session id, an invoice id, free text) is not evidence."""
    if not isinstance(pay, dict):
        return None
    ref = pay.get("reference")
    if not isinstance(ref, str) or not ref.strip() or len(ref) > 200 or not re.fullmatch(pattern, ref.strip()):
        return None
    inv = pay.get("invoice_number")
    cur = pay.get("currency")
    return Evidence(ref.strip(), inv if isinstance(inv, str) and inv else None, _int(pay.get("amount_minor")),
                    cur if isinstance(cur, str) and len(cur) == 3 and cur.isalpha() and cur.isupper() else None)


CAPTURED = "captured"                                   # the only change_payment.status that is evidence of money received
_REQUEST_ID = re.compile(r"^[0-9a-f]{32}$")             # a hand-over jti (uuid4 hex), echoed as checkout_request_id
_OPERATION_ID = re.compile(r"^chg_[0-9A-HJKMNP-TV-Z]{26}$")   # AEIV's seat purchase
_CHECKOUT_REF = re.compile(r"^ord_[0-9A-HJKMNP-TV-Z]{26}$")   # AEIV's order for it
_ISO_UTC = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,3})?Z$")  # contract Appendix C


def _change_payment_evidence(cp: object, pattern: str = DEFAULT_REFERENCE_PATTERN) -> tuple[ChangePaymentEvidence | None, str]:
    """(evidence, "") for a well-formed `change_payment`, else (None, why). Shape and arithmetic only: whether it matches the stored
    subscription and the checkout request is decided by `check` (pure parts) and the receiver (stored parts). There is no
    alias for another spelling of a field (`seats_added`, `requested_quantity`...): a missing canonical field is invalid."""
    if not isinstance(cp, dict):
        return None, "change_payment must be an object"
    ref = cp.get("reference")
    if not isinstance(ref, str) or not ref.strip() or len(ref) > 200 or not re.fullmatch(pattern, ref.strip()):
        return None, "change_payment.reference is not a Razorpay payment id"
    if cp.get("status") != CAPTURED:
        return None, f"change_payment.status is not {CAPTURED!r}: the payment is not verified as captured"
    amt = _int(cp.get("amount_minor"))
    if amt is None or amt <= 0:
        return None, "change_payment.amount_minor must be a positive integer"
    cur = cp.get("currency")
    if not isinstance(cur, str) or len(cur) != 3 or not cur.isalpha() or not cur.isupper() or not cur.isascii():
        return None, "change_payment.currency must be a 3-letter ISO code"
    rid = cp.get("checkout_request_id")
    if not isinstance(rid, str) or not _REQUEST_ID.match(rid):
        return None, "change_payment.checkout_request_id is missing or malformed"
    op = cp.get("operation_id")
    if not isinstance(op, str) or not _OPERATION_ID.match(op):
        return None, "change_payment.operation_id is missing or not a seat purchase id"
    co = cp.get("checkout_reference")
    if not isinstance(co, str) or not _CHECKOUT_REF.match(co):
        return None, "change_payment.checkout_reference is missing or not an AEIV order id"
    pa = cp.get("paid_at")
    paid_at = parse_dt(pa) if isinstance(pa, str) and _ISO_UTC.match(pa) else None
    if paid_at is None:
        return None, "change_payment.paid_at is missing or not an ISO UTC timestamp"
    prev, added, new = _int(cp.get("previous_quantity")), _int(cp.get("additional_qty")), _int(cp.get("new_quantity"))
    if prev is None or prev < 1:
        return None, "change_payment.previous_quantity must be a positive integer"
    if added is None or added < 1:
        return None, "change_payment.additional_qty must be a positive integer"
    if new is None or new < 2:
        return None, "change_payment.new_quantity must be an integer"
    if prev + added != new:
        return None, "change_payment: previous_quantity + additional_qty != new_quantity"
    ps_raw, pe_raw = cp.get("period_start"), cp.get("period_end")
    ps = parse_dt(ps_raw) if isinstance(ps_raw, str) and _ISO_UTC.match(ps_raw) else None
    pe = parse_dt(pe_raw) if isinstance(pe_raw, str) and _ISO_UTC.match(pe_raw) else None
    if ps is None or pe is None or pe <= ps:
        return None, "change_payment.period_start/period_end are missing, not ISO UTC timestamps, or not an increasing pair"
    inv = cp.get("invoice_number")
    if inv is not None and not isinstance(inv, str):
        return None, "change_payment.invoice_number must be a string or null"
    return ChangePaymentEvidence(ref.strip(), amt, cur, rid, op, co, paid_at, prev, added, new, ps, pe, inv or None), ""


def check(etype: str, data: dict, *, stored_subscription_id: str | None, stored_verified: bool,
          stored_period_end: datetime | None, require_evidence: bool = True, max_seats: int = 10_000,
          reference_pattern: str = DEFAULT_REFERENCE_PATTERN, stored_period_start: datetime | None = None,
          stored_plan_type: str | None = None, stored_next_billing_date: datetime | None = None) -> Verdict:
    """Classify one snapshot. `stored_verified` is True when payment evidence for `stored_subscription_id` is already on
    record in BlissWork. Never raises."""
    sub_id = data.get("aeiv_subscription_id")
    if not isinstance(sub_id, str) or not sub_id.strip() or len(sub_id) > 200:
        return _bad("aeiv_subscription_id missing or malformed")
    version = data.get("version")
    if _int(version) is None or version < 1:
        return _bad("version must be a positive integer")

    if etype == "subscription.deleted":  # only ever ends access; needs nothing but its identity
        return Verdict(True, "", entitled=False, status="deleted")

    status = data.get("status")
    status = status.strip().lower() if isinstance(status, str) else None
    if status not in KNOWN_STATUSES:
        return _bad(f"unknown status {str(data.get('status'))[:40]!r}")
    grants = data.get("grants_access")
    if not isinstance(grants, bool):
        return _bad("grants_access must be a boolean")
    if grants and status in UNPAID_STATUSES:
        return _bad(f"grants_access is true but status is {status!r}: contradictory, nothing applied")

    plan = data.get("plan_type")
    if plan not in PLANS:
        return _bad(f"plan_type {str(plan)[:20]!r} is not monthly or annual")
    sku = data.get("sku")
    if sku is not None:
        if not isinstance(sku, str) or SKU_PLAN.get(sku) != plan:
            return _bad(f"sku {str(sku)[:40]!r} does not match plan {plan}")

    qty = data.get("quantity")
    if _int(qty) is None or not 1 <= qty <= max_seats:
        return _bad(f"quantity must be an integer between 1 and {max_seats}")

    start, end = parse_dt(data.get("period_start")), parse_dt(data.get("period_end"))
    if start is None or end is None:
        return _bad("period_start and period_end must be ISO timestamps")
    lo, hi = PERIOD_DAYS[plan]
    span = end - start
    if not timedelta(days=lo) <= span <= timedelta(days=hi):
        return _bad(f"period of {span.days} days does not fit a {plan} plan ({lo}-{hi} days)")

    snapshot_end = end  # AEIV's own period_end, before BlissWork substitutes its calculation or the stored one below
    expiry = add_interval(start, plan)  # BlissWork's own calculation; the stored expiry is THIS, not AEIV's period_end
    if abs(end - expiry) > EXPIRY_TOLERANCE:
        return _bad(f"period_end {end.date()} disagrees with the {plan} expiry BlissWork calculates from period_start ({expiry.date()})")
    # The SAME period as the one already stored for this verified subscription (a seat/plan/cancel state change that adds
    # no time): keep the stored expiry, so rows written before BlissWork calculated its own expiry are not moved by it.
    same_period = stored_subscription_id == sub_id and stored_verified and stored_period_end is not None \
        and stored_period_start is not None and stored_period_start == start
    end = stored_period_end if same_period else expiry

    cur, amt = data.get("currency"), data.get("amount_minor")
    if cur is not None and not (isinstance(cur, str) and len(cur) == 3 and cur.isalpha() and cur.isupper()):
        return _bad("currency must be a 3-letter ISO code")
    if amt is not None and (_int(amt) is None or amt < 0):
        return _bad("amount_minor must be a non-negative integer")

    pay = data.get("payment")
    if pay is not None and not isinstance(pay, dict):
        return _bad("payment must be an object")
    ev = _evidence(pay, reference_pattern)
    if pay and ev is None:
        return _bad("payment.reference is not a Razorpay payment id")
    if ev and ev.currency and cur and ev.currency != cur:
        return _bad("payment currency differs from the subscription currency")
    if ev and ev.amount_minor is not None and amt is not None and ev.amount_minor != amt:
        return _bad("payment amount differs from the subscription amount")

    cp_ev = None
    if "change_payment" in data and data["change_payment"] is not None:
        cp_ev, why = _change_payment_evidence(data["change_payment"], reference_pattern)
        if cp_ev is None:
            return _bad(why)
        if etype != "subscription.updated":
            return _bad(f"change_payment is only valid on subscription.updated, not {etype}")
        if pay:
            return _bad("a snapshot carries payment or change_payment, never both")
        if cp_ev.new_quantity != qty:
            return _bad("change_payment.new_quantity differs from the snapshot quantity")
        if cur is None or cp_ev.currency != cur:
            return _bad("change_payment currency differs from the subscription currency")

    same = stored_subscription_id == sub_id
    verified_already = same and stored_verified
    have_evidence = ev is not None or not require_evidence  # the operator may opt out: AEIV_REQUIRE_PAYMENT_EVIDENCE
    base = dict(evidence=ev, change_payment=cp_ev, quantity=qty, period_start=start, period_end=end, plan_type=plan, status=status,
                sku=sku, currency=cur if cur is not None else (ev.currency if ev else None),
                amount_minor=amt if amt is not None else (ev.amount_minor if ev else None))

    if cp_ev is not None:
        # Extra seats on a RUNNING, verified, paid subscription; they add capacity and nothing else.
        if not verified_already:
            return _bad("change_payment on a subscription that has no verified payment on record")
        if not (grants and status in PAID_STATUSES):
            return _bad("change_payment on a snapshot that is not active and access-granting")
        if data.get("cancel_at_period_end") is True:
            # AEIV refuses to sell seats on a subscription set to end, and blocks a paid purchase if the flag appears afterwards;
            # an event that says otherwise is not a seat purchase BlissWork understands.
            return _bad("a seat purchase cannot be confirmed on a subscription that is set to end at the close of the period")
        if not same_period:
            return _bad("a seat purchase cannot move the paid period")
        if stored_plan_type is not None and plan != stored_plan_type:
            return _bad("a seat purchase cannot change the plan")
        nb = parse_dt(data.get("next_billing_date"))
        if stored_next_billing_date is not None and nb != stored_next_billing_date:
            return _bad("a seat purchase cannot move the renewal date")
        # Last on purpose: the specific refusals above (moved period / plan / renewal date) say more than this one. The purchase names the
        # period it was made in; it must be the period of the snapshot it rides on, which (same_period) is the paid period BlissWork stores.
        if cp_ev.period_start != start or cp_ev.period_end != snapshot_end:
            return _bad("change_payment names a different billing period from the snapshot it rides on")
        return Verdict(True, "", entitled=False, **base)

    if verified_already:
        # State may change freely (past_due, cancelled, seats ...); time may only be ADDED against fresh evidence.
        extends = stored_period_end is not None and end > stored_period_end
        fresh_paid = ev is not None and grants and status in PAID_STATUSES
        if extends and require_evidence and not fresh_paid:
            return _bad("period_end moved forward without payment evidence on an active, access-granting snapshot")
        return Verdict(True, "", entitled=fresh_paid, **base)

    # First verification of this subscription id.
    ok = grants and status in FIRST_VERIFICATION_STATUSES and have_evidence
    if not ok:
        why = ("grants_access is false" if not grants else
               f"status {status!r} does not mean money was received" if status not in FIRST_VERIFICATION_STATUSES else
               "no payment.reference")
        return Verdict(True, f"not entitled: {why}", entitled=False, **base)
    return Verdict(True, "", entitled=True, **base)
