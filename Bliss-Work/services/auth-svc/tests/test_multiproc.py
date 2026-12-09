"""Opt-in multi-process serving (WEB_CONCURRENCY > 1): leader election, metrics merging, dead-worker reaping.

Workers are real subprocesses sharing this test process as their parent, exactly as uvicorn's workers share
their supervisor; nothing here needs Postgres, Redis or Kafka.
"""
from __future__ import annotations

import os
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

SERVICE_ROOT = Path(__file__).resolve().parents[1]


def _spawn(code: str, state_root: Path, **env) -> subprocess.Popen:
    e = dict(os.environ, WEB_CONCURRENCY="2", MULTIPROC_STATE_ROOT=str(state_root), PYTHONPATH=os.pathsep.join(
        [str(SERVICE_ROOT)] + [p for p in sys.path if p]))
    e.pop("PROMETHEUS_MULTIPROC_DIR", None)
    e.update({k: str(v) for k, v in env.items()})
    return subprocess.Popen([sys.executable, "-c", textwrap.dedent(code)], cwd=SERVICE_ROOT, env=e,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)


_LEADER = """
    import sys
    from app import multiproc
    print("LEADER" if multiproc.is_leader() else "FOLLOWER", flush=True)
    sys.stdin.read()          # stay alive until the test closes stdin / kills us
"""


def _role(p: subprocess.Popen) -> str:
    return p.stdout.readline().strip()


def _finish(*ps: subprocess.Popen) -> None:
    for p in ps:
        try:
            p.stdin.close()
        except Exception:
            pass
        try:
            p.wait(timeout=10)
        except subprocess.TimeoutExpired:
            p.kill()


def test_single_process_is_a_noop(monkeypatch):
    monkeypatch.delenv("WEB_CONCURRENCY", raising=False)
    monkeypatch.delenv("PROMETHEUS_MULTIPROC_DIR", raising=False)
    from app import multiproc

    assert multiproc.workers() == 1 and not multiproc.multiprocess()
    assert multiproc.is_leader() is True
    multiproc.prepare_env()
    assert "PROMETHEUS_MULTIPROC_DIR" not in os.environ
    assert multiproc.reap_dead_workers() == 0


@pytest.mark.parametrize("raw,expected", [("", 1), ("0", 1), ("-3", 1), ("abc", 1), ("1", 1), ("4", 4)])
def test_workers_parsing_is_safe(monkeypatch, raw, expected):
    from app import multiproc

    monkeypatch.setenv("WEB_CONCURRENCY", raw)
    assert multiproc.workers() == expected


def test_exactly_one_leader_and_takeover_when_it_dies(tmp_path):
    a, b = _spawn(_LEADER, tmp_path), _spawn(_LEADER, tmp_path)
    try:
        roles = {_role(a): a, _role(b): b}
        assert sorted(roles) == ["FOLLOWER", "LEADER"]
        leader = roles["LEADER"]
        leader.kill()          # SIGKILL: no cleanup runs, the kernel releases the lock
        leader.wait(timeout=10)
        c = _spawn(_LEADER, tmp_path)   # uvicorn's replacement worker
        try:
            assert _role(c) == "LEADER"
        finally:
            _finish(c)
    finally:
        _finish(a, b)


def test_leader_state_is_per_supervisor(tmp_path):
    """Another supervisor (different parent) has its own lock: two containers never share one."""
    holder = _spawn(_LEADER, tmp_path)
    try:
        assert _role(holder) == "LEADER"
        other = _spawn(
            """
            import subprocess, sys, os
            code = %r
            p = subprocess.Popen([sys.executable, "-c", code], stdout=subprocess.PIPE, stdin=subprocess.PIPE, text=True)
            print(p.stdout.readline().strip(), flush=True)
            p.stdin.close(); p.wait()
            """ % textwrap.dedent(_LEADER),
            tmp_path,
        )
        try:
            assert _role(other) == "LEADER"
        finally:
            _finish(other)
    finally:
        _finish(holder)


_METRICS = """
    import sys, os
    from app import multiproc
    from prometheus_client import Counter, Gauge, Histogram
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    c = Counter("t_requests_total", "x", ["svc"])
    live = Gauge("t_inflight", "x", multiprocess_mode="livesum")
    mx = Gauge("t_lag", "x", multiprocess_mode="livemax")
    h = Histogram("t_lat", "x", buckets=(0.1, 1))
    c.labels("a").inc(%(inc)d); live.set(%(live)d); mx.set(%(mx)s); h.observe(0.05)
    print("READY", flush=True)
    sys.stdin.read()
"""


