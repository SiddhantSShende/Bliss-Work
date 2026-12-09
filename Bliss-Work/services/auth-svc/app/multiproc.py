"""Opt-in multi-process serving for auth-svc (``WEB_CONCURRENCY`` > 1).

Duplicated in task-svc/app/multiproc.py on purpose (services stay independently deployable).

Why
---
One uvicorn process serves every request on one asyncio event loop, i.e. on one core, however many CPUs
the container may use: measured ceiling ~85-100 req/s per replica. ``uvicorn --workers N`` (it reads
``WEB_CONCURRENCY`` itself, so the container command does not change) puts N event loops on N cores. Three
things in this service assume ONE process per container and need handling first; this module does it.

1. **Metrics.** ``prometheus_client`` keeps metrics in process memory, so with N workers a scrape would
   return the numbers of whichever worker answered. Multiprocess mode writes every worker's metrics to files
   in one directory and ``/metrics`` merges them. The directory must be set before ``prometheus_client`` is
   imported, so ``prepare_env()`` runs from ``app/__init__.py``. Gauges declare how to merge (see
   ``overload.py``); workers that die leave "live" gauge files behind, which ``reap_dead_workers`` removes.
2. **Background workers.** The outbox poller, routing consumer, capacity reporter, authz reconcile loop and audit archive must not be
   multiplied by N inside one container (the pollers would hammer Postgres N times, the archive would export N times). ``is_leader()`` elects exactly one worker per container with an advisory
   file lock; only the leader starts them. If the leader dies, uvicorn starts a replacement and it takes
   the (released) lock.
3. **Per-process bounds.** Each worker has its own DB pool (5 + 5), admission bound and Argon2 gate, so a
   container with N workers has N times the capacity *and* N times the connection footprint. Size
   ``WEB_CONCURRENCY`` against Postgres ``max_connections`` (replicas x workers x pool).

With ``WEB_CONCURRENCY`` unset or 1 every function here is a no-op and behaviour is exactly as before.
"""
from __future__ import annotations

import asyncio
import fcntl
import os
import re
import shutil
import tempfile

_state_dir: str | None = None
_lock_fd: int | None = None
_leader: bool | None = None


def workers() -> int:
    try:
        return max(1, int(os.environ.get("WEB_CONCURRENCY", "1") or "1"))
    except ValueError:
        return 1


def multiprocess() -> bool:
    return workers() > 1


def _start_time(pid: int) -> str:
    """Process start time in clock ticks since boot (/proc/<pid>/stat field 22); "0" when unreadable."""
    try:
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        return "0"


def _parent_key() -> str:
    """Identifies the uvicorn supervisor (every worker's parent), unique per supervisor lifetime."""
    ppid = os.getppid()
    return f"{ppid}-{_start_time(ppid)}"


def _supervisor_alive(dirname: str) -> bool:
    """Is the supervisor named by a ``bliss-mp-<pid>-<starttime>`` directory still the SAME process?

    Pid liveness alone is not enough: when the container is restarted (not recreated) its /tmp survives and the new
    supervisor is PID 1 again, so every old ``bliss-mp-1-*`` directory looked alive and was never removed. The start
    time tells a reused pid from the original process."""
    parts = dirname.split("-")  # bliss-mp-<pid>-<start>
    if len(parts) < 3 or not parts[2].isdigit():
        return True  # not ours to judge
    pid = int(parts[2])
    if not _alive(pid):
        return False
    recorded = parts[3] if len(parts) > 3 else None
    return recorded is None or recorded == "0" or _start_time(pid) in ("0", recorded)


def prepare_env() -> None:
    """Point prometheus_client at a directory shared by this container's workers. Call before it is imported."""
    global _state_dir
    if not multiprocess() or _state_dir is not None:
        return
    root = os.environ.get("MULTIPROC_STATE_ROOT") or tempfile.gettempdir()
    key = _parent_key()
    _state_dir = os.path.join(root, f"bliss-mp-{key}")
    prom = os.path.join(_state_dir, "prom")
    os.makedirs(prom, exist_ok=True)
    os.environ["PROMETHEUS_MULTIPROC_DIR"] = prom
    # Remove state of supervisors that are gone (a container restart keeps /tmp; a crash can leave dirs).
    try:
        for name in os.listdir(root):
            if name.startswith("bliss-mp-") and name != f"bliss-mp-{key}":
                if not _supervisor_alive(name):
                    shutil.rmtree(os.path.join(root, name), ignore_errors=True)
    except OSError:
        pass


def _alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def is_leader() -> bool:
    """True in exactly one worker per container (always True with a single process)."""
    global _lock_fd, _leader
    if not multiprocess():
        return True
    if _leader is not None:
        return _leader
    if _state_dir is None:
        prepare_env()
    fd = os.open(os.path.join(_state_dir or tempfile.gettempdir(), "leader.lock"), os.O_CREAT | os.O_RDWR, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        os.close(fd)
        _leader = False
    else:
        _lock_fd = fd  # held for the life of the process; released by the kernel when it exits
        _leader = True
    return _leader


def reap_dead_workers() -> int:
    """Delete the "live" gauge files of workers that no longer exist; returns how many pids were reaped."""
    d = os.environ.get("PROMETHEUS_MULTIPROC_DIR")
    if not d or not os.path.isdir(d):
        return 0
    from prometheus_client import multiprocess as mp

    # Only "live" gauge files are removed by mark_process_dead; counters/histograms of a dead worker are kept
    # on purpose (their totals must not go backwards), so they must not make the pid look reapable again.
    pids = {int(m.group(1)) for f in os.listdir(d) if (m := re.fullmatch(r"gauge_live\w+_(\d+)\.db", f))}
    reaped = 0
    for pid in pids:
        if pid != os.getpid() and not _alive(pid):
            mp.mark_process_dead(pid)
            reaped += 1
    return reaped


async def reaper(stop: asyncio.Event, interval: float = 15.0) -> None:
    """Periodic ``reap_dead_workers`` for the life of a worker (a no-op loop is never started single-process)."""
    while not stop.is_set():
        try:
            await asyncio.wait_for(stop.wait(), interval)
        except asyncio.TimeoutError:
            try:
                reap_dead_workers()
            except Exception:  # noqa: BLE001 - housekeeping must never take a worker down
                pass
