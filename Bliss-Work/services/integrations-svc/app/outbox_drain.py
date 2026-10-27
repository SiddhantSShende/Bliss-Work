"""Single-drain-cycle logic for the transactional outbox poller.

Split out of `outbox.py` to keep `OutboxPoller` focused on the run-loop and
lifecycle; this module holds the advisory lock, batch select, Kafka send and
quarantine logic for one drain cycle. `OutboxPoller._drain_once` delegates
here.
"""
from __future__ import annotations

import json

from opentelemetry import trace
from opentelemetry.trace import SpanKind
from sqlalchemy import text

from .logging_setup import log
from .outbox_dlq import (
    MAX_PUBLISH_BYTES,
    payload_bytes,
    quarantine_oversize,
)
from .db import session, set_bypass_rls
from tracing import inject_headers

_tracer = trace.get_tracer(__name__)

# One replica drains at a time. Hashed to the bigint advisory-lock key (same
# technique as MIGRATION_LOCK_KEY in db.py); service-specific so a shared
# database would show up as contention rather than as two services skipping
# each other's cycles.
_DRAIN_LOCK_KEY = "taskboard:integrations:outbox-drain"


async def drain_once(ensure_producer) -> tuple[int, list[str], BaseException | None]:
    """Run one drain cycle.

    `ensure_producer` is an async callable returning the Kafka producer
    (connects on first use). Returns (published_count, failed_ids, send_failed)
    so the caller can run the separate quarantine-attempt-counter session
    outside this function's transaction, exactly as the original
    `OutboxPoller._drain_once` did.
    """
    producer = await ensure_producer()
    async with session() as db:
        # Cross-org background worker. The outbox table itself carries no
        # org_id (not RLS-protected), but we bypass RLS for this trusted
        # transaction so the poller drains every org's events and stays
        # correct if it ever has to touch an org-scoped table. Set FIRST.
        await set_bypass_rls(db)
        # Serialise drains across replicas, per-key ordering depends on it.
        # SKIP LOCKED alone lets replica B claim and publish the NEWER rows
        # of a key while replica A is still sending (or retrying) that
        # key's OLDER ones, so a consumer can see e.g. a deactivation before
        # the creation. A transaction-level advisory lock means only one
        # replica drains at a time and the other skips this cycle (it polls
        # again in _POLL_INTERVAL). Released automatically at commit,
        # rollback, or if this process or its connection dies, and held
        # no longer than one drain: publishing is bounded by the producer's
        # request timeout and stops at the first failure. SKIP LOCKED below
        # stays as a harmless belt-and-braces.
        if not (
            await db.execute(
                text("SELECT pg_try_advisory_xact_lock(hashtext(:k)::bigint)"),
                {"k": _DRAIN_LOCK_KEY},
            )
        ).scalar_one():
            return 0, [], None
        rows = (
            await db.execute(
                text(
                    # FOR UPDATE SKIP LOCKED so a second replica claims a
                    # different batch rather than racing this one. See the
                    # note in task-svc/app/outbox.py — same poller, same
                    # reasoning, same 100-row batch bound.
                    "SELECT id, topic, kafka_key, payload FROM outbox "
                    "WHERE published_at IS NULL AND dead_lettered_at IS NULL "
                    "ORDER BY created_at LIMIT 100 "
                    "FOR UPDATE SKIP LOCKED"
                )
            )
        ).all()

        if not rows:
            return 0, [], None

        # Split before producing. An oversized row is knowable from its
        # length, so there is no reason to discover it from a failed round
        # trip — and a producer that refuses one message refuses the request
        # it travelled in, so an unfiltered row blocks healthy rows too.
        oversize = [r for r in rows if payload_bytes(r.payload) > MAX_PUBLISH_BYTES]
        if oversize:
            # On THIS session, deliberately — not a second one. `db` holds
            # FOR UPDATE row locks on every row of the batch, so a second
            # connection UPDATEing the oversized rows would wait on them
            # until statement_timeout (self-deadlock: the row was never
            # quarantined and every tick errored). Nor can `db` be
            # committed here: that would release the locks, and the drain
            # advisory lock, on the REST of the batch while it is still
            # queued to be produced below. The UPDATE rides this
            # transaction and commits with it, after the send loop.
            await quarantine_oversize(db, [str(r.id) for r in oversize], service="integrations-svc")
        oversize_ids = {r.id for r in oversize}
        rows = [r for r in rows if r.id not in oversize_ids]

        published_ids: list[str] = []
        send_failed: BaseException | None = None
        failed_ids: list[str] = []
        for row in rows:
            payload = row.payload
            if isinstance(payload, str):
                payload = json.loads(payload)
            try:
                # PRODUCER span: inject the current trace context as W3C
                # traceparent Kafka headers so the consumer continues the
                # trace. No-op (global no-op tracer) when tracing is off.
                with _tracer.start_as_current_span(
                    f"{row.topic} send", kind=SpanKind.PRODUCER
                ):
                    await producer.send_and_wait(
                        row.topic,
                        value=payload,
                        key=row.kafka_key,
                        headers=inject_headers(),
                    )
            except Exception as exc:  # noqa: BLE001 — classified below
                # Do NOT mark this row published — leave published_at NULL so
                # it's retried on the next drain. Stop draining the rest of
                # the batch in order to preserve per-key ordering.
                log.exception("outbox_publish_failed", outbox_id=str(row.id))
                send_failed = exc
                # Only the row the broker refused is charged an attempt. The rows behind
                # it were never offered, and charging them made one poison row
                # dead-letter its whole batch together.
                failed_ids = [str(row.id)]
                break
            # Only record as published AFTER a successful send_and_wait.
            published_ids.append(str(row.id))

        if published_ids:
            await db.execute(
                text("UPDATE outbox SET published_at = now() WHERE id = ANY(:ids)"),
                {"ids": published_ids},
            )
        # Commit when there is anything to persist — including a batch whose
        # only outcome was quarantining oversized rows (otherwise the session
        # closes uncommitted and the quarantine rolls back).
        if published_ids or oversize:
            await db.commit()
        if oversize:
            # ERROR, not warning: these are events a user's action produced
            # that no consumer will ever see, and nothing else reports it.
            log.error(
                "outbox_dead_lettered_oversize",
                count=len(oversize),
                limit_bytes=MAX_PUBLISH_BYTES,
                detail="events accepted but never published",
            )
        if published_ids:
            log.info("outbox_published", count=len(published_ids))

    return len(published_ids), failed_ids, send_failed
