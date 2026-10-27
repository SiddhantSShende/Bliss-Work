"""Prometheus / Alertmanager reads for the admin monitoring page.

Every value here comes from an actual query against Prometheus or
Alertmanager, or is reported `available: false` with a reason — never a
fabricated or zero-filled number (same contract as common.metric/unavailable).
A service with no `http_requests_total`/`http_request_duration_seconds`
series (an infra exporter, or an instrumented service that simply hasn't
served traffic yet) shows those fields as unavailable, not zero.
"""
from __future__ import annotations

import asyncio
import time
from typing import Any

import httpx

from ..config import settings
from ..logging_config import log
from .common import metric

_TIMEOUT = httpx.Timeout(5.0, connect=2.0)

_RANGE_SECONDS = {"15m": 15 * 60, "1h": 3600, "6h": 6 * 3600, "24h": 24 * 3600}
_RANGE_STEP_SECONDS = {"15m": 15, "1h": 60, "6h": 300, "24h": 900}


async def _prom_get(path: str, params: dict[str, Any]) -> dict[str, Any] | None:
    if not settings.prometheus_url:
        return None
    url = f"{settings.prometheus_url}{path}"
    try:
        async with httpx.AsyncClient(timeout=_TIMEOUT) as client:
            resp = await client.get(url, params=params)
    except httpx.HTTPError as exc:
        log.warning("prometheus_query_failed", path=path, error=str(exc))
        return None
    if resp.status_code != 200:
        log.warning("prometheus_query_bad_status", path=path, status=resp.status_code)
        return None
    body = resp.json()
    if body.get("status") != "success":
        return None
    return body.get("data")


async def _alertmanager_get(path: str, params: dict[str, Any] | None = None) -> Any | None:
    if not settings.alertmanager_url:
        return None
    url = f"{settings.alertmanager_url}{path}"
    try:
        async with httpx.AsyncClient(timeout=_TIMEOUT) as client:
            resp = await client.get(url, params=params or {})
    except httpx.HTTPError as exc:
        log.warning("alertmanager_query_failed", path=path, error=str(exc))
        return None
    if resp.status_code != 200:
        log.warning("alertmanager_query_bad_status", path=path, status=resp.status_code)
        return None
    return resp.json()


async def _instant_vector(expr: str) -> list[dict[str, Any]] | None:
    data = await _prom_get("/api/v1/query", {"query": expr})
    if data is None:
        return None
    return data.get("result", [])


def _first_value(result: list[dict[str, Any]] | None) -> float | None:
    if not result:
        return None
    try:
        return float(result[0]["value"][1])
    except (KeyError, IndexError, ValueError, TypeError):
        return None


async def _targets() -> dict[str, Any]:
    """Prometheus scrape target health, grouped by job — one row per
    configured scrape job (see infra/observability/prometheus.yml)."""
    data = await _prom_get("/api/v1/targets", {"state": "any"})
    if data is None:
        return {"available": False, "reason": "prometheus unreachable", "jobs": []}
    jobs: dict[str, dict[str, Any]] = {}
    for t in data.get("activeTargets", []):
        job = t.get("labels", {}).get("job", "unknown")
        entry = jobs.setdefault(job, {"job": job, "targets": []})
        entry["targets"].append(
            {
                "instance": t.get("labels", {}).get("instance"),
                "health": t.get("health"),
                "lastScrape": t.get("lastScrape"),
                "lastError": t.get("lastError") or None,
            }
        )
    return {"available": True, "reason": None, "jobs": list(jobs.values())}


async def _rate_error_latency(job_selector: str) -> tuple[float | None, float | None, float | None]:
    req_rate = _first_value(
        await _instant_vector(f"sum(rate(http_requests_total{{{job_selector}}}[5m]))")
    )
    err_rate = _first_value(
        await _instant_vector(
            f'sum(rate(http_requests_total{{{job_selector}, status=~"5.."}}[5m]))'
        )
    )
    p99 = _first_value(
        await _instant_vector(
            "histogram_quantile(0.99, "
            f"sum(rate(http_request_duration_seconds_bucket{{{job_selector}}}[5m])) by (le))"
        )
    )
    return req_rate, err_rate, p99


def _error_pct(req_rate: float | None, err_rate: float | None) -> float | None:
    if req_rate is None or err_rate is None or req_rate <= 0:
        return None
    return round((err_rate / req_rate) * 100, 2)


async def overview() -> dict[str, Any]:
    target_data = await _targets()
    if not target_data["available"]:
        return target_data

    all_targets = [t for job in target_data["jobs"] for t in job["targets"]]
    healthy = sum(1 for t in all_targets if t["health"] == "up")
    total = len(all_targets)

    req_rate, err_rate, p99 = await _rate_error_latency('job!=""')
    error_pct = _error_pct(req_rate, err_rate)

    cpu = _first_value(
        await _instant_vector('sum(rate(container_cpu_usage_seconds_total{name!=""}[5m]))')
    )
    mem = _first_value(await _instant_vector('sum(container_memory_usage_bytes{name!=""})'))

    return {
        "available": True,
        "reason": None,
        "scrapeTargetsHealthy": healthy,
        "scrapeTargetsUnhealthy": total - healthy,
        "scrapeTargetsTotal": total,
        "requestRate": metric(
            req_rate, available=req_rate is not None,
            reason=None if req_rate is not None else "no instrumented services reporting",
            unit="req/s",
        ),
        "errorRatePct": metric(
            error_pct, available=error_pct is not None,
            reason=None if error_pct is not None else "no request metrics available",
            unit="%",
        ),
        "p99LatencySeconds": metric(
            p99, available=p99 is not None,
            reason=None if p99 is not None else "no latency histograms available",
            unit="s",
        ),
        "cpuCoresUsed": metric(
            cpu, available=cpu is not None,
            reason=None if cpu is not None else "cadvisor not reporting",
            unit="cores",
        ),
        "memoryBytesUsed": metric(
            mem, available=mem is not None,
            reason=None if mem is not None else "cadvisor not reporting",
            unit="bytes",
        ),
    }


