"""Kafka → activity_events.

Structurally the same consumer as services/task-svc/app/consumer.py — manual
commit only after the handler's DB commit, dedup on eventId BEFORE any side
effect, reconnect with exponential backoff, and a handler that can never kill
the loop. The differences worth knowing are both deliberate:

  * It subscribes to FIVE topics, because the activity record spans the whole
    product. What each event becomes is declared in event_map.py, not here.

  * `auto_offset_reset` is "latest", NOT "earliest". A brand-new consumer group
    pointed at "earliest" would replay every event these topics have ever held
    into partitions that were never created for those dates — turning a routine
    first deploy into a flood. Telemetry starts when it is switched on; it is
    not a backfill tool.

Event-to-row mapping lives in `event_mapping.py` and the Postgres-error /
dedup-claim helpers live in `consumer_batch.py`; both are split out so they can
be read and tested independently of the consume loop itself.
"""
from __future__ import annotations

import asyncio
import contextlib

from aiokafka import AIOKafkaConsumer
from opentelemetry import trace
from opentelemetry.trace import SpanKind
from kafka_security import kafka_security_kwargs
from kafka_stuck_metrics import ConsumerStuckTracker

from .config import settings
from .consumer_batch import _claim_many, _deserialize_event, _is_permanent_db_error, _sqlstate
from .db import session, set_bypass_rls
from .event_mapping import SKIPPED, _to_claimable, _uuid_or_none, to_activity_row
from .event_mapping import _skip_invalid  # noqa: F401 — re-exported for tests/callers
from .ingest import ActivityRow, insert_events
from .logging_setup import log
from .org_purge import purge_org
from tracing import extract_context

_tracer = trace.get_tracer(__name__)

_GROUP_ID = "telemetry-svc"
TOPICS = (
    "auth.events",
    "task.events.v1",
    "messaging.events.v1",
    "notification.events.v1",
    "integration.events.v1",
)

_RECONNECT_BASE = 1.0
_RECONNECT_MAX = 30.0

# ── Batch sizing ─────────────────────────────────────────────────────────────
#
# This loop used to be strictly one message at a time: a session checkout, a
# `set_bypass_rls`, a dedup INSERT, the row INSERT, a COMMIT, and then a
# SYNCHRONOUS offset commit — five or so round trips per event, with no
# pipelining. This consumer subscribes to FIVE topics because the activity
# record spans the whole product, so it sees every event the platform produces:
# it is the highest-volume Python consumer there is, and the per-message shape
# capped it at a few hundred events/sec per replica.
#
# That ceiling could not be lifted by adding replicas either — consumer-group
# parallelism is bounded by partition count.
#
# `insert_events` already took a LIST and already did a single multi-row insert
# behind a savepoint; it was simply never handed more than one row.
_MAX_BATCH_SIZE = 200

# How long to wait for a batch to fill. A latency budget, not a throughput knob.
#
# Deliberately larger than notification-svc's 25ms, and the reason is the
# consumer's job rather than a preference: a notification is on a person's
# screen and 25ms is chosen to stay under human perception. Activity events feed
# a timeline that is read later, so a quarter second of extra batching costs
# nothing anybody can observe and collects a much fuller batch.
_BATCH_LINGER_MS = 250

# Backoff after a transient failure, so a dead database is retried rather than
# hammered. Paired with the seek-back in `_consume_loop` — without a pause, a
# batch that fails instantly would spin at full speed.
_RETRY_BACKOFF = 1.0

# Events that are NOT timeline rows and keep their own transaction. Both are
# rare; see `_handle_control` for why each one is special.
_CONTROL_TYPES = ("org.deleted",)

# Observability-only (no commit/retry/DLQ semantics change) — see
# kafka_stuck_metrics.py for what this tracks and why.
_stuck_tracker = ConsumerStuckTracker(service="telemetry-svc", consumer_group=_GROUP_ID)


def _by_topic(batches: dict) -> dict[str, list]:
    """Group aiokafka's {TopicPartition: [records]} batches by topic name."""
    grouped: dict[str, list] = {}
    for tp, records in batches.items():
        grouped.setdefault(tp.topic, []).extend(records)
    return grouped


