from __future__ import annotations

import asyncio
import json

from aiokafka import AIOKafkaProducer
from kafka_lazy_producer import LazyKafkaProducer
from kafka_security import kafka_security_kwargs

from .config import settings
from .db import session, set_bypass_rls
from .logging_setup import log
from .outbox_dlq import MAX_PUBLISH_ATTEMPTS, record_publish_failure
from .outbox_drain import _DRAIN_LOCK_KEY, drain_once  # noqa: F401 — re-export of lock key

_POLL_INTERVAL = 0.5  # seconds
_BACKOFF_CAP = 30.0  # seconds — max wait between retries after a publish failure
# After the first failure, only re-log every Nth consecutive one.
_FAILURE_LOG_EVERY = 10


class OutboxPoller:
    """In-process transactional-outbox publisher.

    Loops every ~500ms, selects unpublished rows, produces each payload to its
    topic with its key, then marks the row published. This is the ONLY path
    that emits events to Kafka.
    """

    def __init__(self) -> None:
        self._lazy_producer = LazyKafkaProducer(
            bootstrap_servers=settings.kafka_brokers,
            security_kwargs=kafka_security_kwargs(),
            value_serializer=lambda v: json.dumps(v).encode("utf-8"),
            key_serializer=lambda k: k.encode("utf-8") if k is not None else None,
        )
        self._task: asyncio.Task | None = None
        self._stop = asyncio.Event()

    async def start(self) -> None:
        # Deliberately does NOT connect to Kafka. compose `depends_on` ordering
        # only applies to `docker compose up` — on a host reboot the daemon
        # restarts containers by restart-policy alone and ignores it, so this
        # service races the broker's boot. Connecting here made that race fatal
        # ("Application startup failed. Exiting.") and crash-looped the
        # container until Kafka came up. The connect now happens on first drain,
        # under the backoff _run already applies. See
        # services/shared/kafka_lazy_producer/kafka_lazy_producer.py.
        self._stop.clear()
        self._task = asyncio.create_task(self._run(), name="outbox-poller")
        log.info("outbox_poller_started")

    async def _ensure_producer(self) -> AIOKafkaProducer:
        """Connect on first use. Failures propagate to _run's backoff."""
        return await self._lazy_producer.ensure(
            on_connected=lambda: log.info("outbox_producer_connected")
        )

    async def stop(self) -> None:
        self._stop.set()
        if self._task is not None:
            try:
                await asyncio.wait_for(self._task, timeout=5.0)
            except asyncio.TimeoutError:
                self._task.cancel()
        try:
            # A frozen broker must not hold the process past its stop grace period: the producer flush is bounded.
            await asyncio.wait_for(self._lazy_producer.stop(), timeout=5.0)
        except (asyncio.TimeoutError, Exception):  # noqa: BLE001
            log.warning("outbox_producer_stop_timed_out")
        log.info("outbox_poller_stopped")

    async def _run(self) -> None:
        # Backoff grows on consecutive Kafka publish failures (capped) so a
        # broker outage doesn't hammer it every 0.5s; resets on any success.
        backoff = _POLL_INTERVAL
        consecutive_failures = 0
        while not self._stop.is_set():
            try:
                published = await self._drain_once()
                if consecutive_failures:
                    log.info("outbox_poll_recovered", after_failures=consecutive_failures)
                    consecutive_failures = 0
                backoff = _POLL_INTERVAL
                if published == 0:
                    await asyncio.wait_for(self._stop.wait(), timeout=_POLL_INTERVAL)
            except asyncio.TimeoutError:
                continue
            except Exception as exc:  # noqa: BLE001 — keep the poller alive
                consecutive_failures += 1
                # Full traceback ONCE, then suppress to a one-line warning every
                # _FAILURE_LOG_EVERY-th repeat. A broker outage otherwise emits a
                # multi-line traceback per backoff tick — the same error storm
                # the backoff itself exists to prevent, and the thing a real
                # incident would have to be spotted in.
                if consecutive_failures == 1:
                    log.exception("outbox_poll_error", backoff=backoff, consecutive_failures=1)
                elif consecutive_failures % _FAILURE_LOG_EVERY == 0:
                    log.warning(
                        "outbox_poll_error",
                        error=str(exc),
                        backoff=backoff,
                        consecutive_failures=consecutive_failures,
                    )
                try:
                    await asyncio.wait_for(self._stop.wait(), timeout=backoff)
                except asyncio.TimeoutError:
                    pass
                backoff = min(backoff * 2, _BACKOFF_CAP)

    async def _drain_once(self) -> int:
        # Delegates the advisory lock, batch select, Kafka send and quarantine
        # logic for one drain cycle to outbox_drain.drain_once.
        published_count, failed_ids, send_failed = await drain_once(self._ensure_producer)

        if send_failed is None:
            return published_count

        # A SEPARATE session, deliberately. The attempt counter has to COMMIT
        # even though the failed rows stay unpublished; writing it on the block
        # above would tie it to that transaction, and on any path where that
        # rolls back the counter would vanish — leaving the row retrying forever
        # with a permanently zero attempt count, which is the exact bug this
        # replaces. See app/outbox_dlq.py.
        async with session() as db:
            await set_bypass_rls(db)
            quarantined = await record_publish_failure(db, failed_ids, send_failed, service="integrations-svc")
            await db.commit()
        if quarantined:
            log.error(
                "outbox_dead_lettered_after_retries",
                count=quarantined,
                attempts=MAX_PUBLISH_ATTEMPTS,
                error=str(send_failed)[:200],
                detail="events accepted but never published",
            )
        # Surface to _run so it applies exponential backoff before the next
        # attempt; the already-published rows above are durable.
        raise RuntimeError("outbox publish failed; backing off") from send_failed


poller = OutboxPoller()
