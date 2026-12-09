"""Stuck-consumer gauges, shared across every Python Kafka consumer.

── The gap this closes ───────────────────────────────────────────────────────
kafka_exporter already gives raw consumer-group lag (a message count) and is
already scraped. That catches a consumer falling behind on a high-traffic
topic, but not one that is STUCK: wedged on the oldest message it has fetched
but not yet successfully processed, while the raw lag count stays low, zero,
or oscillates (a low-traffic topic; a batch that gets re-fetched on retry so
the count briefly looks unchanged either way). A real incident ran ~21 hours
stuck like this with no actionable alert.

── What this measures ───────────────────────────────────────────────────────
Every consumer in this repo already has two points in its existing loop that
need no semantic change to observe:

  1. Right after a fetch (`getmany`/`async for`) returns a batch — call
     `on_batch_fetched(records)`. Records the OLDEST message timestamp in the
     batch currently being worked, i.e. the event this consumer has but has
     not yet finished with.
  2. Right after the consumer group's offset is actually committed for that
     batch — call `on_commit()`. Clears the "in flight" marker and stamps
     "last successful commit" to now.

Nothing here touches commit timing, retry counts, seek-back, or DLQ
decisions — it is read-only observation of events the loop already produces.

── Metrics ───────────────────────────────────────────────────────────────────
`kafka_consumer_oldest_inflight_event_age_seconds{service,topic,consumer_group}`
  Gauge. Age (now - event timestamp) of the oldest message this consumer has
  fetched but not yet committed past. 0 while idle (nothing in flight).
  Rising without bound is the stuck signal.

`kafka_consumer_last_commit_timestamp_seconds{service,topic,consumer_group}`
  Gauge. Unix time of the last successful offset commit for this
  (service, topic, group). Paired with kafka_exporter's lag in the alert
  expression — see the module docstring in saturation.yml — rather than
  alarmed on alone, because a quiet-but-healthy topic has no commits to make
  and this would otherwise false-fire on idle.

── False-positive guard: idle vs. stuck ─────────────────────────────────────
`on_batch_fetched([])` (an empty/absent batch — nothing to process) resets the
in-flight gauge to 0 rather than leaving it running: an idle partition must
read as "nothing wrong", not as "oldest event is now very old". The alert
rule additionally requires kafka_exporter's own lag gauge to be > 0 for the
same (topic, group) before firing — age alone cannot distinguish "idle,
nothing to do" from "stuck on the one thing it has", so the lag term is load-
bearing, not redundant.

── Bounded labels only ───────────────────────────────────────────────────────
`service`, `topic`, `consumer_group` are compile-time-known strings each
caller passes in (same convention as db_pool_metrics.instrument_pool). Never
pass a message key, event id, payload field, or any other per-message value.
"""
from __future__ import annotations

import time
from typing import Iterable, Protocol

from prometheus_client import Gauge

KAFKA_CONSUMER_OLDEST_INFLIGHT_AGE = Gauge(
    "kafka_consumer_oldest_inflight_event_age_seconds",
    "Age of the oldest fetched-but-not-yet-committed message for this consumer. "
    "0 while idle.",
    ["service", "topic", "consumer_group"],
    multiprocess_mode="livemax",
)
KAFKA_CONSUMER_LAST_COMMIT_TIMESTAMP = Gauge(
    "kafka_consumer_last_commit_timestamp_seconds",
    "Unix time of this consumer's last successful offset commit.",
    ["service", "topic", "consumer_group"],
    multiprocess_mode="livemax",
)


class _HasTimestamp(Protocol):
    timestamp: int  # aiokafka ConsumerRecord.timestamp, epoch milliseconds


class ConsumerStuckTracker:
    """One instance per (service, topic-set, consumer_group) consumer loop.

    A single instance can cover several topics sharing one physical consumer
    (e.g. task-svc's AUTH_TOPIC + MESSAGING_TOPIC on one AIOKafkaConsumer) by
    passing `topic=` explicitly per call when a batch mixes topics, or by
    constructing one tracker per topic when the loop already keys its batches
    by topic/partition — see each service's wiring for which it uses.
    """

    __slots__ = ("_service", "_consumer_group", "_oldest", "_last_commit")

    def __init__(self, service: str, consumer_group: str) -> None:
        self._service = service
        self._consumer_group = consumer_group
        self._oldest: dict[str, Gauge] = {}
        self._last_commit: dict[str, Gauge] = {}

    def _oldest_gauge(self, topic: str):
        g = self._oldest.get(topic)
        if g is None:
            g = KAFKA_CONSUMER_OLDEST_INFLIGHT_AGE.labels(
                service=self._service, topic=topic, consumer_group=self._consumer_group
            )
            self._oldest[topic] = g
        return g

    def _commit_gauge(self, topic: str):
        g = self._last_commit.get(topic)
        if g is None:
            g = KAFKA_CONSUMER_LAST_COMMIT_TIMESTAMP.labels(
                service=self._service, topic=topic, consumer_group=self._consumer_group
            )
            self._last_commit[topic] = g
        return g

    def on_batch_fetched(self, records_by_topic: dict[str, Iterable[_HasTimestamp]]) -> None:
        """Record the oldest in-flight event per topic in this fetch.

        `records_by_topic` maps topic name to that topic's records in the
        batch (across whatever partitions it holds). A topic absent from the
        dict, or mapped to an empty iterable, is reported as idle (age 0) —
        this is what keeps a quiet topic from being reported as stuck.
        """
        now_ms = time.time() * 1000.0
        for topic, gauge in self._oldest.items():
            records = records_by_topic.get(topic)
            if not records:
                gauge.set(0.0)
        for topic, records in records_by_topic.items():
            records = list(records)
            if not records:
                self._oldest_gauge(topic).set(0.0)
                continue
            timestamps = [ts for ts in (getattr(r, "timestamp", None) for r in records) if ts]
            if not timestamps:
                # Records exist but none carry a usable timestamp (e.g. a
                # test double, or a broker that never set one) — report
                # idle rather than raise, so a missing timestamp can never
                # turn into a crash or a false stuck signal.
                self._oldest_gauge(topic).set(0.0)
                continue
            oldest_ts = min(timestamps)
            age = max(0.0, (now_ms - oldest_ts) / 1000.0)
            self._oldest_gauge(topic).set(age)

    def on_commit(self, topics: Iterable[str]) -> None:
        """Call right after a successful offset commit covering `topics`.

        Clears the in-flight age (the batch that was stuck, if any, is now
        acknowledged) and stamps the last-successful-commit time.
        """
        now = time.time()
        for topic in topics:
            self._oldest_gauge(topic).set(0.0)
            self._commit_gauge(topic).set(now)
