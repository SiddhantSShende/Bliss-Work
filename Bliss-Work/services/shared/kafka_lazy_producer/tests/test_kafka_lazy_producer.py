"""Unit tests for LazyKafkaProducer — no real Kafka broker involved.

AIOKafkaProducer itself is monkeypatched with a small fake that records how it
was constructed and whether start()/stop() were called, so these assert the
connect-on-first-use and discard-on-failure behavior without a broker.
"""
from __future__ import annotations

import pytest

import kafka_lazy_producer
from kafka_lazy_producer import LazyKafkaProducer


class _FakeProducer:
    instances: list["_FakeProducer"] = []

    def __init__(self, **kwargs):
        self.kwargs = kwargs
        self.started = False
        self.stopped = False
        _FakeProducer.instances.append(self)

    async def start(self) -> None:
        self.started = True

    async def stop(self) -> None:
        self.stopped = True


class _FailingStartProducer(_FakeProducer):
    async def start(self) -> None:
        raise ConnectionError("broker unreachable")


@pytest.fixture(autouse=True)
def _reset_instances():
    _FakeProducer.instances = []
    yield
    _FakeProducer.instances = []


async def test_ensure_connects_on_first_call(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    producer = await lazy.ensure()
    assert producer.started is True
    assert len(_FakeProducer.instances) == 1


async def test_ensure_reuses_the_same_producer(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    first = await lazy.ensure()
    second = await lazy.ensure()
    assert first is second
    assert len(_FakeProducer.instances) == 1  # only ever constructed once


async def test_connected_callback_runs_once_per_producer_creation(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    connections: list[object] = []

    first = await lazy.ensure(on_connected=lambda: connections.append("connected"))
    second = await lazy.ensure(on_connected=lambda: connections.append("connected"))
    await lazy.stop()
    third = await lazy.ensure(on_connected=lambda: connections.append("connected"))

    assert first is second
    assert third is not first
    assert connections == ["connected", "connected"]


async def test_failed_start_discards_the_producer_and_propagates(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FailingStartProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    with pytest.raises(ConnectionError):
        await lazy.ensure()
    # The failed producer was stopped (cleanup), not left dangling.
    assert _FakeProducer.instances[0].stopped is True


async def test_next_ensure_after_a_failure_builds_a_fresh_producer(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FailingStartProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    with pytest.raises(ConnectionError):
        await lazy.ensure()

    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    producer = await lazy.ensure()
    assert producer.started is True
    assert len(_FakeProducer.instances) == 2  # the failed one, then a fresh one


async def test_stop_before_any_ensure_is_a_noop(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    await lazy.stop()  # must not raise
    assert _FakeProducer.instances == []


async def test_stop_after_connecting_stops_the_producer_and_clears_state(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    producer = await lazy.ensure()
    await lazy.stop()
    assert producer.stopped is True

    # Reconnecting after stop() builds a fresh producer, not the stopped one.
    next_producer = await lazy.ensure()
    assert next_producer is not producer
    assert len(_FakeProducer.instances) == 2


async def test_security_kwargs_and_serializers_are_passed_through(monkeypatch):
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    value_ser = lambda v: str(v).encode()
    key_ser = lambda k: k.encode() if k else None
    lazy = LazyKafkaProducer(
        bootstrap_servers="kafka:9092",
        security_kwargs={"security_protocol": "SASL_SSL"},
        value_serializer=value_ser,
        key_serializer=key_ser,
    )
    producer = await lazy.ensure()
    assert producer.kwargs["bootstrap_servers"] == "kafka:9092"
    assert producer.kwargs["security_protocol"] == "SASL_SSL"
    assert producer.kwargs["enable_idempotence"] is True
    assert producer.kwargs["acks"] == "all"
    assert producer.kwargs["value_serializer"] is value_ser
    assert producer.kwargs["key_serializer"] is key_ser


async def test_serializers_are_omitted_when_not_provided(monkeypatch):
    # auth-svc's use case: pre-encoded bytes, no serializer functions at all.
    monkeypatch.setattr(kafka_lazy_producer, "AIOKafkaProducer", _FakeProducer)
    lazy = LazyKafkaProducer(bootstrap_servers="kafka:9092", security_kwargs={})
    producer = await lazy.ensure()
    assert "value_serializer" not in producer.kwargs
    assert "key_serializer" not in producer.kwargs


# ── send_batch_and_wait: concurrency across keys, strict order within a key ──────────────────────────────────

import asyncio  # noqa: E402

from kafka_lazy_producer import NotAttempted, send_batch_and_wait, send_batch_stop_on_failure  # noqa: E402


class _Prod:
    def __init__(self, fail_values=(), delay=0.0):
        self.sent, self.fail_values, self.delay = [], set(fail_values), delay
        self.in_flight = self.max_in_flight = 0

    async def send_and_wait(self, topic, *, value, key, headers=None):
        self.in_flight += 1
        self.max_in_flight = max(self.max_in_flight, self.in_flight)
        await asyncio.sleep(self.delay)
        self.in_flight -= 1
        if value in self.fail_values:
            raise RuntimeError(f"broker refused {value}")
        self.sent.append((key, value))


def _recs(spec):
    return [{"topic": "t", "value": v, "key": k} for k, v in spec]


async def test_all_succeed_returns_none_per_record_in_input_order():
    p = _Prod()
    out = await send_batch_and_wait(p, _recs([("a", 1), ("b", 2), ("a", 3)]))
    assert out == [None, None, None]
    assert [v for k, v in p.sent if k == "a"] == [1, 3]          # per-key order preserved


async def test_a_failure_stops_that_keys_later_records_but_not_other_keys():
    p = _Prod(fail_values={1})
    out = await send_batch_and_wait(p, _recs([("a", 1), ("a", 2), ("b", 3)]))
    assert isinstance(out[0], RuntimeError)
    assert isinstance(out[1], NotAttempted)                       # a's tail is NOT sent: no inversion
    assert out[2] is None
    assert p.sent == [("b", 3)]


async def test_different_keys_are_sent_concurrently_same_key_serially():
    p = _Prod(delay=0.02)
    await send_batch_and_wait(p, _recs([(f"k{i}", i) for i in range(10)]))
    assert p.max_in_flight == 10
    p2 = _Prod(delay=0.02)
    await send_batch_and_wait(p2, _recs([("same", i) for i in range(10)]))
    assert p2.max_in_flight == 1


async def test_keyless_records_are_independent():
    p = _Prod(fail_values={1})
    out = await send_batch_and_wait(p, _recs([(None, 1), (None, 2)]))
    assert isinstance(out[0], RuntimeError) and out[1] is None


async def test_cancellation_is_not_swallowed():
    p = _Prod(delay=5)
    task = asyncio.ensure_future(send_batch_and_wait(p, _recs([("a", 1)])))
    await asyncio.sleep(0.01)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task


async def test_stop_on_failure_never_offers_anything_behind_the_failure():
    p = _Prod(fail_values={2})
    out = await send_batch_stop_on_failure(p, _recs([("a", 1), ("b", 2), ("c", 3), ("d", 4)]))
    assert out[0] is None and isinstance(out[1], RuntimeError)
    assert isinstance(out[2], NotAttempted) and isinstance(out[3], NotAttempted)
    assert p.sent == [("a", 1)]
