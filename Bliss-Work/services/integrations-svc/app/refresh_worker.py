"""OAuth token-refresh worker.

Periodically refreshes OAuth access tokens (Gmail / Teams) before they
expire, using the stored refresh token, so long-lived connections keep working
without user interaction. A definitive refresh failure (e.g. the user revoked
access → invalid_grant) flips the connection to `status='error'` with a
`last_error`, which the UI surfaces so they can reconnect.

Runs in-process on the FastAPI lifespan (same shape as the outbox poller). Each
due connection is processed in its OWN transaction so one failure can't poison or
roll back the others.
"""
from __future__ import annotations

import asyncio

from sqlalchemy import text

from . import app_credentials  # noqa: F401 — re-exposed for rw_module.app_credentials monkeypatching
from .db import session, set_bypass_rls
from .logging_setup import log
from .refresh_token_ops import _persist_tokens, _refresh_one

_INTERVAL = 60.0  # seconds between sweeps
_WINDOW_MINUTES = 10  # refresh when the token expires within this window
_BATCH = 50
_CONCURRENCY = 5
_OAUTH_PROVIDERS = ("gmail", "teams")


class RefreshWorker:
    def __init__(self) -> None:
        self._task: asyncio.Task | None = None
        self._stop = asyncio.Event()

    async def start(self) -> None:
        self._stop.clear()
        self._task = asyncio.create_task(self._run(), name="oauth-refresh-worker")
        log.info("refresh_worker_started")

    async def stop(self) -> None:
        self._stop.set()
        if self._task is not None:
            try:
                await asyncio.wait_for(self._task, timeout=5.0)
            except asyncio.TimeoutError:
                self._task.cancel()
        log.info("refresh_worker_stopped")

    async def _run(self) -> None:
        while not self._stop.is_set():
            try:
                await self._refresh_due()
            except Exception:  # noqa: BLE001 — keep the worker alive
                log.exception("refresh_worker_error")
            try:
                await asyncio.wait_for(self._stop.wait(), timeout=_INTERVAL)
            except asyncio.TimeoutError:
                pass

    async def _refresh_due(self) -> None:
        # 1) Read the due batch in one short transaction, buffering the values.
        async with session() as db:
            await set_bypass_rls(db)  # cross-org worker
            rows = (
                await db.execute(
                    text(
                        """
                        SELECT id, org_id, provider, refresh_token_enc
                          FROM integration_connections
                         WHERE status = 'connected'
                           AND provider = ANY(:providers)
                           AND refresh_token_enc IS NOT NULL
                           AND token_expires_at IS NOT NULL
                           AND token_expires_at < now() + make_interval(mins => :win)
                           AND (refresh_next_attempt_at IS NULL OR refresh_next_attempt_at <= now())
                         ORDER BY token_expires_at ASC
                         LIMIT :lim
                        """
                    ),
                    {"providers": list(_OAUTH_PROVIDERS), "win": _WINDOW_MINUTES, "lim": _BATCH},
                )
            ).all()

        due = [(str(r.id), str(r.org_id), r.provider, bytes(r.refresh_token_enc)) for r in rows]
        if not due:
            return
        log.info("refresh_worker_due", count=len(due))

        # 2) Process each in its own transaction with a bounded number of
        # provider requests in flight. A failing row is deferred independently.
        semaphore = asyncio.Semaphore(_CONCURRENCY)

        async def refresh_one(row: tuple[str, str, str, bytes]) -> None:
            conn_id, org_id, provider, rt_enc = row
            async with semaphore:
                try:
                    await self._refresh_one(conn_id, org_id, provider, rt_enc)
                except Exception:  # noqa: BLE001 — one connection must not block the batch
                    log.exception("refresh_one_unexpected_error", connection_id=conn_id)
                    try:
                        await self._schedule_retry(conn_id)
                    except Exception:  # noqa: BLE001 — keep processing other rows
                        log.exception("refresh_retry_schedule_failed", connection_id=conn_id)

        await asyncio.gather(*(refresh_one(row) for row in due))

    async def _schedule_retry(self, conn_id: str) -> None:
        async with session() as db:
            await set_bypass_rls(db)
            await db.execute(
                text(
                    """
                    UPDATE integration_connections
                       SET refresh_failure_count = refresh_failure_count + 1,
                           refresh_next_attempt_at = now() + make_interval(
                               secs => LEAST(
                                   3600.0, 30.0 * power(2.0, LEAST(refresh_failure_count, 7))
                               )::double precision
                           ),
                           refresh_claimed_at = NULL,
                           updated_at = now()
                     WHERE id = :id AND status = 'connected'
                    """
                ),
                {"id": conn_id},
            )
            await db.commit()

    # Moved to refresh_token_ops.py; assigned here as methods (not just
    # delegating wrappers) so `RefreshWorker._refresh_one` /
    # `_persist_tokens` stay directly monkeypatchable and callable as
    # `worker._refresh_one(...)`, exactly as before the split.
    _refresh_one = _refresh_one
    _persist_tokens = _persist_tokens


worker = RefreshWorker()
