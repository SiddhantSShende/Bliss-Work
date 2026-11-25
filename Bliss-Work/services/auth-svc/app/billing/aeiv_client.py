"""Signed pull-API client for AEIV (Appendix A.3). The first AEIV_API_SECRETS key signs.

Tests inject a fake transport via `set_transport` (the in-repo AEIV simulator)."""
from __future__ import annotations

import time
import uuid
from urllib.parse import urlencode, urlsplit

import httpx

from ..config import settings
from . import signing

_TIMEOUT = httpx.Timeout(8.0)
_transport: httpx.AsyncBaseTransport | None = None


class AeivError(Exception):
    def __init__(self, status: int, code: str = ""):
        super().__init__(f"aeiv_api_{status}_{code}")
        self.status, self.code = status, code


def set_transport(t: httpx.AsyncBaseTransport | None) -> None:
    global _transport
    _transport = t


def is_configured() -> bool:
    """BlissWork holds credentials for AEIV. Without them AEIV cannot have been told
    about any organization through this integration (no hand-over can be minted), so
    "AEIV could not be asked" is a different situation from "AEIV is down"."""
    try:
        return bool(signing.parse_secrets(settings.aeiv_api_secrets))
    except ValueError:
        return False


def _key() -> tuple[str, str]:
    keys = signing.parse_secrets(settings.aeiv_api_secrets)
    if not keys:
        raise AeivError(503, "not_configured")
    return keys[0]


async def _call(method: str, route: str, query: dict | None = None, body: bytes = b"") -> dict:
    base = settings.aeiv_api_base.rstrip("/")
    path = urlsplit(base).path + route
    if query:
        path += "?" + urlencode(query)
    kid, secret = _key()
    sig = signing.sign_pull_request(secret, int(time.time()), method, path, body)
    headers = {"X-BlissWork-Key-Id": kid, "X-BlissWork-Signature": sig, "Accept": "application/json"}
    if body:
        headers["Content-Type"] = "application/json"
    url = f"{urlsplit(base).scheme}://{urlsplit(base).netloc}{path}"
    try:
        async with httpx.AsyncClient(timeout=_TIMEOUT, transport=_transport, follow_redirects=False) as c:
            r = await c.request(method, url, headers=headers, content=body or None)
    except httpx.HTTPError as exc:  # connect/read timeout, DNS, TLS...: AEIV could not be asked
        raise AeivError(503, "unreachable") from exc
    if r.status_code == 404:
        raise AeivError(404, "not_found")
    if r.status_code >= 400:
        code = ""
        try:
            code = str(r.json().get("error", ""))
        except Exception:  # noqa: BLE001
            pass
        raise AeivError(r.status_code, code)
    try:
        body = r.json()
    except ValueError as exc:  # a 2xx that is not JSON is not an answer
        raise AeivError(502, "bad_response") from exc
    if not isinstance(body, dict):
        raise AeivError(502, "bad_response")
    return body


async def get_subscription(org_ref: str) -> dict | None:
    """The AEIV subscription snapshot for an org, or None if AEIV never saw it."""
    try:
        return (await _call("GET", f"/subscriptions/{org_ref}")).get("subscription")
    except AeivError as e:
        if e.status == 404:
            return None
        raise


async def get_events(after: str | None = None, org_ref: str | None = None, limit: int = 100) -> dict:
    """One page of the events feed, oldest first. Raises AeivError(502, "bad_response") unless the answer
    is `{"events": [...]}`: a malformed page is an error, never "no events"."""
    q: dict = {}
    if after:
        q["after"] = after
    if org_ref:
        q["organization_ref"] = org_ref
    q["limit"] = max(1, min(200, limit))
    page = await _call("GET", "/events", q)
    if not isinstance(page.get("events"), list):
        raise AeivError(502, "bad_response")
    return page


async def notify_deleted(org_ref: str) -> dict:
    """After permanently deleting an org. Idempotent on AEIV's side."""
    return await _call("POST", f"/organizations/{org_ref}/deleted", body=b"{}")


async def get_donation(donation_id: str) -> dict | None:
    """AEIV's whole current state of a donation (the same shape as a `donation.*` event's `data`),
    or None if AEIV has never seen it. `status` is `pending` (version 0) while no money is in.

    Raises AeivError for 400/401/429/5xx/unreachable and for an answer that is not a donation
    snapshot: an unavailable or malformed API is NEVER read as "paid" (or as "not paid")."""
    try:
        canonical = str(uuid.UUID(str(donation_id)))
    except ValueError as exc:
        raise AeivError(400, "invalid_donation_id") from exc
    try:
        body = await _call("GET", f"/donations/{canonical}")
    except AeivError as e:
        if e.status == 404:
            return None
        raise
    donation = body.get("donation")
    if body.get("object") != "donation" or not isinstance(donation, dict):
        raise AeivError(502, "bad_response")
    return donation
