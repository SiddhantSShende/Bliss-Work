"""Operator tool: see, and safely re-process, AEIV billing events that BlissWork refused.   python -m app.jobs.billing_event_recovery

    list      [--status conflict,orphaned,failed] [--limit 50]     what is stuck, why, how many attempts
    show      EVENT_ID                                              the stored event, its reason and its full attempt history
    reprocess EVENT_ID --actor NAME --reason "WHY"                 re-evaluate it once, against its ORIGINAL stored payload

Why this exists: a paid seat purchase whose event was refused for a CORRECTABLE reason (a setting, an earlier event that had not
arrived, a bug) must not stay unrecoverable, and the normal way to recover it must not be editing database rows.

What `reprocess` does and does not do:
  * it re-runs the receiver on the event exactly as it was stored: the verified payment evidence, the event id and the checkout request
    id are what AEIV originally sent, never anything typed here;
  * every rule is re-applied against the current state, so a still-wrong event stays refused (the exit code says so) and an already
    applied purchase can never grant seats twice (payment reference, operation id and request status are the idempotency keys);
  * it creates no payment, fabricates no reference and invents no event id;
  * the attempt (who, why, what it was, what it became) is recorded in billing_event_attempts.
Run it inside an auth-svc container (it uses that service's database settings):
    docker exec <auth-svc> python -m app.jobs.billing_event_recovery list

Exit codes: 0 applied or duplicate; 3 still refused / not applied (the JSON says why); 2 usage error or nothing to do.
"""
from __future__ import annotations

import argparse
import asyncio
import json
import sys

from sqlalchemy import text

from .. import service
from ..billing import events
from ..db import engine

_ALLOWED = ("conflict", "orphaned", "failed", "received")


def _out(obj) -> None:
    print(json.dumps(obj, indent=2, default=str))


async def list_stuck(statuses: list[str], limit: int) -> int:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rows = (await conn.execute(
            text("SELECT e.event_id, e.event_type, e.processing_status, e.org_id::text AS org_id, e.version, e.received_at, "
                 "e.processed_at, e.error, e.payload->'data'->'change_payment' IS NOT NULL AS seat_purchase, "
                 "(SELECT count(*) FROM billing_event_attempts a WHERE a.event_id = e.event_id) AS attempts "
                 "FROM billing_events e WHERE e.processing_status = ANY(:s) ORDER BY e.received_at LIMIT :l"),
            {"s": statuses, "l": limit})).mappings().all()
    _out({"count": len(rows), "events": [dict(r) for r in rows]})
    return 0


async def show(event_id: str) -> int:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        ev = (await conn.execute(
            text("SELECT event_id, event_type, processing_status, org_id::text AS org_id, aeiv_subscription_id, version, retry_count, "
                 "received_at, processed_at, next_retry_at, error, payload FROM billing_events WHERE event_id=:i"),
            {"i": event_id})).mappings().first()
        if ev is None:
            _out({"error": "no such event", "event_id": event_id})
            return 2
        attempts = (await conn.execute(
            text("SELECT attempt_no, source, actor, reason, previous_status, previous_error, result_status, result_detail, "
                 "started_at, finished_at FROM billing_event_attempts WHERE event_id=:i ORDER BY attempt_no"),
            {"i": event_id})).mappings().all()
        req = None
        cp = (ev["payload"] if isinstance(ev["payload"], dict) else json.loads(ev["payload"])).get("data", {}).get("change_payment")
        if isinstance(cp, dict) and isinstance(cp.get("checkout_request_id"), str):
            req = (await conn.execute(
                text("SELECT request_id, org_id::text AS org_id, aeiv_subscription_id, base_quantity, requested_seats, status, "
                     "payment_reference, operation_id, applied_event_id, applied_at, created_at "
                     "FROM subscription_seat_requests WHERE request_id=:r"), {"r": cp["checkout_request_id"]})).mappings().first()
    _out({"event": dict(ev), "attempts": [dict(a) for a in attempts], "seatRequest": None if req is None else dict(req)})
    return 0


async def reprocess(event_id: str, actor: str, reason: str) -> int:
    out = await events.reprocess(event_id, source="operator", actor=actor, reason=reason)
    carries = False
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        raw = (await conn.execute(text("SELECT payload->'data'->'change_payment' IS NOT NULL FROM billing_events WHERE event_id=:i"),
                                  {"i": event_id})).scalar()
        carries = bool(raw)
    ack = events.ack_status(out, carries_seat_purchase=carries)
    _out({"eventId": event_id, "status": out.status, "ack": ack, "detail": out.detail})
    if out.detail in ("missing", "not_recoverable", "in_progress", "recovery_throttled"):
        return 2
    return 0 if ack in ("applied", "duplicate") else 3


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p_list = sub.add_parser("list")
    p_list.add_argument("--status", default="conflict,orphaned,failed")
    p_list.add_argument("--limit", type=int, default=50)
    sub.add_parser("show").add_argument("event_id")
    p_re = sub.add_parser("reprocess")
    p_re.add_argument("event_id")
    p_re.add_argument("--actor", required=True, help="who is doing this (recorded)")
    p_re.add_argument("--reason", required=True, help="why it is safe / what was corrected (recorded)")
    args = ap.parse_args()
    # The notices an applied event queues need the at-rest key, exactly as in billing_sync.
    from crypto import init_cryptor

    from ..config import settings

    init_cryptor(settings)
    if args.cmd == "list":
        st = [x.strip() for x in args.status.split(",") if x.strip()]
        if not st or any(x not in _ALLOWED for x in st):
            print(f"--status must be a comma list of {', '.join(_ALLOWED)}", file=sys.stderr)
            sys.exit(2)
        sys.exit(asyncio.run(list_stuck(st, max(1, min(args.limit, 500)))))
    if args.cmd == "show":
        sys.exit(asyncio.run(show(args.event_id)))
    if not args.actor.strip() or not args.reason.strip():
        print("--actor and --reason must not be empty", file=sys.stderr)
        sys.exit(2)
    sys.exit(asyncio.run(reprocess(args.event_id, args.actor, args.reason)))
