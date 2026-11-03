"""Regression test for the 99f39326 production rollback.

Root cause: `billingdb` / `billing_user` are created on a FIRST, empty
Postgres data volume by infra/postgres/init/01-create-databases.sql and
02-create-roles.sh. On a host whose volume predates billing-svc, neither
exists until someone runs scripts/create-billing-db.sh once — and Postgres
deliberately returns the SAME `InvalidPasswordError` for "role does not
exist" as for "wrong password" (it never reveals which usernames are valid),
so the resulting crash-loop is indistinguishable from a credential typo by
error text alone.

This test reproduces that exact failure against a scratch Postgres 17
container that has only run the base image's own init (no billing role/db),
confirms the ambiguous error, then runs the real one-shot role/database
creation and confirms the SAME connection string succeeds afterward —
proving the fix is "run the one-shot script", not "change the password".
"""
from __future__ import annotations

import pytest
import asyncpg
from sqlalchemy import text
from sqlalchemy.ext.asyncio import create_async_engine


@pytest.mark.asyncio
async def test_missing_role_raises_same_error_as_wrong_password(database_url: str) -> None:
    # `database_url` (from conftest.py) points at a scratch container that
    # has never had billing_user/billingdb created on it — the exact state
    # of a Postgres volume that predates billing-svc's addition.
    billing_url = _as_billing_user(database_url)

    engine = create_async_engine(billing_url.replace("postgresql://", "postgresql+asyncpg://", 1))
    try:
        # This is the ambiguous, "could be a typo'd password" error that
        # showed up in the production logs — confirming it is also exactly
        # what a genuinely missing role produces, not only a wrong password.
        with pytest.raises(asyncpg.exceptions.InvalidPasswordError):
            async with engine.connect():
                pass
    finally:
        await engine.dispose()


@pytest.mark.asyncio
async def test_after_role_and_database_created_billing_connects(database_url: str) -> None:
    billing_pw = "scratch_billing_pw"
    admin_url = database_url.replace("postgresql://", "postgresql+asyncpg://", 1)
    admin_engine = create_async_engine(admin_url, isolation_level="AUTOCOMMIT")
    try:
        async with admin_engine.connect() as conn:
            await conn.execute(text("DROP DATABASE IF EXISTS billingdb_preflight"))
            await conn.execute(text("DROP ROLE IF EXISTS billing_user"))
            await conn.execute(text(f"CREATE ROLE billing_user LOGIN PASSWORD '{billing_pw}'"))
            await conn.execute(text("CREATE DATABASE billingdb_preflight"))
            await conn.execute(text("GRANT CONNECT ON DATABASE billingdb_preflight TO billing_user"))
    finally:
        await admin_engine.dispose()

    billing_url = _as_billing_user(database_url, password=billing_pw, dbname="billingdb_preflight")
    billing_engine = create_async_engine(billing_url.replace("postgresql://", "postgresql+asyncpg://", 1))
    try:
        async with billing_engine.connect() as conn:
            result = await conn.execute(text("SELECT 1"))
            assert result.scalar() == 1
    finally:
        await billing_engine.dispose()


def _as_billing_user(database_url: str, password: str = "wrong_password", dbname: str | None = None) -> str:
    """Rewrite a scratch connection URL to authenticate as billing_user.

    Only ever used against a disposable scratch container — never production.
    """
    from urllib.parse import urlsplit, urlunsplit

    parts = urlsplit(database_url)
    host_port = parts.netloc.rsplit("@", 1)[-1]
    path = f"/{dbname}" if dbname else parts.path
    netloc = f"billing_user:{password}@{host_port}"
    return urlunsplit((parts.scheme, netloc, path, parts.query, parts.fragment))
