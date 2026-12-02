"""Compatibility with AEIV's REAL Razorpay-routing vectors.

STATUS ON THIS HOST: `razorpay-routing-vectors.json` (AEIV's checked-in contract fixture) is NOT in this repository, so
every test here SKIPS, loudly, with the reason below. Nothing in the repo may claim AEIV-contract compatibility until
these run green. Drop the file at tests/fixtures/aeiv/razorpay-routing-vectors.json (or point AEIV_ROUTING_VECTORS at it)
and they run unchanged.

The vectors' internal layout is not known to us, so the extraction is deliberately tolerant: every JSON object anywhere in
the file that looks like an event envelope (string `id`, string `type`, object `data`) is signed with the test key and
delivered through the real receiver. For each one the contract BlissWork can verify without knowing AEIV's field names is:
  * answered 200 and stored, never a 4xx/5xx that would make AEIV park it as dead;
  * if its `data` names Razorpay ids: forwarded to billing-svc exactly once, with the envelope id exactly as delivered;
  * if not: kept (never discarded), never forwarded;
  * redelivery changes nothing.
If a vector also states an expected outcome under one of the keys below it is asserted too.
"""
from __future__ import annotations

import json
import os
from pathlib import Path

import pytest

from app.billing.donation_hints import harvest_hints
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_billing_sync_job import job  # noqa: F401
from tests.integration.test_donation_flow import URL, bsvc  # noqa: F401

pytestmark = pytest.mark.integration
SKIP_REASON = "AEIV vectors not available on this host"
PATH = Path(os.environ.get("AEIV_ROUTING_VECTORS") or Path(__file__).resolve().parents[1] / "fixtures" / "aeiv" / "razorpay-routing-vectors.json")
_EXPECT_KEYS = ("blisswork_forwarded", "forwarded_to_blisswork", "expect_forward")


def _envelopes(node, out):
    if isinstance(node, dict):
        if isinstance(node.get("id"), str) and isinstance(node.get("type"), str) and isinstance(node.get("data"), dict):
            out.append(node)
        for v in node.values():
            _envelopes(v, out)
    elif isinstance(node, list):
        for v in node:
            _envelopes(v, out)
    return out


def _load():
    if not PATH.exists():
        pytest.skip(f"{SKIP_REASON}: {PATH} does not exist. AEIV's Razorpay-routing contract is UNVERIFIED here.")
    found = _envelopes(json.loads(PATH.read_text()), [])
    if not found:
        pytest.fail(f"{PATH} exists but contains no event-envelope-shaped objects (id/type/data): extraction needs updating")
    return found


def test_the_vectors_file_is_present_and_contains_envelopes():
    assert _load()


async def test_every_real_aeiv_envelope_is_accepted_stored_and_routed_correctly(bsvc):
    envelopes = _load()
    seen: set[str] = set()
    for env_ in envelopes:
        if env_["id"] in seen:
            continue
        seen.add(env_["id"])
        before = len(bsvc.bsvc.applied)
        raw, h = bsvc.sim.sign(env_)
        r = await bsvc.client.post(URL, content=raw, headers=h)
        assert r.status_code == 200, f"{env_['type']} ({env_['id']}) must be acknowledged, got {r.status_code}"
        row = (await bsvc.q("SELECT event_type, processing_status FROM billing_events WHERE event_id=:i", i=env_["id"]))[0]
        assert row["event_type"] == env_["type"][:100]
        hinted = not harvest_hints(env_["data"]).empty()
        sent = bsvc.bsvc.applied[before:]
        if env_["type"].startswith("subscription."):
            assert sent == []
        elif hinted:
            assert sent == [{"eventId": env_["id"], "eventType": env_["type"], "data": env_["data"]}], env_["type"]
        else:
            assert sent == [] and row["processing_status"] in ("stale", "conflict"), \
                f"{env_['type']} names no Razorpay id: it must be kept visibly, not forwarded and not dropped"
        for k in _EXPECT_KEYS:
            if k in env_:
                assert bool(sent) == bool(env_[k]), f"{env_['type']}: vector says {k}={env_[k]}"
        again = await bsvc.client.post(URL, content=raw, headers=bsvc.sim.sign(env_)[1])
        assert again.status_code == 200 and len(bsvc.bsvc.applied) == before + len(sent), "redelivery changes nothing"
