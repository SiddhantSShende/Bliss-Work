"""Compatibility of the donation event plumbing with AEIV's REAL Razorpay-routing vectors.

The vectors file (AEIV's `razorpay-routing-vectors.json`) is NOT available on the BlissWork host, and this repo
must not invent AEIV's contract. So:
  * the data-driven test below LOADS `tests/fixtures/aeiv/razorpay-routing-vectors.json` the moment it is dropped in
    and checks every vector, and otherwise SKIPS LOUDLY (reason printed in the pytest summary);
  * the tests after it exercise `harvest_hints` on BlissWork-authored SYNTHETIC shapes only (never labelled AEIV's).
Expected vector format is documented in docs/operations/BLISSWORK_DONATION_DEPLOYMENT_PLAN.md (section "AEIV vectors") (a list of objects with an
`envelope` and, optionally, `expect: {orders, payments, refunds, disputes, donations}` -- lists of ids that must be found).
"""
from __future__ import annotations

import json
from pathlib import Path

import pytest

contract = pytest.importorskip("app.donation_contract", reason="billing-svc deps not installed")

VECTORS = Path(__file__).parent / "fixtures" / "aeiv" / "razorpay-routing-vectors.json"


@pytest.mark.skipif(not VECTORS.exists(), reason="AEIV razorpay-routing-vectors.json NOT AVAILABLE on this host: "
                    "real-contract compatibility is UNVERIFIED (see BLISSWORK_DONATION_TEST_REPORT.md)")
def test_every_real_aeiv_vector_yields_the_ids_it_names():
    doc = json.loads(VECTORS.read_text())
    vectors = doc["vectors"] if isinstance(doc, dict) and "vectors" in doc else doc
    assert vectors, "vectors file is empty"
    for v in vectors:
        env = v.get("envelope") or v.get("event") or v
        hints = contract.harvest_hints(env.get("data", env))
        for kind, want in (v.get("expect") or {}).items():
            assert set(want) <= set(getattr(hints, kind)), (v.get("name"), kind)


def test_harvest_finds_ids_wherever_they_sit_and_only_by_shape():
    h = contract.harvest_hints({"a": {"payment": {"entity": {"id": "pay_Abc123XYZ789", "order_id": "order_Abc123XYZ789"}}},
                                "refunds": [{"id": "rfnd_Abc123XYZ789"}], "d": {"dispute": "disp_Abc123XYZ789"},
                                "notes": {"donation_id": "0190aaaa-bbbb-7ccc-8ddd-eeeeffff0000"}})
    assert (h.orders, h.payments, h.refunds, h.disputes) == (["order_Abc123XYZ789"], ["pay_Abc123XYZ789"], ["rfnd_Abc123XYZ789"], ["disp_Abc123XYZ789"])
    assert h.donations == ["0190aaaa-bbbb-7ccc-8ddd-eeeeffff0000"]


@pytest.mark.parametrize("value", ["order_", "order_ab", "pay_has space1234", "payx_Abc123XYZ789", "ORDER_Abc123XYZ789",
                                   "order_" + "a" * 41, "x" * 200, 12345, None, ["order_"]])
def test_things_that_only_look_like_ids_are_not_hints(value):
    assert contract.harvest_hints({"k": value}).empty()


def test_a_donation_id_must_be_a_real_uuid_under_the_donation_key_only():
    assert contract.harvest_hints({"donation_id": "not-a-uuid"}).empty()
    assert contract.harvest_hints({"other": "0190aaaa-bbbb-7ccc-8ddd-eeeeffff0000"}).empty()


def test_hostile_payloads_are_bounded():
    deep: dict = {}
    cur = deep
    for _ in range(500):
        cur["x"] = {}
        cur = cur["x"]
    cur["pay"] = "pay_Abc123XYZ789"
    assert contract.harvest_hints(deep).empty(), "beyond the depth cap nothing is read"
    wide = {"l": [f"pay_Flood{n:08d}" for n in range(10_000)]}
    assert len(contract.harvest_hints(wide).payments) == 8


def test_order_notes_are_server_built_and_receipts_are_one_per_donation():
    n = contract.order_notes("0190aaaa-bbbb-7ccc-8ddd-eeeeffff0000", "org-1")
    assert n["source"] == "blisswork" and n["purpose"] == "donation" and len(n) <= 15
    r = contract.receipt_for("0190aaaa-bbbb-7ccc-8ddd-eeeeffff0000")
    assert len(r) <= 40 and r == contract.receipt_for("0190AAAA-BBBB-7CCC-8DDD-EEEEFFFF0000")
