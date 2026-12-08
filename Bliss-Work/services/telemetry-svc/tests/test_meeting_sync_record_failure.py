"""_record_failure must never raise into the roller, but a failed write must be logged."""
from __future__ import annotations

import asyncio

from structlog.testing import capture_logs

from app import meeting_sync


class _DbDown:
    async def __aenter__(self):
        raise RuntimeError("connection refused: secret-host")

    async def __aexit__(self, *exc):
        return False


def test_failed_failure_record_is_swallowed_but_logged(monkeypatch):
    monkeypatch.setattr(meeting_sync, "session", lambda: _DbDown())
    with capture_logs() as logs:
        asyncio.run(meeting_sync._record_failure("upstream 502"))  # must not raise
    events = [entry for entry in logs if entry["event"] == "meeting_sync_failure_record_failed"]
    assert len(events) == 1
    assert events[0]["log_level"] == "warning"
    # Only the exception TYPE is logged: the message can carry hostnames or credentials.
    assert events[0]["error"] == "RuntimeError"
    assert "secret-host" not in str(events)
