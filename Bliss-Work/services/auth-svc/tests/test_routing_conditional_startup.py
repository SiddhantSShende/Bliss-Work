"""The routing consumer is multi-site-only; the capacity reporter is not.

`place_org` (routing/placement.py) always reads this site's own row out of
`site_capacity` before placing an org — even with no peers configured — so the
capacity reporter's periodic publish must keep running regardless of
`site_endpoints`. The routing consumer, however, only applies events
replicated FROM a peer site: with `site_endpoints` empty there is no peer to
act on even if one arrived, so `main.py`'s lifespan starts it only when at
least one peer is configured (`settings.site_endpoint_map` non-empty).

Pure-logic tests: no real Kafka, no DB, no FastAPI app construction (importing
`app.main` pulls in the full middleware/router stack and its third-party deps,
which this sandbox does not have installed — see test_outbox_kafka_startup.py
for the same constraint). What's tested here is the gating predicate itself
(`settings.site_endpoint_map`) and that `RoutingConsumer`/`CapacityReporter`
start()/stop() remain independently safe to call or skip.
"""
from __future__ import annotations

import asyncio

import pytest

config_mod = pytest.importorskip(
    "app.config",
    reason="auth-svc deps not installed locally; CI installs requirements.txt.",
)
consumer_mod = pytest.importorskip(
    "app.routing.consumer",
    reason="auth-svc deps (aiokafka) not installed locally; CI installs requirements.txt.",
)
reporter_mod = pytest.importorskip(
    "app.routing.reporter",
    reason="auth-svc deps not installed locally; CI installs requirements.txt.",
)


def test_site_endpoint_map_empty_by_default():
    """The single-site default must gate the consumer off."""
    settings = config_mod.Settings(site_endpoints="")
    assert settings.site_endpoint_map == {}


def test_site_endpoint_map_non_empty_when_peers_configured():
    """A configured peer must gate the consumer on."""
    settings = config_mod.Settings(site_endpoints="site-b=https://b.example.com")
    assert settings.site_endpoint_map == {"site-b": "https://b.example.com"}


async def test_routing_consumer_start_stop_never_called_is_safe():
    """main.py's lifespan must be able to skip start() entirely (empty
    site_endpoints) and still call stop() safely on shutdown if it chose to —
    stop() on a never-started consumer must not raise."""
    consumer = consumer_mod.RoutingConsumer()
    await consumer.stop()  # never started; must be a no-op, not an error
    assert consumer._task is None


async def test_routing_consumer_start_then_stop_is_safe(monkeypatch):
    """When a peer IS configured, start() must still work and stop() must
    cleanly cancel the background task (unchanged multi-site behaviour)."""
    consumer = consumer_mod.RoutingConsumer()
    monkeypatch.setattr(consumer, "_run", lambda: asyncio.sleep(3600))

    await consumer.start()
    assert consumer._task is not None

    await consumer.stop()
    assert consumer._task is None


async def test_capacity_reporter_starts_regardless_of_site_endpoints(monkeypatch):
    """The reporter must start unconditionally — it is not gated by
    site_endpoints, because local placement depends on this site's own
    capacity row existing even with zero peers."""
    reporter = reporter_mod.CapacityReporter()
    monkeypatch.setattr(reporter, "_run", lambda: asyncio.sleep(3600))

    await reporter.start()
    assert reporter._task is not None

    await reporter.stop()
    assert reporter._task is None


async def test_capacity_reporter_stop_safe_when_never_started():
    reporter = reporter_mod.CapacityReporter()
    await reporter.stop()  # must not raise
    assert reporter._task is None
