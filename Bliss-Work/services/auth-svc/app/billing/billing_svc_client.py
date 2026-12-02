"""Internal client for billing-svc's donation endpoints (X-Internal-Token, service to service).

billing-svc owns donation records AND the Razorpay credentials/verification; auth-svc owns the AEIV event secrets
and the public AEIV webhook. The only thing that crosses is a stored, signature-verified AEIV event
(`forward_donation_event`), so billing-svc never holds an AEIV secret and no event is forwarded before it is stored.
(The AEIV-hosted-checkout calls -- get_donation, list_pending, apply_snapshot -- were retired with that flow.)

Failures are typed so callers can choose: `BillingSvcError.transient` means "try again later"
(unreachable, 5xx, 429, or an auth/config problem an operator must fix); the event inbox and
the sync job leave such work queued and never treat it as an answer.

Tests inject a fake transport with `set_transport`."""
from __future__ import annotations

import httpx

from ..config import settings

_TIMEOUT = httpx.Timeout(8.0, connect=3.0)
_transport: httpx.AsyncBaseTransport | None = None
_PREFIX = "/internal/v1/billing/donations"
FORWARD_OUTCOMES = frozenset({"processed", "ignored", "duplicate", "retry"})


class BillingSvcError(Exception):
    def __init__(self, status: int, code: str = "") -> None:
        super().__init__(f"billing_svc_{status}_{code}")
        self.status, self.code = status, code

    @property
    def transient(self) -> bool:
        return self.status >= 500 or self.status in (401, 403, 408, 429)


def set_transport(t: httpx.AsyncBaseTransport | None) -> None:
    global _transport
    _transport = t


def is_configured() -> bool:
    return bool(settings.billing_internal_base.strip() and settings.billing_internal_token)


async def _call(method: str, path: str, *, params: dict | None = None, body: dict | None = None) -> dict:
    if not is_configured():
        raise BillingSvcError(503, "not_configured")
    url = settings.billing_internal_base.rstrip("/") + _PREFIX + path
    try:
        async with httpx.AsyncClient(timeout=_TIMEOUT, transport=_transport, follow_redirects=False) as c:
            r = await c.request(method, url, params=params, json=body,
                                headers={"X-Internal-Token": settings.billing_internal_token})
    except httpx.HTTPError as exc:
        raise BillingSvcError(503, "unreachable") from exc
    if r.status_code >= 300:
        raise BillingSvcError(r.status_code)
    try:
        data = r.json()
    except ValueError as exc:
        raise BillingSvcError(502, "bad_response") from exc
    if not isinstance(data, dict):
        raise BillingSvcError(502, "bad_response")
    return data


async def forward_donation_event(*, event_id: str, event_type: str, data: dict) -> dict:
    """Hand a signed, stored AEIV event that names Razorpay donation ids to billing-svc.

    billing-svc treats it as a HINT: it records the event (deduplicated on `eventId`), asks Razorpay what really
    happened and applies that. auth-svc decides nothing. Answer: `{"outcome": "processed" | "ignored" |
    "duplicate" | "retry", "donationId"?: str}`.

    `processed`/`ignored`/`duplicate` finish the event; `retry` and every transient failure (unreachable, 5xx,
    429, 401/403/404/405 = deployment skew or configuration) keep it queued -- an event is never dropped here."""
    out = await _call("POST", "/events", body={"eventId": event_id, "eventType": event_type, "data": data})
    outcome = out.get("outcome")
    if outcome not in FORWARD_OUTCOMES:
        raise BillingSvcError(502, "bad_response")
    return out
