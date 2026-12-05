"""One lease-based integrations outbox drain cycle."""
from __future__ import annotations

import asyncio
import json

from opentelemetry import trace
from opentelemetry.trace import SpanKind

from .db import get_engine, session, set_bypass_rls
from .logging_setup import log
from .outbox_dlq import (
    MAX_PUBLISH_BYTES,
    claim_rows,
    complete_rows,
    payload_bytes,
    quarantine_oversize,
    release_failed_rows,
    release_on_cancel,
    start_lease_renewal,
    drain_lock,
)
from tracing import inject_headers

_tracer = trace.get_tracer(__name__)
_DRAIN_LOCK_KEY = "taskboard:integrations:outbox-drain"


async def drain_once(ensure_producer) -> tuple[int, list[str], BaseException | None]:
    # One replica drains per cycle (per-key order); leases handle a crashed drainer's rows.
    async with drain_lock(lambda: get_engine().connect(), _DRAIN_LOCK_KEY) as got:
        if not got:
            return 0, [], None
        return await _drain_locked(ensure_producer)


async def _drain_locked(ensure_producer) -> tuple[int, list[str], BaseException | None]:
    producer = await ensure_producer()
    async with session() as db:
        await set_bypass_rls(db)
        owner, rows = await claim_rows(db, 100, service="integrations-svc")
        if not rows:
            await db.commit()
            return 0, [], None
        oversize = [r for r in rows if payload_bytes(r.payload) > MAX_PUBLISH_BYTES]
        if oversize:
            await quarantine_oversize(db, [str(r.id) for r in oversize], service="integrations-svc")
        oversize_ids = {r.id for r in oversize}
        rows = [r for r in rows if r.id not in oversize_ids]
        await db.commit()

    published_ids: list[str] = []
    failed_ids: list[str] = []
    failure: BaseException | None = None
    renewer = start_lease_renewal(session, owner, prepare=set_bypass_rls)  # keeps the lease alive if the publish outlasts it

    for row in rows:
        payload = json.loads(row.payload) if isinstance(row.payload, str) else row.payload
        try:
            with _tracer.start_as_current_span(f"{row.topic} send", kind=SpanKind.PRODUCER):
                await producer.send_and_wait(row.topic, value=payload, key=row.kafka_key, headers=inject_headers())
        except asyncio.CancelledError:
            renewer.cancel()
            await asyncio.shield(release_on_cancel(session, owner, published_ids, prepare=set_bypass_rls))
            raise
        except Exception as exc:  # noqa: BLE001
            log.exception("outbox_publish_failed", outbox_id=str(row.id))
            failure = exc
            failed_ids = [str(row.id)]
            break
        published_ids.append(str(row.id))
    renewer.cancel()

    if published_ids or failure is not None:
        async with session() as db:
            await set_bypass_rls(db)
            if published_ids:
                await complete_rows(db, published_ids, owner)
            if failure is not None:
                await release_failed_rows(db, failed_ids, owner, failure, service="integrations-svc")
            await db.commit()
    if failure is not None:
        raise failure
    return len(published_ids), [], None
