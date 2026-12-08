"""Regression tests: scripts/check-resource-policy.py must catch memory and CPU limit flags in the Python test sandbox
(tools/dev/python-svc-sandbox.sh), and that script must itself be clean. No Docker, no network, nothing is executed:
the checker only reads files, and the --no-compose path is used for the subprocess runs.
"""
from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
CHECKER = ROOT / "scripts" / "check-resource-policy.py"
SANDBOX = ROOT / "tools" / "dev" / "python-svc-sandbox.sh"

_spec = importlib.util.spec_from_file_location("check_resource_policy_under_test", CHECKER)
checker = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(checker)

D = "--"  # fixtures are assembled with this so no literal limit flag appears in THIS file (the checker scans scripts/)

# The four docker invocations of the sandbox that carried flags BEFORE they were removed (2026-12-07), flags verbatim.
ORIGINAL_FLAG_LINES = [
    f'  docker run --rm {D}memory 2g {D}memory-swap 2g -v "$REPO/services:/src:ro" -v "$SITE:/site" -w /tmp \\',
    f'docker run -d --name "$PG" --network "$NET" {D}memory 512m {D}memory-swap 512m {D}cpus 1 \\',
    f'docker run -d --name "$RD" --network "$NET" {D}memory 128m {D}memory-swap 128m {D}cpus 0.5 redis:7.4-alpine --save "" --appendonly no >/dev/null',
    f'docker run --rm --network "$NET" {D}memory 1g {D}memory-swap 1g {D}cpus 2 \\',
]


def scan_text(tmp_path: Path, text: str) -> list[str]:
    f = tmp_path / "sandbox-like.sh"
    f.write_text(text)
    return [h for h in checker.flag_scan([str(f)]) if h.startswith(str(f))]


def test_the_real_sandbox_script_is_scanned_and_has_no_limit_flags():
    assert SANDBOX in checker.scanned_files([]), "tools/dev must be inside the checker's scan paths (no directory exemption)"
    assert checker.FORBIDDEN.search(SANDBOX.read_text()) is None or all(
        ln.lstrip().startswith("#") for ln in SANDBOX.read_text().splitlines() if checker.FORBIDDEN.search(ln)
    )
    assert [h for h in checker.flag_scan([]) if h.startswith(str(SANDBOX))] == []


@pytest.mark.parametrize("line", ORIGINAL_FLAG_LINES)
def test_each_original_sandbox_invocation_is_flagged(tmp_path, line):
    assert len(scan_text(tmp_path, "#!/usr/bin/env bash\n" + line + "\n")) == 1


def test_the_original_sandbox_content_reports_every_memory_and_cpu_line(tmp_path):
    hits = scan_text(tmp_path, "\n".join(ORIGINAL_FLAG_LINES) + "\n")
    assert len(hits) == 4
    joined = "\n".join(hits)
    assert f"{D}memory " in joined and f"{D}memory-swap" in joined and f"{D}cpus " in joined


@pytest.mark.parametrize(
    "flag",
    ["memory 1g", "memory=1g", "memory-swap 2g", "memory-swap=2g", "cpus 2", "cpus=0.5", "pids-limit 64",
     "cpu-quota 50000", "cpu-shares 512", "cpu-period 100000"],
)
def test_every_limit_flag_form_is_caught_on_a_docker_run_line(tmp_path, flag):
    assert len(scan_text(tmp_path, f'docker run --rm --network "$NET" {D}{flag} img\n')) == 1


def test_memory_reservation_is_not_a_ceiling_and_stays_allowed(tmp_path):
    assert scan_text(tmp_path, f'docker run --rm {D}memory-reservation 256m img\n') == []


def test_a_commented_mention_is_not_a_hit_but_a_real_flag_after_it_is(tmp_path):
    assert scan_text(tmp_path, f'# docker run {D}memory 1g would be forbidden\n') == []
    assert len(scan_text(tmp_path, f'# comment\ndocker run {D}memory 1g img\n')) == 1


