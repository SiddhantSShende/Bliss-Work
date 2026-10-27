"""Unit tests for ``outbox_dlq``.

`payload_bytes` is pure and tested directly. `quarantine_oversize` and
`record_publish_failure` are tested against a fake connection that records the
statement + params it was called with — what matters here is that the right
SQL and params go out, not exercising real Postgres CASE/CTE semantics (those
are covered by the services' own DB-backed integration suites).
"""

from __future__ import annotations

from dataclasses import dataclass, field

from outbox_dlq import (
    MAX_PUBLISH_ATTEMPTS,
    MAX_PUBLISH_BYTES,
    OUTBOX_DEAD_LETTERED_TOTAL,
    REASON_OVERSIZE,
    REASON_POISON,
    payload_bytes,
    quarantine_oversize,
    record_publish_failure,
)


def _counter_value(service: str, reason: str) -> float:
    return OUTBOX_DEAD_LETTERED_TOTAL.labels(service=service, reason=reason)._value.get()


def test_payload_bytes_of_a_dict_measures_the_encoded_json():
    n = payload_bytes({"a": 1})
    assert n == len(b'{"a": 1}')


def test_payload_bytes_of_a_string_measures_utf8_encoding():
    assert payload_bytes("héllo") == len("héllo".encode("utf-8"))


def test_payload_bytes_of_bytes_is_passthrough():
    assert payload_bytes(b"\x00\x01\x02") == 3


@dataclass
class FakeResult:
    _row: tuple | None = None

    def first(self):
        return self._row


@dataclass
class FakeConn:
    calls: list[tuple] = field(default_factory=list)
    quarantined_count: int = 0

    async def execute(self, stmt, params):
        self.calls.append((stmt, params))
        return FakeResult(_row=(self.quarantined_count,))


async def test_quarantine_oversize_is_a_noop_for_an_empty_list():
    conn = FakeConn()
    n = await quarantine_oversize(conn, [], service="test-svc")
    assert n == 0
    assert conn.calls == []


async def test_quarantine_oversize_passes_ids_and_limit():
    conn = FakeConn()
    before = _counter_value("test-svc", REASON_OVERSIZE)
    n = await quarantine_oversize(conn, ["a", "b"], service="test-svc")
    assert n == 2
    (_, params), = conn.calls
    assert params == {"ids": ["a", "b"], "limit": MAX_PUBLISH_BYTES}
    assert _counter_value("test-svc", REASON_OVERSIZE) == before + 2


async def test_quarantine_oversize_empty_list_does_not_increment_the_metric():
    conn = FakeConn()
    before = _counter_value("test-svc", REASON_OVERSIZE)
    await quarantine_oversize(conn, [], service="test-svc")
    assert _counter_value("test-svc", REASON_OVERSIZE) == before


async def test_record_publish_failure_is_a_noop_for_an_empty_list():
    conn = FakeConn()
    n = await record_publish_failure(conn, [], RuntimeError("boom"), service="test-svc")
    assert n == 0
    assert conn.calls == []


async def test_record_publish_failure_truncates_the_reason_and_passes_max_attempts():
    conn = FakeConn(quarantined_count=1)
    long_reason = "x" * 1000
    before = _counter_value("test-svc", REASON_POISON)
    n = await record_publish_failure(conn, ["id-1"], RuntimeError(long_reason), service="test-svc")
    assert n == 1
    (_, params), = conn.calls
    assert params["ids"] == ["id-1"]
    assert params["max_attempts"] == MAX_PUBLISH_ATTEMPTS
    assert len(params["reason"]) == 500
    # Incremented once for the one row the fake DB reported as newly
    # dead-lettered — not once per retry attempt this call represents.
    assert _counter_value("test-svc", REASON_POISON) == before + 1


async def test_record_publish_failure_returns_zero_when_nothing_matched():
    conn = FakeConn(quarantined_count=0)
    before = _counter_value("test-svc", REASON_POISON)
    n = await record_publish_failure(conn, ["id-1"], RuntimeError("transient"), service="test-svc")
    assert n == 0
    # A retry that merely bumped publish_attempts (nothing newly
    # dead-lettered) must not move the counter — that would count every
    # failed attempt instead of the dead-letter outcome itself.
    assert _counter_value("test-svc", REASON_POISON) == before


async def test_quarantine_and_poison_reasons_are_tracked_as_separate_label_values():
    conn_oversize = FakeConn()
    conn_poison = FakeConn(quarantined_count=1)
    before_oversize = _counter_value("svc-x", REASON_OVERSIZE)
    before_poison = _counter_value("svc-x", REASON_POISON)
    await quarantine_oversize(conn_oversize, ["a"], service="svc-x")
    await record_publish_failure(conn_poison, ["b"], RuntimeError("boom"), service="svc-x")
    assert _counter_value("svc-x", REASON_OVERSIZE) == before_oversize + 1
    assert _counter_value("svc-x", REASON_POISON) == before_poison + 1
