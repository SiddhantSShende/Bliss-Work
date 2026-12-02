"""Donation-hint recognition (pure). BlissWork-authored synthetic shapes: AEIV's real vectors are not available here."""
from __future__ import annotations

import json
import uuid
from pathlib import Path

import pytest

from app.billing.donation_hints import Hints, harvest_hints

DID = str(uuid.uuid4())
FIXTURES = Path(__file__).parent / "fixtures" / "aeiv"


def test_flat_ids_are_found_by_value_shape_not_by_key_name():
    h = harvest_hints({"anything": "order_ABCdef123456", "whatever": "pay_ABCdef123456", "x": {"y": "rfnd_ABCdef123456"},
                       "z": ["disp_ABCdef123456"], "donation_id": DID})
    assert (h.orders, h.payments, h.refunds, h.disputes, h.donations) == (
        ["order_ABCdef123456"], ["pay_ABCdef123456"], ["rfnd_ABCdef123456"], ["disp_ABCdef123456"], [DID])
    assert not h.empty()


def test_a_donation_id_counts_only_under_that_key_and_only_as_a_uuid():
    assert harvest_hints({"donation_id": "not-a-uuid"}).empty()
    assert harvest_hints({"other_key": DID}).empty()
    assert harvest_hints({"donation_id": DID.upper()}).donations == [DID]  # canonicalised


@pytest.mark.parametrize("value", ["order_", "order_abc", "pay_", "pay_a b c d e f", "rfnd_" + "x" * 41, "xorder_ABCdef123456",
                                   "order-ABCdef123456", "ORDER_ABCdef123456", 12345, None, True])
def test_things_that_are_not_razorpay_ids_are_not_hints(value):
    assert harvest_hints({"k": value}).empty()


def test_surrounding_whitespace_is_stripped_like_billing_svc_does():
    assert harvest_hints({"k": " order_ABCdef123456 "}).orders == ["order_ABCdef123456"]


def test_ids_buried_deeper_than_the_bound_are_not_found():
    node: object = "order_ABCdef123456"
    for _ in range(12):
        node = {"k": node}
    assert harvest_hints(node).empty()


def test_the_work_is_bounded_whatever_the_payload():
    wide = {"k": [f"order_{i:012d}" for i in range(5000)]}
    h = harvest_hints(wide)
    assert len(h.orders) == 8, "ids per kind are capped"
    big = {f"k{i}": {"v": "pay_ABCdef123456"} for i in range(10000)}
    assert harvest_hints(big).payments == ["pay_ABCdef123456"]
    assert harvest_hints("order_ABCdef123456" * 20).empty(), "over-long strings are skipped"


def test_non_dict_data_is_safe():
    for data in (None, [], "x", 5, [[], {}]):
        assert isinstance(harvest_hints(data), Hints) and harvest_hints(data).empty()


def test_every_synthetic_envelope_shape_is_recognised_and_the_decoys_are_not():
    doc = json.loads((FIXTURES / "synthetic_envelopes.json").read_text())
    assert doc["_synthetic"] is True and "NOT AEIV" in doc["_note"]
    assert [e["type"] for e in doc["envelopes"]] == [
        "synthetic.payment.captured", "synthetic.payment.failed", "synthetic.refund.processed",
        "synthetic.dispute.created", "synthetic.dispute.won", "synthetic.dispute.lost"]
    for e in doc["envelopes"]:
        assert set(e) == {"id", "type", "api_version", "created_at", "data"}
        assert not harvest_hints(e["data"]).empty(), e["type"]
    for e in doc["no_hint_envelopes"]:
        assert harvest_hints(e["data"]).empty(), e["type"]


def test_the_two_services_agree_on_the_rules():
    """billing-svc has its own copy (donation_contract.harvest_hints). The sources must not drift: compare the
    regular expressions and bounds textually when the sibling source is visible (it is not in the runtime image)."""
    sibling = Path(__file__).resolve().parents[2] / "billing-svc" / "app" / "donation_contract.py"
    if not sibling.exists():
        pytest.skip("billing-svc source not mounted next to auth-svc")
    src = sibling.read_text()
    for needle in (r'^order_[A-Za-z0-9]{6,40}$', r'^pay_[A-Za-z0-9]{6,40}$', r'^rfnd_[A-Za-z0-9]{6,40}$',
                   r'^disp_[A-Za-z0-9]{6,40}$', "_MAX_DEPTH = 8", "_MAX_NODES = 4000", "_MAX_PER_KIND = 8", "_MAX_STR = 128"):
        assert needle in src, needle
