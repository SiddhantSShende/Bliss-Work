"""Which client-reported beacon events may be stored, given the organisation's tracking switch (audit MSA-08).

No database, no network. This file pins the RULE: org tracking OFF must stop new capture (including the
Windows OS-level `app.focus` / `os.idle` events) while keeping the security / audit records.
"""
from __future__ import annotations

import pytest

from app.ingest import FILE_SECURITY_ACTIONS
from app.tracking import TrackingState, classify

ON = TrackingState(org_enabled=True)
OFF = TrackingState(org_enabled=False)
CLOSED = TrackingState()  # the fail-closed default (the switch could not be read)

CATEGORIES = ("app", "engagement", "security", "navigation", "site")


def test_the_default_state_is_fail_closed():
    assert CLOSED.org_enabled is False


@pytest.mark.parametrize("action", ["app.focus", "os.idle", "page.view", "task.opened"])
@pytest.mark.parametrize("category", CATEGORIES)
def test_org_on_stores_everything_as_before(action, category):
    assert classify(action, category, ON) == "store"


@pytest.mark.parametrize("state", [OFF, CLOSED])
@pytest.mark.parametrize("action", ["app.focus", "os.idle"])
@pytest.mark.parametrize("category", CATEGORIES)
def test_org_off_drops_windows_capture_events(state, action, category):
    assert classify(action, category, state) == "drop"


@pytest.mark.parametrize("state", [OFF, CLOSED])
@pytest.mark.parametrize("action", ["app.focus", "os.idle"])
def test_a_client_cannot_launder_capture_events_as_security(state, action):
    assert classify(action, "security", state) == "drop"


@pytest.mark.parametrize("state", [OFF, CLOSED])
def test_org_off_drops_other_engagement_events(state):
    assert classify("page.view", "navigation", state) == "drop"
    assert classify("task.opened", "engagement", state) == "drop"


@pytest.mark.parametrize("state", [OFF, CLOSED])
def test_org_off_keeps_security_records(state):
    assert classify("screenshot.attempted", "security", state) == "store"


@pytest.mark.parametrize("state", [OFF, CLOSED])
def test_org_off_keeps_only_the_security_row_of_a_file_audit_source(state):
    for action in FILE_SECURITY_ACTIONS:
        assert classify(action, "engagement", state) == "mirror_only"
