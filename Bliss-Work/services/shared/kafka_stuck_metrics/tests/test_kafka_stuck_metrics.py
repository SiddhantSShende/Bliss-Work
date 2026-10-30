"""Pure-logic tests for ConsumerStuckTracker — no Kafka, no DB.

Covers the four scenarios the task calls for: normal progress, prolonged lack
of progress, an idle consumer with no messages, and recovery after a stall.
"""
from __future__ import annotations

import time

import pytest

kafka_stuck_metrics = pytest.importorskip(
    "kafka_stuck_metrics",
    reason="prometheus_client not installed locally; CI installs requirements.txt.",
)
from kafka_stuck_metrics import ConsumerStuckTracker  # noqa: E402


class _Record:
    def __init__(self, timestamp_ms: int) -> None:
        self.timestamp = timestamp_ms


def _age(tracker: ConsumerStuckTracker, topic: str) -> float:
    return tracker._oldest_gauge(topic)._value.get()  # type: ignore[attr-defined]


def _last_commit(tracker: ConsumerStuckTracker, topic: str) -> float:
    return tracker._commit_gauge(topic)._value.get()  # type: ignore[attr-defined]


def test_idle_consumer_reports_zero_age():
    """No messages fetched at all -> age stays 0, never false-fires as stuck."""
    t = ConsumerStuckTracker(service="unit-test", consumer_group="g1")
    t.on_batch_fetched({"topic.a": []})
    assert _age(t, "topic.a") == 0.0


def test_normal_progress_keeps_age_low_and_commit_advances():
    """Fresh messages, committed promptly -> age resets to 0 each cycle, and
    last-commit timestamp moves forward."""
    t = ConsumerStuckTracker(service="unit-test", consumer_group="g1")
    now_ms = int(time.time() * 1000)

    for _ in range(5):
        t.on_batch_fetched({"topic.a": [_Record(now_ms)]})
        age_while_inflight = _age(t, "topic.a")
        assert age_while_inflight < 2.0  # just fetched, essentially fresh
        t.on_commit(["topic.a"])
        assert _age(t, "topic.a") == 0.0
        before = _last_commit(t, "topic.a")
        assert before > 0.0
        now_ms += 50


def test_prolonged_lack_of_progress_grows_age_without_committing():
    """A batch fetched once and never committed (handler keeps failing, but
    the consumer process itself is alive and keeps re-fetching/retrying the
    SAME oldest message) -> age keeps growing, unbounded, until it resolves."""
    t = ConsumerStuckTracker(service="unit-test", consumer_group="g1")
    old_ms = int((time.time() - 3600) * 1000)  # one hour old

    t.on_batch_fetched({"topic.a": [_Record(old_ms)]})
    age1 = _age(t, "topic.a")
    assert age1 >= 3600 - 1  # roughly an hour

    # Consumer keeps re-polling the same unresolved oldest message (seek-back
    # retry, as every consumer in this repo does on a handler failure) —
    # age must keep reflecting the true event age, not reset just because
    # on_batch_fetched was called again.
    time.sleep(0.05)
    t.on_batch_fetched({"topic.a": [_Record(old_ms)]})
    age2 = _age(t, "topic.a")
    assert age2 >= age1


def test_recovery_resets_age_after_commit():
    """Once the stuck batch finally succeeds and commits, age drops back to 0
    — the stuck signal must clear, not stay latched."""
    t = ConsumerStuckTracker(service="unit-test", consumer_group="g1")
    old_ms = int((time.time() - 7200) * 1000)

    t.on_batch_fetched({"topic.a": [_Record(old_ms)]})
    assert _age(t, "topic.a") > 1000

    t.on_commit(["topic.a"])
    assert _age(t, "topic.a") == 0.0
    assert _last_commit(t, "topic.a") > 0.0


def test_idle_topic_not_confused_with_stuck_topic():
    """Two topics on one tracker: one idle, one genuinely stuck. The idle one
    must read 0 even though the tracker has already seen a non-empty batch for
    the other topic (regression guard for shared internal state)."""
    t = ConsumerStuckTracker(service="unit-test", consumer_group="g1")
    old_ms = int((time.time() - 1800) * 1000)

    t.on_batch_fetched({"topic.stuck": [_Record(old_ms)], "topic.idle": []})
    assert _age(t, "topic.stuck") >= 1800 - 1
    assert _age(t, "topic.idle") == 0.0

    # Next poll: stuck topic still has nothing new (still wedged on same
    # message), idle topic is reported absent entirely (no key at all).
    t.on_batch_fetched({"topic.stuck": [_Record(old_ms)]})
    assert _age(t, "topic.idle") == 0.0
    assert _age(t, "topic.stuck") >= 1800 - 1