def _collect(path: Path) -> dict[str, float]:
    from prometheus_client import CollectorRegistry
    from prometheus_client.multiprocess import MultiProcessCollector

    reg = CollectorRegistry()
    MultiProcessCollector(reg, path=str(path))
    return {s.name + str(sorted(s.labels.items())): s.value for m in reg.collect() for s in m.samples}


def _prom_dir(tmp_path: Path) -> Path:
    dirs = list(tmp_path.glob("bliss-mp-*/prom"))
    assert len(dirs) == 1, dirs
    return dirs[0]


def test_metrics_are_merged_across_workers_and_dead_workers_are_reaped(tmp_path, monkeypatch):
    w1 = _spawn(_METRICS % {"inc": 3, "live": 5, "mx": "0.4"}, tmp_path)
    w2 = _spawn(_METRICS % {"inc": 4, "live": 7, "mx": "0.9"}, tmp_path)
    try:
        assert w1.stdout.readline().strip() == "READY" and w2.stdout.readline().strip() == "READY"
        prom = _prom_dir(tmp_path)
        got = _collect(prom)
        assert got["t_requests_total[('svc', 'a')]"] == 7           # counters add
        assert got["t_inflight[]"] == 12                              # livesum adds the live workers
        assert got["t_lag[]"] == 0.9                                  # livemax takes the worst
        assert got["t_lat_count[]"] == 2                              # histograms add
        assert not any("pid" in k for k in got)                       # no per-worker series leak out

        w2.kill()
        w2.wait(timeout=10)
        monkeypatch.setenv("PROMETHEUS_MULTIPROC_DIR", str(prom))
        from app import multiproc

        # Before reaping, the dead worker's "live" gauge files would still be counted.
        assert multiproc.reap_dead_workers() == 1
        got = _collect(prom)
        assert got["t_inflight[]"] == 5 and got["t_lag[]"] == 0.4
        assert got["t_requests_total[('svc', 'a')]"] == 7           # counters keep history
        assert multiproc.reap_dead_workers() == 0                   # idempotent
    finally:
        _finish(w1, w2)


def test_stale_state_of_dead_supervisors_is_removed(tmp_path):
    from app import multiproc
    stale = tmp_path / "bliss-mp-999999-1"        # no such pid
    stale.mkdir()
    (stale / "leader.lock").write_text("")
    live = tmp_path / f"bliss-mp-{os.getpid()}-{multiproc._start_time(os.getpid())}"  # this (alive) process
    live.mkdir()
    p = _spawn("import app", tmp_path)
    p.wait(timeout=20)
    assert not stale.exists() and live.exists()


def test_state_of_a_restarted_container_is_removed_even_though_the_pid_is_reused(tmp_path):
    """After `docker restart` the new supervisor is PID 1 again; the old directory's pid is alive but it is a
    different process (different start time), so it is stale. Before this check these directories were never removed."""
    from app import multiproc
    me = os.getpid()
    stale = tmp_path / f"bliss-mp-{me}-1"                      # same pid, a start time that is not ours
    stale.mkdir()
    mine = tmp_path / f"bliss-mp-{me}-{multiproc._start_time(me)}"  # the genuine one
    mine.mkdir()
    legacy = tmp_path / f"bliss-mp-{me}"                       # no start time recorded: never judged
    legacy.mkdir()
    foreign = tmp_path / "bliss-mp-notapid-5"
    foreign.mkdir()
    assert multiproc._supervisor_alive(stale.name) is False
    assert multiproc._supervisor_alive(mine.name) is True
    assert multiproc._supervisor_alive(legacy.name) is True and multiproc._supervisor_alive(foreign.name) is True


def test_worker_gauges_declare_how_to_merge():
    """Every gauge a worker sets must declare a multiprocess mode, or every scrape grows a pid label."""
    from app import overload

    assert overload._INFLIGHT._multiprocess_mode == "livesum"
    assert overload._LAG._multiprocess_mode == "livemax"


def test_auth_gauges_declare_how_to_merge():
    from app import audit_archive, authz_publish
    from app.security import passwords

    assert passwords._ACTIVE._multiprocess_mode == "livesum" and passwords._QUEUED._multiprocess_mode == "livesum"
    for g in (audit_archive.ENABLED, audit_archive.LAG, audit_archive.LAST_SUCCESS, authz_publish.LAST_SUCCESS):
        assert g._multiprocess_mode == "livemax"
