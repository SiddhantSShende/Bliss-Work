"""In-repo AEIV simulator. Signs events and answers the pull API using the
Appendix A rules. Proves BlissWork's half only — an end-to-end run against the
real AEIV needs the shared secrets and AEIV's deployment."""
from __future__ import annotations

import hashlib
import json
import re
import time
from datetime import datetime, timedelta, timezone

import httpx

from app.billing import signing

EVENT_KID, EVENT_SECRET = "av1", "aeiv-test-secret-0123456789abcdef0123456789"
API_KID, API_SECRET = "bw1", "blisswork-test-secret-0123456789abcdef01234"
API_BASE = "https://aeivinternational.com/billing/api/integrations/blisswork"


def iso(d: datetime) -> str:
    return d.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")


class AeivSim:
    def __init__(self) -> None:
        self.n = 0
        self.log: list[dict] = []                 # every envelope AEIV "issued", in order
        self.subs: dict[str, dict] = {}           # organization_ref -> current snapshot
        self.deleted: list[str] = []
        self.donations: dict[str, dict] = {}      # donation_id -> current snapshot (the pull API's answer)
        self.donation_errors: dict[str, int] = {}  # donation_id -> forced HTTP status ("*" = every donation)
        self.pull_calls: list[str] = []
        # events feed behaviour a test can steer
        self.hidden: set[str] = set()              # issued but not yet COMMITTED: not served until `commit()` (late commit)
        self.feed_afters: list[str | None] = []    # the `after` of every feed request
        self.feed_forced: httpx.Response | None = None   # answer every feed request with this (errors, bad bodies)
        self.cursor_code = "unknown_cursor"        # the 400 `error` code for a cursor AEIV does not accept
        self.bad_signature_seen = 0

    # ── events ──────────────────────────────────────────────────────────────
    def snapshot(self, org_ref: str, *, sub="sub_A", version=1, status="active", grants=True, plan="monthly",
                 qty=10, start: datetime, end: datetime, cancel=False, cus="cus_A", **extra) -> dict:
        d = {"organization_ref": org_ref, "aeiv_customer_id": cus, "aeiv_subscription_id": sub, "status": status,
             "grants_access": grants, "plan_type": plan, "sku": "BLISS_SEAT_MONTHLY", "currency": "USD",
             "amount_minor": 3540, "quantity": qty, "period_start": iso(start), "period_end": iso(end),
             "next_billing_date": iso(end) if status == "active" and not cancel else None,
             "cancel_at_period_end": cancel, "version": version}
        d.update(extra)
        return d

    def event(self, etype: str, data: dict, record: bool = True) -> dict:
        self.n += 1
        env = {"id": f"evt_{self.n:026d}", "type": etype, "api_version": "1",
               "created_at": iso(datetime.now(timezone.utc)), "data": data}
        if record:
            self.log.append(env)
            if etype.startswith("donation.") and "donation_id" in data:
                self.donations[data["donation_id"]] = data  # a donation event is a whole snapshot, never a subscription
            elif "aeiv_subscription_id" in data:
                self.subs[data["organization_ref"]] = data
            # anything else (e.g. synthetic Razorpay-shaped events) is only logged: it is not a subscription
        return env

    def commit(self, *event_ids: str) -> None:
        """Make events visible in the feed (they were issued earlier, so they carry LOWER ids than ones already served)."""
        self.hidden.difference_update(event_ids)

    @staticmethod
    def sign(env: dict, *, secret=EVENT_SECRET, kid=EVENT_KID, t: int | None = None, body: str | None = None):
        raw = body if body is not None else json.dumps(env, separators=(",", ":"))
        t = int(time.time()) if t is None else t
        headers = {"Content-Type": "application/json", "X-AEIV-Event-Id": env["id"],
                   "X-AEIV-Event-Type": env["type"], "X-AEIV-Key-Id": kid,
                   "X-AEIV-Signature": signing.sign_event(secret, t, raw), "X-AEIV-Delivery-Attempt": "1"}
        return raw.encode(), headers

    # ── pull API (BlissWork -> AEIV) ────────────────────────────────────────
    def transport(self) -> httpx.MockTransport:
        def handler(req: httpx.Request) -> httpx.Response:
            path = req.url.raw_path.decode()
            msg_sig = req.headers.get("x-blisswork-signature", "")
            expected_ok = (req.headers.get("x-blisswork-key-id") == API_KID and
                           self._valid(req.method, path, req.content, msg_sig))
            if not expected_ok:
                self.bad_signature_seen += 1
                return httpx.Response(401, json={"error": "unauthorized"})
            self.pull_calls.append(f"{req.method} {path}")
            rel = path[len("/billing/api/integrations/blisswork"):]
            m = re.match(r"^/donations/([^/?]+)$", rel)
            if m and req.method == "GET":
                forced = self.donation_errors.get(m.group(1)) or self.donation_errors.get("*")
                if forced:
                    return httpx.Response(forced, json={"error": "forced"}, headers={"Retry-After": "1"} if forced == 429 else {})
                snap = self.donations.get(m.group(1))
                if not snap:
                    return httpx.Response(404, json={"error": "not_found", "message": "unknown"})
                return httpx.Response(200, json={"object": "donation", "as_of": iso(datetime.now(timezone.utc)), "donation": snap})
            m = re.match(r"^/subscriptions/([^/?]+)$", rel)
            if m and req.method == "GET":
                snap = self.subs.get(m.group(1))
                if not snap:
                    return httpx.Response(404, json={"error": "not_found", "message": "unknown"})
                return httpx.Response(200, json={"object": "subscription", "as_of": iso(datetime.now(timezone.utc)),
                                                 "subscription": snap})
            if rel.startswith("/events") and req.method == "GET":
                q = dict(req.url.params)
                after, limit = q.get("after"), int(q.get("limit", 50))
                self.feed_afters.append(after)
                if self.feed_forced is not None:
                    return self.feed_forced
                evs = [e for e in self.log if (not after or e["id"] > after) and e["id"] not in self.hidden
                       and (not q.get("organization_ref") or e["data"]["organization_ref"] == q["organization_ref"])]
                if after and not any(e["id"] == after for e in self.log):
                    return httpx.Response(400, json={"error": self.cursor_code, "message": "x"})
                page = evs[:limit]
                return httpx.Response(200, json={"events": page, "next_cursor": page[-1]["id"] if page else None,
                                                 "has_more": len(evs) > limit})
            m = re.match(r"^/organizations/([^/]+)/deleted$", rel)
            if m and req.method == "POST":
                self.deleted.append(m.group(1))
                return httpx.Response(200, json={"organization_ref": m.group(1), "cancelled": [], "announced_deleted": []})
            return httpx.Response(404, json={"error": "not_found"})
        return httpx.MockTransport(handler)

    @staticmethod
    def _valid(method: str, path: str, body: bytes, header: str) -> bool:
        parts = dict(p.split("=", 1) for p in header.split(",") if "=" in p)
        t = parts.get("t", "")
        if not t.isdigit() or abs(time.time() - int(t)) > 300:
            return False
        want = signing.sign_pull_request(API_SECRET, int(t), method, path, body)
        return want == f"t={t},v1={parts.get('v1', '')}"
