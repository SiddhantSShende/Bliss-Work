"""POST /v1/integrations/aeiv/billing/webhook — AEIV's server-to-server events.

The ONLY way a payment can change an organization's entitlement (besides the
signed pull API). A browser redirect back from AEIV never activates anything.

Public URL (Caddy rewrites to this path): /api/v1/integrations/aeiv/billing/webhook

Contract (Appendix A.4):
  * read the RAW body before any JSON parsing — the signature covers the bytes;
  * key by X-AEIV-Key-Id, HMAC over "<t>." + raw body, constant-time, +-300 s;
  * 401 on failure and store NOTHING;
  * store first (unique event id, duplicate => 200), then process;
  * 503 only if we could not store, so AEIV retries;
  * NEVER 400/410/413/422 for transient/semantic problems — AEIV parks those as
    dead. Unknown org / version conflict / our own bug => stored, marked, 200.
  * the 200 body is always {"received": true}. The header X-BlissWork-Event-Status is the ONLY statement of what became of the
    event, and is always one of: applied | duplicate | received | conflict | orphaned | failed (events.ACK_STATUSES; the sender
    behaviour for each is in docs/aeiv-seat-final-remediation.md). For an event that carries a seat purchase `applied` means the seats were
    granted by this processing and nothing weaker. X-BlissWork-Event-Outcome adds a machine-readable reason (diagnostics only).
  * a re-delivery of an event id we hold is not blindly acknowledged: it is answered with what became of the STORED event, and an
    event we refused (conflict/orphaned/failed) is re-evaluated once (throttled) against its ORIGINAL payload (events.on_redelivery).
"""
from __future__ import annotations

import asyncio
import json
import re
import time

from fastapi import APIRouter, Request
from fastapi.responses import JSONResponse
from prometheus_client import Counter

from .. import service
from ..billing import events, signing
from ..config import settings
from ..db import engine
from ..logging_config import log

router = APIRouter(tags=["aeiv"])
_PROCESS_BUDGET_SECONDS = 6.0  # AEIV waits 10 s; leave headroom
# Deliveries we did NOT accept. `signature`: AEIV (or anyone) sent something we could not verify -> a 401 AEIV parks as
# dead; `unavailable`: our fault (secrets missing/malformed, could not store) -> a 503 AEIV retries, then parks.
REJECTED = Counter("aeiv_webhook_rejected_total", "AEIV webhook deliveries answered 401/503", ["reason"])
for _r in ("signature", "unavailable"):
    REJECTED.labels(_r).inc(0)  # exist from the start, so increase() sees the first rejection


def _unauthorized() -> JSONResponse:
    return JSONResponse({"error": "unauthorized"}, status_code=401)


@router.post("/v1/integrations/aeiv/billing/webhook")
async def aeiv_webhook(request: Request) -> JSONResponse:
    raw = await request.body()  # raw bytes first; never re-serialized
    kid = request.headers.get("x-aeiv-key-id", "")
    sig_header = request.headers.get("x-aeiv-signature")
    try:
        secrets = dict(signing.parse_secrets(settings.aeiv_event_secrets))
    except ValueError:
        log.error("aeiv_event_secrets_misconfigured")
        REJECTED.labels("unavailable").inc()
        return JSONResponse({"error": "unavailable"}, status_code=503)  # our fault: let AEIV retry
    if not secrets:
        log.error("aeiv_event_secrets_missing")
        REJECTED.labels("unavailable").inc()
        return JSONResponse({"error": "unavailable"}, status_code=503)

    secret = secrets.get(kid)
    if not signing.verify_event_signature(sig_header, raw, secret, int(time.time())):
        log.warning("aeiv_webhook_signature_rejected", kid=kid[:32], attempt=request.headers.get("x-aeiv-delivery-attempt"))
        REJECTED.labels("signature").inc()
        return _unauthorized()  # nothing stored, nothing echoed

    header_id = request.headers.get("x-aeiv-event-id", "")
    try:
        envelope = json.loads(raw)
        if not isinstance(envelope, dict):
            raise ValueError("not an object")
    except ValueError:
        envelope = None
    if envelope is None or not envelope.get("id"):
        # Signed by AEIV but unparseable: keep the raw text, mark failed, still 2xx
        # (a 4xx would park it as dead and lose it).
        if not header_id:
            log.error("aeiv_webhook_unidentifiable_event")
            return JSONResponse({"received": True}, status_code=200,
                                headers={"X-BlissWork-Event-Status": "failed", "X-BlissWork-Event-Outcome": "unidentifiable"})
        envelope = {"id": header_id, "type": "unparseable", "data": {"_raw": raw.decode("utf-8", "replace")[:20000]}}

    try:
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)  # org not yet known
            stored = await events.store_event(conn, envelope)
    except Exception as exc:  # noqa: BLE001 — could not durably store: AEIV must retry
        log.error("aeiv_webhook_store_failed", error=type(exc).__name__)
        REJECTED.labels("unavailable").inc()
        return JSONResponse({"error": "unavailable"}, status_code=503)

    data = envelope.get("data") if isinstance(envelope.get("data"), dict) else {}
    carries_seat_purchase = data.get("change_payment") is not None
    event_id = str(envelope["id"])
    try:
        if stored:
            out = await asyncio.wait_for(events.process_event(event_id), _PROCESS_BUDGET_SECONDS)
        else:
            out = await asyncio.wait_for(events.on_redelivery(event_id), _PROCESS_BUDGET_SECONDS)
    except Exception as exc:  # noqa: BLE001 — stored; the worker / a later delivery finishes it
        log.error("aeiv_webhook_process_deferred", event_id=event_id, error=type(exc).__name__)
        out = events.Outcome(events.RECEIVED, detail="deferred")
    # The HTTP status stays 200 (a 4xx would park the event as dead and lose it); the sender reads what became of it from the header.
    headers = {"X-BlissWork-Event-Status": events.ack_status(out, carries_seat_purchase=carries_seat_purchase)}
    if out.detail and re.fullmatch(r"[a-z0-9_]{1,48}", out.detail):
        headers["X-BlissWork-Event-Outcome"] = out.detail
    return JSONResponse({"received": True}, status_code=200, headers=headers)
