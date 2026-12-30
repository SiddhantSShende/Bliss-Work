"""rollup_timezone reaches SQL text in the rollup/prune jobs, so Settings must reject anything but a plain IANA name."""
from __future__ import annotations

import pytest

config = pytest.importorskip(
    "app.config",
    reason="telemetry-svc deps (pydantic) not installed locally; CI installs requirements.txt.",
)
Settings = config.Settings
ValidationError = pytest.importorskip("pydantic").ValidationError


@pytest.mark.parametrize("tz", ["UTC", "Asia/Kolkata", "America/Argentina/Buenos_Aires", "Etc/GMT+5", "Etc/GMT-14"])
def test_valid_iana_names_are_accepted(tz):
    assert Settings(rollup_timezone=tz).rollup_timezone == tz


@pytest.mark.parametrize(
    "tz",
    [
        "UTC'; DROP TABLE user_sessions; --",
        "UTC' OR '1'='1",
        "Asia/Kolkata\n",
        "UTC) UNION SELECT 1 --",
        "",
        "a" * 65,
        "UTC;",
        "UTC\"",
    ],
)
def test_sql_metacharacters_and_malformed_values_fail_startup(tz):
    with pytest.raises(ValidationError):
        Settings(rollup_timezone=tz)
