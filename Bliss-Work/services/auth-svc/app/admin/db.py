"""Read-only access to the databases that own admin analytics.

auth-svc owns the Super Admin credential, so the admin API lives here, but it
does not own the activity or billing data. Rather than copying those rows into
a fourth store (which would immediately drift), this module opens ONE lazy
read-only engine per source and reports a source as unavailable when the
database is missing, unmigrated, or unreachable.

That distinction is the whole point: a missing billing database must render as
"not deployed", not as a very convincing zero. Every caller checks
``source_status()`` before using a number from that source.
"""
from __future__ import annotations

import asyncio
import time
from dataclasses import dataclass
from typing import Literal

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncEngine, create_async_engine

from ..config import settings

SourceKind = Literal["telemetry", "billing"]

_CACHE_TTL_SECONDS = 30.0


@dataclass(frozen=True)
class SourceStatus:
    available: bool
    database: str
    reason: str | None = None
    checked_at: float = 0.0

    def as_dict(self) -> dict[str, object]:
        return {
            "available": self.available,
            "database": self.database,
            "reason": self.reason,
        }


def _make_engine(url: str, connect_args: dict[str, object]) -> AsyncEngine:
    return create_async_engine(
        url,
        pool_size=2,
        max_overflow=2,
        pool_pre_ping=True,
        pool_recycle=1800,
        connect_args=connect_args,
        hide_parameters=True,
    )


telemetry_engine: AsyncEngine = _make_engine(
    settings.admin_telemetry_sqlalchemy_url, settings.admin_telemetry_connect_args
)
billing_engine: AsyncEngine = _make_engine(
    settings.admin_billing_sqlalchemy_url, settings.admin_billing_connect_args
)

_STATUS: dict[str, SourceStatus] = {}
_STATUS_LOCK = asyncio.Lock()

_REQUIRED_TABLES: dict[SourceKind, tuple[str, ...]] = {
    "telemetry": ("activity_daily", "user_sessions"),
    "billing": ("credit_ledger", "billing_accounts", "credit_purchases", "org_membership_billing"),
}


def _engine_for(kind: SourceKind) -> AsyncEngine:
    return telemetry_engine if kind == "telemetry" else billing_engine


def _database_for(kind: SourceKind) -> str:
    return "telemetrydb" if kind == "telemetry" else "billingdb"


async def source_status(kind: SourceKind, *, force: bool = False) -> SourceStatus:
    """Probe a source, caching the result briefly.

    The probe checks the database AND the table the admin queries need. A
    database that exists but has never had its service's migrations applied is
    still unavailable for analytics — claiming otherwise would turn a missing
    table into a 500 on the dashboard instead of an honest empty state.
    """
    now = time.monotonic()
    cached = _STATUS.get(kind)
    if cached and not force and now - cached.checked_at < _CACHE_TTL_SECONDS:
        return cached

    async with _STATUS_LOCK:
        cached = _STATUS.get(kind)
        if cached and not force and now - cached.checked_at < _CACHE_TTL_SECONDS:
            return cached

        database = _database_for(kind)
        tables = _REQUIRED_TABLES[kind]
        try:
            async with _engine_for(kind).connect() as conn:
                table_checks = [
                    f"to_regclass(:table_{index}) IS NOT NULL"
                    for index in range(len(tables))
                ]
                present = await conn.scalar(
                    text("SELECT " + " AND ".join(table_checks)),
                    {f"table_{index}": f"public.{table}" for index, table in enumerate(tables)},
                )
            if not present:
                status = SourceStatus(
                    False,
                    database,
                    f"{database} is reachable but one or more required analytics tables are missing; "
                    "the owning service has not run its migrations",
                    now,
                )
            else:
                status = SourceStatus(True, database, None, now)
        except Exception:
            # Deliberately not logging the exception text here: asyncpg errors
            # can include the connection string. The reason is explicitly
            # operational, not a leaked credential.
            status = SourceStatus(
                False,
                database,
                f"{database} is not reachable or is not configured",
                now,
            )
        _STATUS[kind] = status
        return status


async def availability_snapshot() -> dict[str, object]:
    telemetry, billing = await asyncio.gather(
        source_status("telemetry"), source_status("billing")
    )
    return {
        "auth": {"available": True, "database": "authdb", "reason": None},
        "telemetry": telemetry.as_dict(),
        "billing": billing.as_dict(),
    }


async def dispose_engines() -> None:
    await telemetry_engine.dispose()
    await billing_engine.dispose()
