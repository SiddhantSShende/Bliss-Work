"""The ONE place that knows how BlissWork talks to AEIV about Razorpay donations.

STATUS: the AEIV side of this contract (its Razorpay routing rules, event builder, signer, outbox payload and
`razorpay-routing-vectors.json`) was NOT available when this was written, so nothing below that concerns
AEIV's wire format is verified against it. What is verified: the Razorpay id shapes (Razorpay's own API),
and the signed-envelope scheme AEIV already uses for BlissWork (auth-svc `billing/signing.py`, `{id, type,
api_version, created_at, data}`). Everything else is deliberately designed so that being wrong is SAFE:

* `ORDER_NOTES`: the trusted, server-created metadata BlissWork puts on every donation order so AEIV can
  recognise it as BlissWork-originated. The KEYS/VALUES are UNVERIFIED against AEIV's router. If AEIV looks for
  different ones it simply will not forward the event -- the donation is then settled by the donor-side
  verify call or by reconciliation (both ask Razorpay directly), never lost and never falsely paid.
* `harvest_hints`: an AEIV event is only a HINT. Instead of trusting field NAMES we cannot verify, we collect
  every string in the payload that has a Razorpay id shape (order_/pay_/rfnd_/disp_), plus an explicit
  `donation_id` UUID, and then ask Razorpay what really happened. Event names are used for logging and
  metrics only, never to decide a state.
* tests/test_donation_contract_vectors.py runs this module against AEIV's real vectors file as soon as
  tests/fixtures/aeiv/razorpay-routing-vectors.json exists, and reports (skips loudly) until then.
"""
from __future__ import annotations

import re
import uuid
from dataclasses import dataclass, field

SOURCE = "blisswork"
PURPOSE = "donation"

# Razorpay notes: <= 15 keys, each value <= 256 chars. UNVERIFIED against AEIV (see module docstring).
NOTE_SOURCE = "source"
NOTE_PURPOSE = "purpose"
NOTE_DONATION_ID = "donation_id"
NOTE_ORGANIZATION = "organization_ref"


def order_notes(donation_id: str, org_id: str) -> dict[str, str]:
    """Server-created order metadata. Never built from browser input."""
    return {
        NOTE_SOURCE: SOURCE,
        NOTE_PURPOSE: PURPOSE,
        NOTE_DONATION_ID: str(donation_id),
        NOTE_ORGANIZATION: str(org_id),
    }


def receipt_for(donation_id: str) -> str:
    """Razorpay receipt (max 40 chars, unique per account): 'dn_' + 32 hex = 35. Derived from the donation id,
    so one donation can only ever own one receipt -> Razorpay itself refuses a second order for it."""
    return "dn_" + uuid.UUID(str(donation_id)).hex


# Razorpay id shapes: a prefix and a 6-40 char alphanumeric body.
ORDER_RE = re.compile(r"^order_[A-Za-z0-9]{6,40}$")
PAYMENT_RE = re.compile(r"^pay_[A-Za-z0-9]{6,40}$")
REFUND_RE = re.compile(r"^rfnd_[A-Za-z0-9]{6,40}$")
DISPUTE_RE = re.compile(r"^disp_[A-Za-z0-9]{6,40}$")

_MAX_DEPTH = 8
_MAX_NODES = 4000
_MAX_PER_KIND = 8
_MAX_STR = 128


@dataclass
class Hints:
    orders: list[str] = field(default_factory=list)
    payments: list[str] = field(default_factory=list)
    refunds: list[str] = field(default_factory=list)
    disputes: list[str] = field(default_factory=list)
    donations: list[str] = field(default_factory=list)

    def empty(self) -> bool:
        return not (self.orders or self.payments or self.refunds or self.disputes or self.donations)

    def as_json(self) -> dict:
        return {"orders": self.orders, "payments": self.payments, "refunds": self.refunds,
                "disputes": self.disputes, "donations": self.donations}

    def _add(self, bucket: list[str], value: str) -> None:
        if value not in bucket and len(bucket) < _MAX_PER_KIND:
            bucket.append(value)


def harvest_hints(data: object) -> Hints:
    """Bounded, iterative walk over a JSON value: depth, node count and ids per kind are all capped, so a
    hostile or enormous payload cannot cost more than a fixed amount of work."""
    hints = Hints()
    stack: list[tuple[object, int, str | None]] = [(data, 0, None)]
    seen = 0
    while stack and seen < _MAX_NODES:
        node, depth, key = stack.pop()
        seen += 1
        if isinstance(node, str):
            v = node.strip()
            if len(v) > _MAX_STR:
                continue
            if ORDER_RE.match(v):
                hints._add(hints.orders, v)
            elif PAYMENT_RE.match(v):
                hints._add(hints.payments, v)
            elif REFUND_RE.match(v):
                hints._add(hints.refunds, v)
            elif DISPUTE_RE.match(v):
                hints._add(hints.disputes, v)
            elif key == NOTE_DONATION_ID or key == "donation_id":
                try:
                    hints._add(hints.donations, str(uuid.UUID(v)))
                except ValueError:
                    pass
        elif depth < _MAX_DEPTH:
            if isinstance(node, dict):
                for k, v in node.items():
                    stack.append((v, depth + 1, k if isinstance(k, str) else None))
            elif isinstance(node, list):
                for v in node[:200]:
                    stack.append((v, depth + 1, key))
    return hints
