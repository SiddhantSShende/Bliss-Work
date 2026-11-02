"""DEK cache hit/miss metrics (Phase 5.6) — the hit-path half.

Miss-path (a real org_keys read + Unwrap) needs a real Postgres connection
and lives in auth-svc's integration suite
(tests/integration/test_dek_cache_metrics.py), the same split this package's
own test_crypto.py already uses for batch-decrypt vs. DEK-management tests.
This file only exercises paths that never touch `conn` — exactly like
test_crypto.py's `_seed_cache` pattern — so `conn=None` is a safe stand-in.

Skips cleanly if argon2/cryptography/prometheus_client aren't installed in a
bare interpreter (same convention as every other file in this directory).
"""
from __future__ import annotations

import asyncio
import os
import time

import pytest

crypto = pytest.importorskip(
    "crypto",
    reason="deps (argon2/cryptography/prometheus_client) not installed locally; CI installs requirements-dev.txt.",
)

from prometheus_client import generate_latest  # noqa: E402

SALT = "unit-test-salt-0123456789abcdef"
ORG_A = "00000000-0000-0000-0000-00000000000a"


def _kek():
    return crypto.DevKEKProvider("unit-test-passphrase", SALT.encode("utf-8"), 1)


def _cryptor():
    return crypto.Cryptor(_kek(), b"x" * 32)


def _counter_value(name: str) -> float:
    """Read a Counter's current total straight from the default registry's
    text exposition — avoids reaching into prometheus_client internals and
    matches what a real /metrics scrape would see."""
    body = generate_latest().decode("utf-8")
    total = 0.0
    for line in body.splitlines():
        if line.startswith(f"{name} "):
            total += float(line.rsplit(" ", 1)[1])
    return total


def _histogram_sample_count(name: str, outcome: str) -> float:
    body = generate_latest().decode("utf-8")
    prefix = f'{name}_count{{outcome="{outcome}"}} '
    for line in body.splitlines():
        if line.startswith(prefix):
            return float(line[len(prefix):])
    return 0.0


def test_current_dek_cache_hit_increments_hit_not_miss():
    c = _cryptor()
    dek = os.urandom(32)
    c._current[ORG_A] = (dek, 1, time.monotonic() + 300)  # pre-warm, like _seed_cache but for _current

    hits_before = _counter_value("dek_cache_hits_total")
    misses_before = _counter_value("dek_cache_misses_total")
    hist_before = _histogram_sample_count("dek_cache_lookup_duration_seconds", "hit")

    got_dek, got_version = asyncio.run(c._current_dek(None, ORG_A))

    assert got_dek == dek
    assert got_version == 1
    assert _counter_value("dek_cache_hits_total") == hits_before + 1
    assert _counter_value("dek_cache_misses_total") == misses_before  # unmoved
    assert _histogram_sample_count("dek_cache_lookup_duration_seconds", "hit") == hist_before + 1


def test_dek_for_version_cache_hit_increments_hit_not_miss():
    c = _cryptor()
    dek = os.urandom(32)
    c._dek_cache[(ORG_A, 3)] = (dek, time.monotonic() + 300)

    hits_before = _counter_value("dek_cache_hits_total")
    misses_before = _counter_value("dek_cache_misses_total")

    got = asyncio.run(c._dek_for_version(None, ORG_A, 3))

    assert got == dek
    assert _counter_value("dek_cache_hits_total") == hits_before + 1
    assert _counter_value("dek_cache_misses_total") == misses_before


def test_instrumentation_does_not_alter_returned_value_on_repeated_hits():
    """Calling the instrumented path many times must keep returning the
    SAME bytes — the metrics wrapper must be transparent."""
    c = _cryptor()
    dek = os.urandom(32)
    c._current[ORG_A] = (dek, 5, time.monotonic() + 300)

    results = [asyncio.run(c._current_dek(None, ORG_A)) for _ in range(5)]
    for got_dek, got_version in results:
        assert got_dek == dek
        assert got_version == 5


def test_provisional_hit_counts_as_a_hit_not_a_miss():
    """A DEK this same (fake) transaction generated a moment ago, not yet
    committed, resolves via _provisional_for — no org_keys read or Unwrap
    happens on that path either, so it must count as a hit."""
    import weakref

    class _FakeTxn:
        pass

    class _FakeConn:
        def __init__(self, txn):
            self.sync_connection = txn

    txn = _FakeTxn()
    conn = _FakeConn(txn)

    c = _cryptor()
    dek = os.urandom(32)
    c._provisional[ORG_A] = (weakref.ref(txn), dek, 9)

    hits_before = _counter_value("dek_cache_hits_total")
    misses_before = _counter_value("dek_cache_misses_total")

    got_dek, got_version = asyncio.run(c._current_dek(conn, ORG_A))

    assert got_dek == dek
    assert got_version == 9
    assert _counter_value("dek_cache_hits_total") == hits_before + 1
    assert _counter_value("dek_cache_misses_total") == misses_before
