"""ADMIN-001 regression: a CSV export must say when it was cut short.

Every /admin/v1/export/*.csv handler caps a single response at 5000 rows.
Before this fix, a platform with more rows than that got a CSV that looked
complete (valid header, valid rows, no error) with nothing telling the admin
data was missing. Pure logic, no database — the handlers themselves need a
live Postgres (see tests/integration/test_admin_success_paths.py), but the
header behaviour this fix adds lives entirely in `_csv_response` and is
exercised directly here.
"""
from __future__ import annotations

import pytest

pytest.importorskip("fastapi", reason="auth-svc deps not installed locally; CI installs requirements.txt.")
from app.admin.routes import _csv_response  # noqa: E402


def test_omits_total_headers_when_caller_does_not_pass_a_total():
    r = _csv_response("f.csv", ["a"], [["1"], ["2"]])
    assert "x-total-count" not in r.headers
    assert "x-export-truncated" not in r.headers


def test_marks_truncated_when_total_exceeds_the_rows_actually_returned():
    r = _csv_response("f.csv", ["a"], [["1"], ["2"]], total=5000)
    assert r.headers["x-total-count"] == "5000"
    assert r.headers["x-export-truncated"] == "true"


def test_marks_not_truncated_when_total_matches_the_rows_returned():
    r = _csv_response("f.csv", ["a"], [["1"], ["2"]], total=2)
    assert r.headers["x-total-count"] == "2"
    assert r.headers["x-export-truncated"] == "false"


def test_zero_rows_with_zero_total_is_not_truncated():
    r = _csv_response("f.csv", ["a"], [], total=0)
    assert r.headers["x-total-count"] == "0"
    assert r.headers["x-export-truncated"] == "false"
