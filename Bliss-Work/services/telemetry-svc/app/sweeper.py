"""Closes sessions nobody said goodbye for.

Split out of `sessions.py`: a standalone background job, not part of the
request-time open/touch/close write path.
"""
from __future__ import annotations

import asyncio
import contextlib

from sqlalchemy import text

from .config import settings
from .db import session, set_bypass_rls
from .logging_setup import log

# Advisory-lock key for the session sweeper. An arbitrary constant; it only has
# to be stable across replicas and distinct from any other advisory lock this
# database takes. Postgres advisory locks share one keyspace per database, and
# telemetrydb is this service's alone, so a single literal is sufficient.
_SWEEP_LOCK = 0x7E1E_5E55


class Sweeper:
    """Closes sessions nobody said goodbye for.

    This is what resolves a killed tab, a crashed browser and a closed laptop
    lid — none of which send anything on the way out. `ended_at` is backdated to
    `last_seen_at`, not set to the sweep time, because the honest answer to "when
    did they go offline" is the last moment we heard from them; recording the
    sweep time would silently credit every user with up to one extra timeout
    window of online time, every single day.
    """

    def __init__(self) -> None:
        self._task: asyncio.Task | None = None
        self._stop = asyncio.Event()

    async def start(self) -> None:
        self._stop.clear()
        self._task = asyncio.create_task(self._run(), name="session-sweeper")
        log.info("sweeper_started", interval_s=settings.sweeper_interval_seconds)

    async def stop(self) -> None:
        self._stop.set()
        if self._task is not None:
            try:
                await asyncio.wait_for(self._task, timeout=5.0)
            except (asyncio.TimeoutError, asyncio.CancelledError):
                self._task.cancel()
        log.info("sweeper_stopped")

    async def _run(self) -> None:
        while not self._stop.is_set():
            with contextlib.suppress(asyncio.TimeoutError):
                await asyncio.wait_for(
                    self._stop.wait(), timeout=settings.sweeper_interval_seconds
                )
            if self._stop.is_set():
                return
            try:
                await self.sweep_once()
            except Exception:  # noqa: BLE001 — a bad sweep must not kill the loop
                log.exception("sweep_failed")

    async def sweep_once(self) -> int:
        async with session() as db:
            # Spans every org by definition, so it runs under bypass.
            await set_bypass_rls(db)

            # One sweeper at a time across the whole deployment.
            #
            # This loop is started unconditionally by every process, so N
            # replicas means N full scans of the open-session set every minute,
            # all contending on the same rows. The sweep is idempotent, so it
            # was never incorrect — just N times the work for one time the
            # result, on the table the ingest path is also writing to.
            #
            # try_ rather than plain advisory lock: a replica that loses the
            # race should skip this tick and try again in a minute, not queue up
            # behind the winner and then redo work that is already done.
            #
            # XACT-scoped, not session-scoped. A session-level lock leaks across
            # a pooled connection's next use and, under PgBouncer in transaction
            # mode, would be acquired on one backend and released on another —
            # which is to say, never released.
            got = await db.scalar(text("SELECT pg_try_advisory_xact_lock(:k)"), {"k": _SWEEP_LOCK})
            if not got:
                await db.rollback()
                return 0

            result = await db.execute(
                text(
                    """
                    UPDATE user_sessions
                       SET ended_at = last_seen_at, end_reason = 'timeout'
                     WHERE ended_at IS NULL
                       AND last_seen_at < now() - make_interval(secs => :ttl)
                    """
                ),
                {"ttl": settings.session_timeout_seconds},
            )
            await db.commit()
        if result.rowcount:
            log.info("sessions_swept", count=result.rowcount)
        return result.rowcount or 0


sweeper = Sweeper()
