"""Cancellation while a batch is being published (Phase 6B criterion 3).

A worker cancelled mid-publish must hand its claim back at once WITHOUT charging an attempt, so a replacement publishes
immediately instead of waiting out the 30 s lease. Real Postgres; only the Kafka producer is a stand-in (it records the first
record and then never returns, as against a frozen broker)."""
from __future__ import annotations

import asyncio
import contextlib
import json
import uuid

import pytest
from sqlalchemy import text

from app.events import poller as poller_module
from app.events.poller import OutboxPoller

pytestmark = pytest.mark.integration


class _Hang:
    def __init__(self) -> None:
        self.sent: list[int] = []

    async def send_and_wait(self, topic, *, key, value, headers=None):
        self.sent.append(json.loads(value)['n'])
        await asyncio.sleep(3600)


class _Ok:
    def __init__(self) -> None:
        self.sent: list[int] = []

    async def send_and_wait(self, topic, *, key, value, headers=None):
        self.sent.append(json.loads(value)['n'])


@pytest.fixture
def make_poller(monkeypatch, sa_engine):
    monkeypatch.setattr(poller_module, "engine", sa_engine)

    def _make(producer):
        p = OutboxPoller()

        async def _ensure():
            return producer

        monkeypatch.setattr(p, "_ensure_producer", _ensure) if False else monkeypatch.setattr(p, "_ensure_producer", _ensure)
        return p

    return _make


@pytest.fixture
def _seed(sa_engine):
    async def _do(count: int) -> None:
        async with sa_engine.begin() as conn:
            await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
            await conn.execute(text("DELETE FROM outbox"))
            for n in range(count):
                await conn.execute(
                    text("INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES (:id, 'auth.events', 'k', "
                         "CAST(:payload AS jsonb), now() + make_interval(secs => :off))"),
                    {"id": str(uuid.uuid4()), "payload": json.dumps({"n": n}), "off": n},
                )
    return _do


@pytest.mark.asyncio
async def test_cancel_mid_publish_releases_the_claim_without_charging_an_attempt(_seed, make_poller, sa_engine):
    await _seed(5)
    hang = _Hang()
    victim = make_poller(hang)
    task = asyncio.create_task(victim._drain_once())
    for _ in range(100):
        if hang.sent:
            break
        await asyncio.sleep(0.05)
    assert hang.sent, "publish never started"
    task.cancel()
    with contextlib.suppress(asyncio.CancelledError):
        await task
    async with sa_engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        unpublished, leased, attempts = (await conn.execute(text(
            "SELECT count(*) FILTER (WHERE published_at IS NULL), count(*) FILTER (WHERE lease_owner IS NOT NULL AND published_at IS NULL), "
            "coalesce(max(publish_attempts),0) FROM outbox"))).one()
    assert (unpublished, leased, attempts) == (5, 0, 0), "claim must be released, uncharged"
    ok = _Ok()
    assert (await make_poller(ok)._drain_once()) in (5, None)
    assert ok.sent == [0, 1, 2, 3, 4], "replacement publishes everything in order immediately (no lease wait)"
