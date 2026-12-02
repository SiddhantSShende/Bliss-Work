"""Recognise a signed AEIV event that is about a BlissWork Razorpay donation, WITHOUT knowing AEIV's field names.

STATUS: AEIV's Razorpay-routing event contract (event names, field names, `razorpay-routing-vectors.json`) is not
available to this repository, so nothing here depends on it. What is relied on is only the SHAPE of Razorpay's own
identifiers (`order_…`, `pay_…`, `rfnd_…`, `disp_…`) and an explicit `donation_id` UUID, wherever they appear in the
event's `data`. An event carrying any of them is forwarded to billing-svc, which treats it as a HINT and asks Razorpay
what really happened; this module never decides a donation's state and the event's own claim of success is never used.

Mirrors services/billing-svc/app/donation_contract.py (`harvest_hints`); the two services must not import each other,
so the logic is copied and the two are pinned by tests on both sides. Bounded work: depth, node count and ids per kind
are capped, so an enormous or hostile payload costs a fixed amount.
"""
from __future__ import annotations

import re
import uuid
from dataclasses import dataclass, field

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
            elif key == "donation_id":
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