async def service_table() -> dict[str, Any]:
    target_data = await _targets()
    if not target_data["available"]:
        return target_data

    rows: list[dict[str, Any]] = []
    for job_entry in target_data["jobs"]:
        job = job_entry["job"]
        up = [t for t in job_entry["targets"] if t["health"] == "up"]
        down = [t for t in job_entry["targets"] if t["health"] != "up"]
        scrapes = [t["lastScrape"] for t in job_entry["targets"] if t.get("lastScrape")]
        last_scrape = max(scrapes) if scrapes else None

        req_rate, err_rate, p99 = await _rate_error_latency(f'job="{job}"')
        error_pct = _error_pct(req_rate, err_rate)

        if not job_entry["targets"]:
            status = "unknown"
        elif not down:
            status = "healthy"
        elif up:
            status = "degraded"
        else:
            status = "down"

        rows.append(
            {
                "service": job,
                "status": status,
                "targetsUp": len(up),
                "targetsTotal": len(job_entry["targets"]),
                "lastScrape": last_scrape,
                "lastError": next((t["lastError"] for t in down if t["lastError"]), None),
                "requestRate": metric(
                    req_rate, available=req_rate is not None,
                    reason=None if req_rate is not None else "no http_requests_total series for this job",
                    unit="req/s",
                ),
                "errorRatePct": metric(
                    error_pct, available=error_pct is not None,
                    reason=None if error_pct is not None else "no http request metrics for this job",
                    unit="%",
                ),
                "p99LatencySeconds": metric(
                    p99, available=p99 is not None,
                    reason=None if p99 is not None else "no latency histogram for this job",
                    unit="s",
                ),
            }
        )
    rows.sort(key=lambda r: r["service"])
    return {"available": True, "reason": None, "services": rows}


_TIMESERIES_QUERIES = {
    "requestRate": 'sum(rate(http_requests_total[5m]))',
    "errorRate4xx": 'sum(rate(http_requests_total{status=~"4.."}[5m]))',
    "errorRate5xx": 'sum(rate(http_requests_total{status=~"5.."}[5m]))',
    "latencyP99Seconds": (
        "histogram_quantile(0.99, sum(rate(http_request_duration_seconds_bucket[5m])) by (le))"
    ),
    "cpuCoresUsed": 'sum(rate(container_cpu_usage_seconds_total{name!=""}[5m]))',
    "memoryBytesUsed": 'sum(container_memory_usage_bytes{name!=""})',
}


async def timeseries(range_key: str) -> dict[str, Any]:
    if range_key not in _RANGE_SECONDS:
        return {"available": False, "reason": f"unsupported range '{range_key}'", "range": range_key, "series": {}}

    end = time.time()
    start = end - _RANGE_SECONDS[range_key]
    step = _RANGE_STEP_SECONDS[range_key]

    keys = list(_TIMESERIES_QUERIES.keys())
    datasets = await asyncio.gather(
        *(
            _prom_get(
                "/api/v1/query_range",
                {"query": _TIMESERIES_QUERIES[key], "start": start, "end": end, "step": step},
            )
            for key in keys
        )
    )

    series: dict[str, Any] = {}
    for key, data in zip(keys, datasets):
        result = (data or {}).get("result") if data is not None else None
        if not result:
            series[key] = {"available": False, "reason": "no data for this range", "points": []}
            continue
        values = result[0].get("values", [])
        series[key] = {
            "available": True,
            "reason": None,
            "points": [{"t": int(v[0]), "value": float(v[1])} for v in values],
        }
    return {"available": True, "reason": None, "range": range_key, "series": series}


async def alerts() -> dict[str, Any]:
    data = await _alertmanager_get("/api/v2/alerts", {"active": "true"})
    if data is None:
        return {"available": False, "reason": "alertmanager unreachable", "alerts": []}
    out = []
    for a in data:
        labels = a.get("labels", {}) or {}
        annotations = a.get("annotations", {}) or {}
        out.append(
            {
                "name": labels.get("alertname", "unknown"),
                "severity": labels.get("severity", "unknown"),
                "service": labels.get("job") or labels.get("service"),
                "status": (a.get("status") or {}).get("state"),
                "startsAt": a.get("startsAt"),
                "summary": annotations.get("summary") or annotations.get("description"),
            }
        )
    out.sort(key=lambda a: a["startsAt"] or "", reverse=True)
    return {"available": True, "reason": None, "alerts": out}
