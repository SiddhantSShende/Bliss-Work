"""In-process counters exposed as Prometheus text exposition format.

No prometheus_client dependency: this sandbox's whole point is a minimal,
locked-down surface (see Dockerfile/docker-compose — dropped capabilities,
read-only rootfs, no other Python packages), so a new third-party dependency
here is a real cost, not a convenience. The exposition format for a few
counters and a histogram is small enough to hand-roll.

Only counts, codes and durations are recorded — never a filename, document
text, or anything from the converted bytes (same rule as server.py's _log).
"""
from __future__ import annotations

import threading
import time

_LOCK = threading.Lock()

# Bucket upper bounds in seconds, matching config.TIMEOUT_SECONDS' order of
# magnitude (90s worst case) plus the measured 2-33s range (config.py's
# docstring) at finer resolution.
_BUCKETS = (0.5, 1, 2, 5, 10, 15, 30, 60, 90, float("inf"))

_requests_total: dict[tuple[str, str], int] = {}
_duration_bucket_counts: dict[str, list[int]] = {}
_duration_sum: dict[str, float] = {}
_duration_count: dict[str, int] = {}
_in_progress = 0
_started_at = time.monotonic()


def record_request(kind: str, result: str, duration_seconds: float) -> None:
    global _in_progress
    with _LOCK:
        key = (kind, result)
        _requests_total[key] = _requests_total.get(key, 0) + 1

        buckets = _duration_bucket_counts.setdefault(kind, [0] * len(_BUCKETS))
        for i, upper in enumerate(_BUCKETS):
            if duration_seconds <= upper:
                buckets[i] += 1
        _duration_sum[kind] = _duration_sum.get(kind, 0.0) + duration_seconds
        _duration_count[kind] = _duration_count.get(kind, 0) + 1


def mark_in_progress(delta: int) -> None:
    global _in_progress
    with _LOCK:
        _in_progress += delta


def render() -> bytes:
    """Render current counters as Prometheus text exposition format 0.0.4."""
    lines: list[str] = []

    lines.append("# HELP doc_converter_requests_total Total convert requests, by document kind and result code.")
    lines.append("# TYPE doc_converter_requests_total counter")
    lines.append("# HELP doc_converter_jobs_in_progress Convert jobs currently holding a concurrency slot.")
    lines.append("# TYPE doc_converter_jobs_in_progress gauge")
    lines.append("# HELP doc_converter_request_duration_seconds Convert job wall-clock duration, by document kind.")
    lines.append("# TYPE doc_converter_request_duration_seconds histogram")
    lines.append("# HELP doc_converter_uptime_seconds Seconds since this process started.")
    lines.append("# TYPE doc_converter_uptime_seconds gauge")

    with _LOCK:
        for (kind, result), count in sorted(_requests_total.items()):
            lines.append(
                f'doc_converter_requests_total{{kind="{kind}",result="{result}"}} {count}'
            )

        lines.append(f"doc_converter_jobs_in_progress {_in_progress}")

        for kind, buckets in sorted(_duration_bucket_counts.items()):
            for upper, count in zip(_BUCKETS, buckets):
                le = "+Inf" if upper == float("inf") else str(upper)
                lines.append(
                    f'doc_converter_request_duration_seconds_bucket{{kind="{kind}",le="{le}"}} {count}'
                )
            lines.append(
                f'doc_converter_request_duration_seconds_sum{{kind="{kind}"}} {_duration_sum.get(kind, 0.0)}'
            )
            lines.append(
                f'doc_converter_request_duration_seconds_count{{kind="{kind}"}} {_duration_count.get(kind, 0)}'
            )

        lines.append(f"doc_converter_uptime_seconds {time.monotonic() - _started_at:.3f}")

    return ("\n".join(lines) + "\n").encode()
