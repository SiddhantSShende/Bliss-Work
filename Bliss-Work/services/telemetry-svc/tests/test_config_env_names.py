"""Environment-variable names that control telemetry retention.

``Settings`` has no ``env_prefix``, so the variables are the upper-cased field
names: ``RAW_RETENTION_DAYS``, ``VISIBLE_WINDOW_DAYS``,
``INTERVAL_RETENTION_DAYS``, and ``DERIVED_INTERVAL_RETENTION_DAYS``.
``.env.prod.example`` used to ship ``TELEMETRY_RAW_RETENTION_DAYS``, which this
class silently ignores (``extra="ignore"``): an operator tightening retention by
editing that line changed nothing. These tests pin the real names and the
explicit defaults so that cannot regress unnoticed. Pure logic; no database.
"""
from __future__ import annotations

import pytest

config = pytest.importorskip(
    "app.config",
    reason="telemetry-svc deps (pydantic) not installed locally; CI installs requirements.txt.",
)
Settings = config.Settings

_NAMES = (
    "RAW_RETENTION_DAYS", "TELEMETRY_RAW_RETENTION_DAYS",
    "VISIBLE_WINDOW_DAYS", "TELEMETRY_VISIBLE_WINDOW_DAYS",
    "INTERVAL_RETENTION_DAYS", "TELEMETRY_INTERVAL_RETENTION_DAYS",
    "DERIVED_INTERVAL_RETENTION_DAYS", "TELEMETRY_DERIVED_INTERVAL_RETENTION_DAYS",
)


@pytest.fixture(autouse=True)
def _clean_env(monkeypatch):
    for n in _NAMES:
        monkeypatch.delenv(n, raising=False)


def test_defaults_are_explicit():
    s = Settings(_env_file=None)
    assert (
        s.raw_retention_days,
        s.visible_window_days,
        s.interval_retention_days,
        s.derived_interval_retention_days,
    ) == (90, 7, 90, 30)


def test_unprefixed_names_are_the_ones_read(monkeypatch):
    monkeypatch.setenv("RAW_RETENTION_DAYS", "30")
    monkeypatch.setenv("VISIBLE_WINDOW_DAYS", "14")
    monkeypatch.setenv("INTERVAL_RETENTION_DAYS", "45")
    monkeypatch.setenv("DERIVED_INTERVAL_RETENTION_DAYS", "20")
    s = Settings(_env_file=None)
    assert (
        s.raw_retention_days,
        s.visible_window_days,
        s.interval_retention_days,
        s.derived_interval_retention_days,
    ) == (30, 14, 45, 20)


@pytest.mark.parametrize("wrong", [
    "TELEMETRY_RAW_RETENTION_DAYS", "TELEMETRY_VISIBLE_WINDOW_DAYS", "TELEMETRY_INTERVAL_RETENTION_DAYS",
    "TELEMETRY_DERIVED_INTERVAL_RETENTION_DAYS",
])
def test_prefixed_names_are_ignored_not_honoured(monkeypatch, wrong):
    # If someone adds an env_prefix later, this fails loudly and the example file
    # and the operations docs must be updated together with it.
    monkeypatch.setenv(wrong, "1")
    s = Settings(_env_file=None)
    assert (
        s.raw_retention_days,
        s.visible_window_days,
        s.interval_retention_days,
        s.derived_interval_retention_days,
    ) == (90, 7, 90, 30)


@pytest.mark.parametrize(
    ("name", "value"),
    [
        ("INTERVAL_RETENTION_DAYS", "0"),
        ("DERIVED_INTERVAL_RETENTION_DAYS", "0"),
        ("DERIVED_INTERVAL_RETENTION_DAYS", "91"),
    ],
)
def test_retention_windows_reject_invalid_values(monkeypatch, name, value):
    from pydantic import ValidationError

    monkeypatch.setenv(name, value)
    with pytest.raises(ValidationError):
        Settings(_env_file=None)