def _run_main(monkeypatch, capsys, scan_dir: Path):
    checker.results.clear()  # module-level accumulator: without this, a failure from one run leaks into the next
    monkeypatch.setattr(checker, "SCAN_PATHS", [scan_dir])
    monkeypatch.setattr(sys, "argv", ["check-resource-policy.py", "--no-compose"])
    rc = checker.main()
    return rc, capsys.readouterr().out


def test_the_checker_fails_and_names_the_file_for_a_sandbox_like_script(tmp_path, monkeypatch, capsys):
    (tmp_path / "sandbox-like.sh").write_text(f"docker run --rm {D}memory 1g {D}memory-swap 1g {D}cpus 2 img\n")
    rc, out = _run_main(monkeypatch, capsys, tmp_path)
    assert rc == 1
    assert "FAIL  deploy/pipeline tooling sets no CPU/memory/pid limit flags" in out and "sandbox-like.sh:1" in out


def test_the_same_checker_passes_when_the_script_has_no_limit_flags(tmp_path, monkeypatch, capsys):
    (tmp_path / "sandbox-like.sh").write_text('docker run --rm --network "$NET" img\n')
    rc, out = _run_main(monkeypatch, capsys, tmp_path)
    assert rc == 0 and "FAIL" not in out


# --- coverage: no configured directory is exempt, and both Python test runners are clean -----------------------------------

DEV_RUNNERS = [ROOT / "tools" / "dev" / "python-svc-sandbox.sh", ROOT / "tools" / "dev" / "python-test.sh"]


@pytest.mark.parametrize("runner", DEV_RUNNERS, ids=lambda p: p.name)
def test_both_python_test_runners_are_scanned_and_have_no_limit_flags(runner):
    assert runner in checker.scanned_files([])
    assert [h for h in checker.flag_scan([]) if h.startswith(str(runner))] == []


def test_every_configured_scan_directory_that_exists_is_actually_walked():
    scanned = checker.scanned_files([])
    for base in checker.SCAN_PATHS:
        if base.is_dir():
            assert any(base in f.parents for f in scanned), f"{base} is configured but contributes no file to the scan"
        elif base.exists():
            assert base in scanned


def test_a_flagged_script_is_caught_in_every_configured_directory_and_file(tmp_path, monkeypatch):
    """Rebuild each configured location under tmp_path (same relative name), put one flagged script in each, and
    require one hit per location: proves the walker and the suffix filter treat every configured directory alike."""
    rel_paths = []
    for base in checker.SCAN_PATHS:
        try:
            rel = base.relative_to(checker.REPO)
        except ValueError:
            rel = Path(base.name)
        rel_paths.append((base, rel))
    new_paths = []
    for base, rel in rel_paths:
        target = tmp_path / rel
        if base.is_dir() or not base.suffix and base.name not in ("Makefile", "Makefile.release", "Jenkinsfile"):
            target.mkdir(parents=True, exist_ok=True)
            (target / "flagged.sh").write_text(f"docker run {D}cpus 2 img\n")
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(f"docker run {D}memory 1g img\n")
        new_paths.append(target)
    monkeypatch.setattr(checker, "SCAN_PATHS", new_paths)
    hits = checker.flag_scan([])
    assert len(hits) == len(new_paths), hits
    for target in new_paths:
        assert any(h.startswith(str(target)) for h in hits), f"no hit under {target}"


@pytest.mark.parametrize("name", ["drop-in.conf", "vm.default", "run.mjs", "run.ts", "q.sql", "runbook.md", "unit.service", "noext", "x.tmpl"])
def test_the_scan_is_by_content_not_by_file_extension(tmp_path, monkeypatch, name):
    d = tmp_path / "scanned"
    d.mkdir()
    (d / name).write_text(f"docker run --rm {D}memory 1g img\n")
    (d / "image.bin").write_bytes(b"\0\1\2" + f"{D}memory 1g".encode())  # binary: not read, not a hit
    monkeypatch.setattr(checker, "SCAN_PATHS", [d])
    hits = checker.flag_scan([])
    assert len(hits) == 1 and hits[0].startswith(str(d / name))
