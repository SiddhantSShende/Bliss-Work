"""May this person attribute activity to this task? Asked of task-svc, which owns tasks.

A task id inside an activity interval is a CLAIM made by a client. Storing it unchecked would let a
member attribute time to any task id they can guess — another organisation's, or one they have nothing to
do with — and put that task id into a record other people read. So before an interval that names a task is
stored, task-svc is asked whether this person, in this organisation, may attribute time to it
(task-svc `internal_attribution.py`: the task is in their org AND they are its allocator or a live assignee).

Outcomes, deliberately different:
  * allowed         → stored with the task.
  * not allowed     → stored as ordinary ACTIVE time WITHOUT the task, and reported back as
                      `unattributed`. The activity happened; the attribution is what is refused.
  * cannot be asked → TaskCheckUnavailable: the batch gets a transient 503, the client keeps it and
                      resends. Nothing is attributed unchecked and nothing is lost.
  * not configured  → nothing can be verified, so nothing is attributed (same as "not allowed"), and it is
                      logged. This is a deployment error to fix, not a mode to run in.

Answers are cached briefly: focus sessions are long and repeat the same few task ids.
"""
from __future__ import annotations

import time

import httpx

from .config import settings
from .logging_setup import log

_TIMEOUT_SECONDS = 3.0
_ALLOWED_TTL_S = 300.0
_DENIED_TTL_S = 60.0   # short: being assigned a task a minute ago should start working promptly
_CACHE_MAX = 5_000

_client: httpx.AsyncClient | None = None
_cache: dict[tuple[str, str, str], tuple[bool, float]] = {}


class TaskCheckUnavailable(RuntimeError):
    """task-svc could not be asked or did not answer sensibly."""


def _shared_client() -> httpx.AsyncClient:
    global _client
    if _client is None:
        _client = httpx.AsyncClient(timeout=_TIMEOUT_SECONDS)
    return _client


async def close_client() -> None:
    global _client
    if _client is not None:
        await _client.aclose()
        _client = None


def clear_cache() -> None:
    _cache.clear()


async def allowed_tasks(org_id: str, user_id: str, task_ids: set[str]) -> set[str]:
    """The subset of `task_ids` this person may attribute time to."""
    if not task_ids:
        return set()
    if not settings.task_internal_token:
        log.warning("task_attribution_unverifiable_no_token", tasks=len(task_ids))
        return set()
    now = time.monotonic()
    allowed: set[str] = set()
    ask: list[str] = []
    for t in task_ids:
        hit = _cache.get((org_id, user_id, t))
        if hit and hit[1] > now:
            if hit[0]:
                allowed.add(t)
        else:
            ask.append(t)
    if not ask:
        return allowed

    url = f"{settings.task_internal_base.rstrip('/')}/api/v1/internal/tasks/attribution"
    try:
        r = await _shared_client().post(
            url, json={"orgId": org_id, "userId": user_id, "taskIds": ask[:100]},
            headers={"X-Internal-Token": settings.task_internal_token},
        )
    except httpx.HTTPError as exc:
        raise TaskCheckUnavailable(f"task-svc unreachable: {type(exc).__name__}") from None
    if r.status_code != 200:
        raise TaskCheckUnavailable(f"task-svc answered {r.status_code}")
    try:
        granted = {str(x) for x in r.json()["allowed"]}
    except (ValueError, KeyError, TypeError):
        raise TaskCheckUnavailable("task-svc returned a malformed answer") from None

    if len(_cache) > _CACHE_MAX:
        _cache.clear()
    for t in ask[:100]:
        ok = t in granted
        _cache[(org_id, user_id, t)] = (ok, now + (_ALLOWED_TTL_S if ok else _DENIED_TTL_S))
        if ok:
            allowed.add(t)
    return allowed
