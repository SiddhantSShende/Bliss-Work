"""Pool gauges in multiprocess mode (PROMETHEUS_MULTIPROC_DIR set): written by a sampler, not by callbacks.

A scrape-time callback is invisible to prometheus_client's file-based collector, so with several workers the
gauges would silently vanish. No database needed: an engine's pool object exists before any connection.
"""
from __future__ import annotations

import asyncio

import pytest

pytest.importorskip("sqlalchemy")
pytest.importorskip("asyncpg")

from sqlalchemy.ext.asyncio import create_async_engine  # noqa: E402

import db_pool_metrics as m  # noqa: E402


def _engine():
    return create_async_engine("postgresql+asyncpg://u:p@127.0.0.1:1/x", pool_size=5, max_overflow=5)


def test_multiprocess_mode_writes_values_instead_of_registering_callbacks(monkeypatch, tmp_path):
    monkeypatch.setenv("PROMETHEUS_MULTIPROC_DIR", str(tmp_path))
    monkeypatch.setattr(m, "_SAMPLED", [])
    eng = _engine()
    m.instrument_pool(eng, service="t-mp", pool="primary")
    cap = m.DB_POOL_MAX_CAPACITY.labels(service="t-mp", pool="primary")
    assert cap._value.get() == 10.0  # written immediately, not computed at scrape time
    assert m.DB_POOL_CHECKED_OUT.labels(service="t-mp", pool="primary")._value.get() == 0.0
    # Re-instrumenting the same pool does not duplicate the sampler entry.
    m.instrument_pool(eng, service="t-mp", pool="primary")
    assert len(m._SAMPLED) == 1


def test_gauges_declare_livesum():
    for g in (m.DB_POOL_CHECKED_OUT, m.DB_POOL_IDLE, m.DB_POOL_MAX_CAPACITY):
        assert g._multiprocess_mode == "livesum"


def test_sampler_stops_promptly_and_survives_a_failing_pool(monkeypatch):
    class Boom:
        def checkedout(self):
            raise RuntimeError("pool gone")

    monkeypatch.setattr(m, "_SAMPLED", [("t-mp", "x", Boom(), 0)])

    async def go():
        stop = asyncio.Event()
        task = asyncio.create_task(m.run_pool_sampler(stop, interval=0.01))
        await asyncio.sleep(0.05)
        assert not task.done()      # the exception was swallowed, the loop lives on
        stop.set()
        await asyncio.wait_for(task, 1)

    asyncio.run(go())


def test_single_process_mode_keeps_scrape_time_callbacks(monkeypatch):
    monkeypatch.delenv("PROMETHEUS_MULTIPROC_DIR", raising=False)
    monkeypatch.setattr(m, "_SAMPLED", [])
    m.instrument_pool(_engine(), service="t-sp", pool="primary")
    assert m._SAMPLED == []
    samples = {s.labels["service"]: s.value for mt in m.DB_POOL_MAX_CAPACITY.collect() for s in mt.samples}
    assert samples["t-sp"] == 10.0
