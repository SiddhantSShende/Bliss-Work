"""An AIOKafkaProducer that connects on first use, not at construction —
shared across this repo's Python outbox pollers (auth-svc, task-svc,
integrations-svc).

── Why connect-on-first-use ──────────────────────────────────────────────────
Each poller used to connect its producer during its own ``start()``. Compose's
`depends_on` ordering only applies to `docker compose up` — on a host reboot
the daemon restarts containers by restart-policy alone and ignores it, so the
service raced the broker's boot. Connecting eagerly made that race fatal
("Application startup failed. Exiting.") and crash-looped the container until
Kafka came up. Deferring the connect to first use, under whatever backoff the
poller's own retry loop already applies, removes the boot-order dependency
entirely.

A producer whose ``start()`` failed is not reusable, so a failed attempt is
discarded (``stop()``ped and dropped) rather than cached — the next call
builds a fresh one instead of retrying a producer stuck in a bad state.
"""
from __future__ import annotations

import asyncio
import contextlib
from collections.abc import Iterable, Mapping
from typing import Any, Callable

from aiokafka import AIOKafkaProducer


class LazyKafkaProducer:
    """Wraps one AIOKafkaProducer per instance, connecting on first ``ensure()``.

    ``value_serializer``/``key_serializer`` are optional because callers differ:
    some hand this pre-encoded bytes (auth-svc), others want json+utf-8 encoding
    done for them (task-svc, integrations-svc) — see each `outbox.py`.
    """

    def __init__(
        self,
        *,
        bootstrap_servers: str,
        security_kwargs: dict[str, Any],
        value_serializer: Callable[[Any], bytes] | None = None,
        key_serializer: Callable[[Any], bytes | None] | None = None,
    ) -> None:
        self._bootstrap_servers = bootstrap_servers
        self._security_kwargs = security_kwargs
        self._value_serializer = value_serializer
        self._key_serializer = key_serializer
        self._producer: AIOKafkaProducer | None = None

    async def ensure(
        self, *, on_connected: Callable[[], None] | None = None
    ) -> AIOKafkaProducer:
        """Return the connected producer, notifying only when a connection is created."""
        if self._producer is not None:
            return self._producer
        kwargs: dict[str, Any] = dict(
            bootstrap_servers=self._bootstrap_servers,
            # TLS/SASL when KAFKA_SECURITY_PROTOCOL asks for it; empty otherwise.
            **self._security_kwargs,
            enable_idempotence=True,
            acks="all",
        )
        if self._value_serializer is not None:
            kwargs["value_serializer"] = self._value_serializer
        if self._key_serializer is not None:
            kwargs["key_serializer"] = self._key_serializer
        producer = AIOKafkaProducer(**kwargs)
        try:
            await producer.start()
        except Exception:
            with contextlib.suppress(Exception):
                await producer.stop()
            raise
        self._producer = producer
        if on_connected is not None:
            on_connected()
        return producer

    async def stop(self) -> None:
        """Stop the producer if one was ever connected. Safe to call even when
        ``ensure()`` was never invoked (nothing to stop)."""
        if self._producer is not None:
            await self._producer.stop()
            self._producer = None


class NotAttempted(Exception):
    """A record that was deliberately NOT sent because an earlier record with the same key failed.

    Sending it would publish it ahead of the failed record, inverting per-key order (B-AUTH-16)."""


async def send_batch_and_wait(
    producer: AIOKafkaProducer,
    records: Iterable[Mapping[str, Any]],
) -> list[BaseException | None]:
    """Send a bounded batch and return one outcome per record, in input order.

    Records with DIFFERENT keys are sent concurrently (that is the speed-up). Records with the SAME key are sent one
    at a time, in order, and stop at the first failure: the failed record gets its exception and every later record of
    that key gets :class:`NotAttempted`. Keyless records have no ordering requirement and are each their own group.

    The caller keeps its stop-at-first-failure contract: it scans outcomes in order, marks the successful prefix
    published and leaves the failed row plus the tail pending. Records of OTHER keys that were already sent beyond that
    point will be re-sent on the next drain — at-least-once, deduplicated by event id downstream — but a key's own
    records are never published out of order.
    """
    records = list(records)
    outcomes: list[BaseException | None] = [None] * len(records)
    send_and_wait = getattr(producer, "send_and_wait", None)
    send = getattr(producer, "send", None)

    groups: dict[Any, list[int]] = {}
    for index, record in enumerate(records):
        key = record.get("key")
        groups.setdefault(("keyless", index) if key is None else ("key", key), []).append(index)

    async def _one(record: Mapping[str, Any]) -> None:
        if callable(send_and_wait):
            await send_and_wait(**record)
        else:
            await (await send(**record))

    async def _run(indexes: list[int]) -> None:
        for position, index in enumerate(indexes):
            try:
                await _one(records[index])
            except Exception as exc:  # noqa: BLE001 - CancelledError is deliberately NOT swallowed
                outcomes[index] = exc
                for later in indexes[position + 1 :]:
                    outcomes[later] = NotAttempted(f"earlier record with the same key failed: {exc!r}")
                return

    await asyncio.gather(*(_run(indexes) for indexes in groups.values()))
    return outcomes


async def send_batch_stop_on_failure(
    producer: AIOKafkaProducer,
    records: Iterable[Mapping[str, Any]],
) -> list[BaseException | None]:
    """Strict serial publish: stop at the first failure, in input order.

    Records after the failed one are never offered to the broker and get :class:`NotAttempted`, so a batch never
    publishes anything behind a failure (the original outbox contract; no duplicates, no reordering)."""
    records = list(records)
    outcomes: list[BaseException | None] = [None] * len(records)
    for index, record in enumerate(records):
        try:
            await producer.send_and_wait(**record)
        except Exception as exc:  # noqa: BLE001 - CancelledError is deliberately NOT swallowed
            outcomes[index] = exc
            for later in range(index + 1, len(records)):
                outcomes[later] = NotAttempted(f"earlier record failed: {exc!r}")
            break
    return outcomes
