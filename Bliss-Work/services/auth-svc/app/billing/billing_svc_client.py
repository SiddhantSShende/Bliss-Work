"""Internal client for billing-svc's donation endpoints (X-Internal-Token, service to service).

billing-svc owns donation records; auth-svc owns the AEIV credentials, the public webhook and
the reconciliation job. Everything that crosses between them goes through here, so billing-svc
never holds an AEIV secret and no AEIV event is ever applied without being stored first.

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


async def get_donation(donation_id: str) -> dict | None:
    """billing-svc's own record of a donation, or None if it has none."""
    try:
        return await _call("GET", f"/{donation_id}")
    except BillingSvcError as exc:
        if exc.status == 404:
            return None
        raise


async def list_pending(*, min_age_minutes: int, max_age_days: int, limit: int) -> list[dict]:
    data = await _call("GET", "/pending", params={
        "min_age_minutes": min_age_minutes, "max_age_days": max_age_days, "limit": limit})
    items = data.get("donations")
    return [d for d in items if isinstance(d, dict) and d.get("id")] if isinstance(items, list) else []


async def apply_snapshot(*, trigger: str, data: dict, event_id: str | None = None, event_type: str | None = None) -> str:
    """Hand an AEIV donation snapshot to billing-svc, which applies it by version under the
    donation's row lock. Returns billing-svc's outcome word (applied, unchanged, stale,
    mismatch, orphaned, invalid)."""
    body: dict = {"trigger": trigger, "data": data}
    if event_id:
        body["eventId"] = event_id
    if event_type:
        body["eventType"] = event_type
    out = await _call("POST", "/apply", body=body)
    outcome = out.get("outcome")
    if not isinstance(outcome, str):
        raise BillingSvcError(502, "bad_response")
    return outcome
