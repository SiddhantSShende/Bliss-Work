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
class Verdict:
    valid: bool
    reason: str = ""
    entitled: bool = False          # may create/extend access (see module docstring)
    evidence: Evidence | None = None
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


def check(etype: str, data: dict, *, stored_subscription_id: str | None, stored_verified: bool,
          stored_period_end: datetime | None, require_evidence: bool = True, max_seats: int = 10_000,
          reference_pattern: str = DEFAULT_REFERENCE_PATTERN, stored_period_start: datetime | None = None) -> Verdict:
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

    same = stored_subscription_id == sub_id
    verified_already = same and stored_verified
    have_evidence = ev is not None or not require_evidence  # the operator may opt out: AEIV_REQUIRE_PAYMENT_EVIDENCE
    base = dict(evidence=ev, quantity=qty, period_start=start, period_end=end, plan_type=plan, status=status,
                sku=sku, currency=cur if cur is not None else (ev.currency if ev else None),
                amount_minor=amt if amt is not None else (ev.amount_minor if ev else None))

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
