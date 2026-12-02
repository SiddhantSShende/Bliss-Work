"""A stateful stand-in for Razorpay's HTTP API, used ONLY in tests (nothing here ever settles a donation).

It replaces the `app.razorpay` network functions the donation code calls. It holds orders, payments, refunds and
disputes the way Razorpay would report them, can be told to be unavailable, and signs Checkout callbacks with a
real HMAC. The code under test still has to do all the deciding: a test "pays" by changing what THIS object
reports, exactly as a real payment changes what Razorpay reports.
"""
from __future__ import annotations

import hashlib
import hmac
import itertools
import json

KEY_SECRET = "unit-key-secret"
_ids = itertools.count(1)


def _id(prefix: str) -> str:
    return f"{prefix}_{next(_ids):014d}Ab"


class FakeRazorpay:
    def __init__(self) -> None:
        self.orders: dict[str, dict] = {}
        self.payments: dict[str, dict] = {}
        self.refunds: dict[str, dict] = {}
        self.disputes: dict[str, dict] = {}
        self.calls: list[tuple] = []
        self.unavailable = False
        self.create_order_times_out_after_creating = False
        self.refund_times_out_after_creating = False
        self.refund_initial_status = "pending"

    # ---- test-side controls -------------------------------------------------------------------------
    def pay(self, order_id: str, *, status: str = "captured", amount: int | None = None, currency: str | None = None,
            method: str = "card", error: tuple[str, str] | None = None) -> str:
        o = self.orders[order_id]
        pid = _id("pay")
        self.payments[pid] = {
            "id": pid, "order_id": order_id, "status": status, "amount": o["amount"] if amount is None else amount,
            "currency": currency or o["currency"], "method": method, "amount_refunded": 0, "created_at": len(self.payments) + 1,
            "error_code": error[0] if error else None, "error_description": error[1] if error else None}
        if status == "captured":
            o["status"] = "paid"
        return pid

    def capture(self, pid: str) -> None:
        self.payments[pid]["status"] = "captured"
        self.orders[self.payments[pid]["order_id"]]["status"] = "paid"

    def process_refund(self, rid: str) -> None:
        r = self.refunds[rid]
        r["status"] = "processed"
        p = self.payments[r["payment_id"]]
        p["amount_refunded"] = sum(x["amount"] for x in self.refunds.values() if x["payment_id"] == p["id"] and x["status"] == "processed")
        if p["amount_refunded"] >= p["amount"]:
            p["status"] = "refunded"

    def dispute(self, pid: str, status: str = "open", amount: int | None = None) -> str:
        did = _id("disp")
        self.disputes[did] = {"id": did, "payment_id": pid, "status": status, "amount": amount or self.payments[pid]["amount"],
                              "reason_code": "fraud", "phase": "chargeback"}
        return did

    def sign(self, order_id: str, payment_id: str, secret: str = KEY_SECRET) -> str:
        return hmac.new(secret.encode(), f"{order_id}|{payment_id}".encode(), hashlib.sha256).hexdigest()

    def called(self, name: str) -> int:
        return sum(1 for c in self.calls if c[0] == name)

    # ---- the API the application calls ----------------------------------------------------------------
    def _guard(self, name: str, *a) -> None:
        from app import razorpay as rz

        self.calls.append((name, *a))
        if self.unavailable:
            raise rz.RazorpayApiError(503, "unavailable")

    async def create_order(self, *, amount_paise, receipt, notes=None, currency="INR", api_only=False):
        from app import razorpay as rz

        self._guard("create_order", amount_paise, currency, receipt)
        if any(o["receipt"] == receipt for o in self.orders.values()):
            raise rz.RazorpayApiError(400, json.dumps({"error": {"code": "BAD_REQUEST_ERROR", "field": "receipt",
                                                                 "description": "Order with this receipt already exists"}}))
        oid = _id("order")
        self.orders[oid] = {"id": oid, "amount": amount_paise, "currency": currency, "receipt": receipt,
                            "notes": notes or {}, "status": "created"}
        if self.create_order_times_out_after_creating:
            self.create_order_times_out_after_creating = False
            raise rz.RazorpayApiError(504, "gateway timeout")
        return dict(self.orders[oid])

    async def find_order_by_receipt(self, receipt, *, api_only=False):
        self._guard("find_order_by_receipt", receipt)
        return next((dict(o) for o in self.orders.values() if o["receipt"] == receipt), None)

    async def list_order_payments(self, order_id, *, api_only=False):
        self._guard("list_order_payments", order_id)
        return [dict(p) for p in self.payments.values() if p["order_id"] == order_id]

    async def get_payment(self, payment_id, *, api_only=False):
        from app import razorpay as rz

        self._guard("get_payment", payment_id)
        if payment_id not in self.payments:
            raise rz.RazorpayApiError(400, "no such payment")
        return dict(self.payments[payment_id])

    async def list_payment_refunds(self, payment_id, *, api_only=True):
        self._guard("list_payment_refunds", payment_id)
        return [dict(r) for r in self.refunds.values() if r["payment_id"] == payment_id]

    async def create_refund(self, *, payment_id, amount_minor, notes=None, receipt=None, api_only=True):
        from app import razorpay as rz

        self._guard("create_refund", payment_id, amount_minor)
        rid = _id("rfnd")
        self.refunds[rid] = {"id": rid, "payment_id": payment_id, "amount": amount_minor, "status": self.refund_initial_status,
                             "notes": notes or {}}
        if self.refund_times_out_after_creating:
            self.refund_times_out_after_creating = False
            raise rz.RazorpayApiError(504, "gateway timeout")
        return dict(self.refunds[rid])

    async def get_refund(self, refund_id, *, api_only=True):
        from app import razorpay as rz

        self._guard("get_refund", refund_id)
        if refund_id not in self.refunds:
            raise rz.RazorpayApiError(400, "no such refund")
        return dict(self.refunds[refund_id])

    async def get_dispute(self, dispute_id, *, api_only=True):
        from app import razorpay as rz

        self._guard("get_dispute", dispute_id)
        if dispute_id not in self.disputes:
            raise rz.RazorpayApiError(400, "no such dispute")
        return dict(self.disputes[dispute_id])


def install(monkeypatch) -> FakeRazorpay:
    from app import razorpay as rz
    from app.config import settings

    fake = FakeRazorpay()
    for name in ("create_order", "find_order_by_receipt", "list_order_payments", "get_payment", "list_payment_refunds",
                 "create_refund", "get_refund", "get_dispute"):
        monkeypatch.setattr(rz, name, getattr(fake, name))
    monkeypatch.setattr(settings, "razorpay_enabled", True)
    monkeypatch.setattr(settings, "razorpay_key_id", "rzp_test_unit")
    monkeypatch.setattr(settings, "razorpay_key_secret", KEY_SECRET)
    monkeypatch.setattr(settings, "razorpay_webhook_secret", "")  # AEIV's, never ours
    monkeypatch.setattr(settings, "donations_enabled", True)
    monkeypatch.setattr(settings, "donation_reconcile_pause_ms", 0)
    return fake