class TelemetryConsumer:
    def __init__(self) -> None:
        self._consumer: AIOKafkaConsumer | None = None
        self._task: asyncio.Task | None = None
        self._stop = asyncio.Event()

    async def start(self) -> None:
        # Deliberately does not connect here: compose's depends_on does not apply
        # when the daemon restarts containers by restart-policy, so the broker
        # may not be up yet. _run connects with backoff and keeps reconnecting.
        self._stop.clear()
        self._task = asyncio.create_task(self._run(), name="telemetry-consumer")
        log.info("consumer_started", topics=list(TOPICS))

    async def stop(self) -> None:
        self._stop.set()
        if self._consumer is not None:
            await self._stop_quietly(self._consumer)
        if self._task is not None:
            try:
                await asyncio.wait_for(self._task, timeout=5.0)
            except (asyncio.TimeoutError, asyncio.CancelledError):
                self._task.cancel()
        log.info("consumer_stopped")

    def _build_consumer(self) -> AIOKafkaConsumer:
        return AIOKafkaConsumer(
            *TOPICS,
            bootstrap_servers=settings.kafka_brokers,
            # TLS/SASL when KAFKA_SECURITY_PROTOCOL asks for it; empty otherwise.
            **kafka_security_kwargs(),
            group_id=_GROUP_ID,
            enable_auto_commit=False,
            auto_offset_reset="latest",  # see the module docstring
            value_deserializer=_deserialize_event,
        )

    @staticmethod
    async def _stop_quietly(consumer: AIOKafkaConsumer) -> None:
        with contextlib.suppress(Exception):
            await consumer.stop()

    async def _sleep_or_stop(self, delay: float) -> None:
        with contextlib.suppress(asyncio.TimeoutError):
            await asyncio.wait_for(self._stop.wait(), timeout=delay)

    async def _run(self) -> None:
        attempt = 0
        while not self._stop.is_set():
            consumer = self._build_consumer()
            try:
                await consumer.start()
            except Exception as exc:  # noqa: BLE001 — broker not up yet; retry
                attempt += 1
                delay = min(_RECONNECT_BASE * (2 ** (attempt - 1)), _RECONNECT_MAX)
                log.warning("kafka_connect_retry", attempt=attempt,
                            next_delay_s=delay, error=str(exc))
                await self._stop_quietly(consumer)
                await self._sleep_or_stop(delay)
                continue

            attempt = 0
            self._consumer = consumer
            log.info("consumer_connected", topics=list(TOPICS))
            try:
                await self._consume_loop(consumer)
            except asyncio.CancelledError:
                raise
            except Exception as exc:  # noqa: BLE001 — reconnect, don't die
                log.warning("consume_loop_error_reconnecting", error=str(exc))
            finally:
                self._consumer = None
                await self._stop_quietly(consumer)

    async def _consume_loop(self, consumer: AIOKafkaConsumer) -> None:
        try:
            while not self._stop.is_set():
                batches = await consumer.getmany(
                    timeout_ms=_BATCH_LINGER_MS, max_records=_MAX_BATCH_SIZE
                )
                if not batches:
                    continue
                _stuck_tracker.on_batch_fetched(_by_topic(batches))
                if await self._process_batch(batches):
                    await consumer.commit()
                    _stuck_tracker.on_commit(_by_topic(batches).keys())
                    continue

                # Transient failure. Rewind every partition to the first message
                # of this batch so it is genuinely retried.
                #
                # NOT committing is not enough on its own, and this is the trap
                # worth spelling out: the fetch position has ALREADY moved past
                # these messages, so the next getmany() returns the ones after
                # them — and when that batch succeeds, its commit advances the
                # offset past the batch that failed. The events would be skipped
                # permanently rather than redelivered. Seeking back is what
                # makes "offsets follow the transaction" actually true.
                #
                # Retrying costs nothing: every event is dedup-claimed by
                # event_id, so whatever the failed batch did manage to write is
                # a no-op the second time through.
                for tp, records in batches.items():
                    consumer.seek(tp, records[0].offset)
                await self._sleep_or_stop(_RETRY_BACKOFF)
        except asyncio.CancelledError:
            pass

    async def _process_batch(self, batches: dict) -> bool:
        """Handle one fetch. True if the offsets may advance.

        The delivery guarantees are unchanged from the per-message version,
        which is the point — batching is an efficiency change and must not
        become a correctness one:

          - Offsets advance only after the database transaction commits.
          - Every row is claimed in `consumed_events` inside that same
            transaction, so a redelivered batch writes nothing twice.
          - A message that cannot become a row is SKIPPED, not failed. An
            unmapped event type is ordinary traffic here (these five topics
            carry far more than the timeline records), and a malformed one must
            not be able to block its own partition forever.
          - A transient error abandons the whole batch uncommitted rather than
            its successful prefix. That re-does work, and the dedup makes
            re-doing it free, whereas committing a prefix would need
            per-message offset tracking to stay correct.

        Ordering is preserved. Activity rows accumulate into a pending batch,
        but a control event FLUSHES that batch before it runs — so an
        `org.deleted` still lands after the rows that preceded it and before
        the rows that follow, exactly as it did one message at a time.
        """
        pending: list[tuple[ActivityRow, str]] = []
        try:
            for _tp, messages in batches.items():
                for msg in messages:
                    # CONSUMER span per message, continuing the producer's trace
                    # via the traceparent header. Per message rather than per
                    # batch: a batch is an implementation detail of this
                    # consumer, and the trace belongs to the event.
                    ctx = extract_context(msg.headers)
                    with _tracer.start_as_current_span(
                        f"{msg.topic} process", context=ctx, kind=SpanKind.CONSUMER
                    ):
                        event = msg.value
                        if not isinstance(event, dict):
                            continue
                        if event.get("type") in _CONTROL_TYPES:
                            await self._flush_isolating(pending)
                            pending.clear()
                            await self._handle_control(event)
                            continue
                        claimable = _to_claimable(event)
                        if claimable is not None:
                            pending.append(claimable)
            await self._flush_isolating(pending)
        except Exception:  # noqa: BLE001 — never kill the consumer loop
            log.exception("event_batch_error", messages=sum(len(m) for m in batches.values()))
            return False
        return True

    async def _flush_isolating(self, pending: list[tuple[ActivityRow, str]]) -> None:
        """`_flush`, but one row the database rejects cannot fail the batch.

        A permanent rejection (see `_is_permanent_db_error`) rolls back the whole
        transaction, and redelivering the same batch fails the same way — with
        no attempt cap that wedged every topic behind a single bad event. So the
        batch is retried row by row, each in its own transaction, and the row
        that is rejected is logged, counted and skipped. Rows that were written
        are claimed in `consumed_events`, so a later redelivery is a no-op.

        Transient errors are NOT isolated: they propagate and the whole batch is
        retried uncommitted, as before. The row-by-row path only runs after a
        permanent error, i.e. rarely, so the normal path stays one transaction.
        """
        try:
            await self._flush(pending)
            return
        except Exception as exc:  # noqa: BLE001 — classified below
            if not _is_permanent_db_error(exc):
                raise
            log.warning("event_batch_rejected_isolating", rows=len(pending),
                        sqlstate=_sqlstate(exc))
        for item in pending:
            try:
                await self._flush([item])
            except Exception as exc:  # noqa: BLE001 — classified below
                if not _is_permanent_db_error(exc):
                    raise
                SKIPPED.labels(reason="rejected_by_db").inc()
                log.error("event_skipped", reason="rejected_by_db",
                          sqlstate=_sqlstate(exc), event_id=item[1])

    async def _flush(self, pending: list[tuple[ActivityRow, str]]) -> None:
        """Write one transaction's worth of activity rows.

        Raises on failure, which the caller turns into "do not advance the
        offsets". Deliberately not swallowed here: a half-written batch that
        reported success is the one outcome that would break the dedup
        contract.
        """
        if not pending:
            return
        async with session() as db:
            # Cross-org background worker: it projects events for EVERY org off
            # one stream, so there is no single request org to scope to. Set
            # FIRST so the WITH CHECK on the insert passes.
            await set_bypass_rls(db)
            claimed = await _claim_many(db, [event_id for _, event_id in pending])
            # A single fetch batch can legitimately carry the same event_id
            # twice (producer retry — see the module docstring). `event_id in
            # claimed` is set membership, so both copies would otherwise pass
            # and both get inserted; these are server-observed rows
            # (client_event_id=None), so activity_events' unique index doesn't
            # catch the duplicate either. Keep only the first occurrence.
            seen: set[str] = set()
            rows = []
            for row, event_id in pending:
                if event_id in claimed and event_id not in seen:
                    seen.add(event_id)
                    rows.append(row)
            if rows:
                await insert_events(db, rows)
            await db.commit()

    async def _handle_control(self, event: dict) -> None:
        """The one event type that is not a timeline row.

        Kept in its own session rather than joining the batch — which is also
        what lets the batch above stay a plain list of rows.
        """
        # The whole workspace is gone. Deleting the org's rows here is the half
        # that crypto-shred cannot do: the encrypted columns are already
        # unreadable, but the ids, timestamps and counts are not encrypted and
        # would otherwise remain indefinitely.
        #
        # Deliberately NOT dedup-claimed. A claim writes to consumed_events,
        # which this purge is about to empty for the org — so a claim would be
        # deleted by its own handler and a redelivery would look new. The purge
        # is idempotent, which is the property that actually matters here.
        if event.get("type") == "org.deleted":
            org_id = event.get("orgId")
            if org_id:
                # A non-UUID orgId makes the purge's `org_id = $1` raise a
                # DataError on every attempt, which would wedge the consumer.
                canonical = _uuid_or_none(org_id)
                if canonical is None:
                    _skip_invalid("orgId", org_id, event)
                    return
                await purge_org(canonical)


consumer = TelemetryConsumer()

# Re-exported for callers/tests that reach into the mapping table via this
# module (its historical location), e.g. `consumer._to_claimable`,
# `consumer.to_activity_row`.
__all__ = ["TelemetryConsumer", "consumer", "TOPICS", "to_activity_row", "_to_claimable"]
