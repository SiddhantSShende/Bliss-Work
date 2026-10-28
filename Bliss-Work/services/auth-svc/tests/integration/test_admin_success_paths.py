"""Functional coverage for the admin API's real query logic.

Uses an ephemeral, migrated Postgres (testcontainers — never the shared dev
database) for authdb, with telemetry/billing forced deterministically
unavailable so these never depend on, or risk reading, the dev stack's real
telemetrydb/billingdb. A separate throwaway telemetrydb-shaped Postgres
exercises app/admin/telemetry.py's Android-attribution logic directly.
"""
from __future__ import annotations

import json

import pytest
from sqlalchemy import text

from conftest import admin_auth_header, admin_client

pytestmark = pytest.mark.asyncio


async def test_overview_with_empty_authdb_reports_zero_not_fabricated(
    super_admin_token, authdb_engine, force_telemetry_billing_unavailable, monkeypatch
):
    """An empty dev database must show real zeros, computed from the actual
    (empty) `registered_accounts` query — not a crash, and not a hardcoded
    placeholder number."""
    import app.admin.routes as admin_routes

    monkeypatch.setattr(admin_routes, "engine", authdb_engine)

    async with admin_client() as c:
        r = await c.get("/admin/v1/overview", headers=admin_auth_header(super_admin_token))
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["metrics"]["totalUsers"]["value"] == 0
    assert body["metrics"]["totalUsers"]["available"] is True


async def test_credits_with_billing_unavailable_reports_unavailable_not_zero(
    super_admin_token, authdb_engine, force_telemetry_billing_unavailable, monkeypatch
):
    """billingdb being unavailable must render as `available: false` with a
    reason — never as a convincing 0 that looks like real, empty data."""
    import app.admin.routes as admin_routes

    monkeypatch.setattr(admin_routes, "engine", authdb_engine)

    async with admin_client() as c:
        r = await c.get("/admin/v1/credits", headers=admin_auth_header(super_admin_token))
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["available"] is False
    assert body["reason"]
    assert body["summary"]["purchasedCredits"] is None
    assert body["summary"]["consumedCredits"] is None


async def test_platform_breakdown_marks_android_unavailable_never_fabricates_zero(
    telemetrydb_engine,
):
    """Direct test of app/admin/telemetry.py's query logic against a real,
    empty `user_sessions` table: Android must always come back as
    `available: False` / `users: None`, never a fabricated `0`."""
    from app.admin.common import resolve_range
    from app.admin.telemetry import platform_breakdown

    rng = resolve_range(None, None)
    async with telemetrydb_engine.connect() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        rows = await platform_breakdown(conn, rng, workspace_id=None)

    by_key = {row["key"]: row for row in rows}
    assert "android" in by_key
    android = by_key["android"]
    assert android["available"] is False
    assert android["users"] is None
    assert android["sessions"] is None
    assert android["reason"]
    # A real platform with a session would show up as a distinct, non-android
    # row — asserting the function doesn't invent one for an empty table.
    assert all(row["key"] != "android" or row is android for row in rows)


async def test_exemption_create_requires_valid_scope_target(super_admin_token, authdb_engine, monkeypatch):
    """A module exemption with no moduleKey is rejected with a clear 400,
    not a 500/stack trace, and never silently creates a malformed grant.
    `confirmPermanent: true` isolates this from the separate permanent-grant
    check covered by `test_exemption_create_permanent_without_confirmation_
    returns_422_not_500` below."""
    import app.admin.routes as admin_routes

    monkeypatch.setattr(admin_routes, "engine", authdb_engine)

    async with admin_client() as c:
        r = await c.post(
            "/admin/v1/exemptions",
            headers=admin_auth_header(super_admin_token),
            json={
                "scope": "module",
                "reason": "test exemption, no module key",
                "confirmPermanent": True,
            },
        )
    assert r.status_code == 400
    assert "module_key" in r.json()["error"]["message"]


async def test_exemption_create_permanent_without_confirmation_returns_422_not_500(super_admin_token):
    """Regression test for app/errors.py's `_validation_exception_handler`:
    a bare `ValueError` raised inside a pydantic `@model_validator` (here,
    ExemptionCreate's "permanent grant needs confirmPermanent" check) puts
    the raw exception object at `ctx["error"]` in `exc.errors()`. Before the
    fix, `_error_body`'s `fields` kept that `ctx` key, and json.dumps on a
    live ValueError crashed the handler itself — turning this exact,
    everyday validation mistake into an unhandled 500 instead of a clean
    422. No real database is touched: pydantic rejects the body before any
    handler/DB code runs."""
    async with admin_client() as c:
        r = await c.post(
            "/admin/v1/exemptions",
            headers=admin_auth_header(super_admin_token),
            json={
                "scope": "module",
                "moduleKey": "test-module",
                "reason": "a permanent grant with no expiry and no confirmation",
            },
        )
    assert r.status_code == 422, r.text
    body = r.json()
    assert body["error"]["code"] == "validation_error"
    assert "confirmPermanent" in json.dumps(body["error"]["details"])


async def test_exemption_create_writes_a_verifiable_audit_entry(super_admin_token, authdb_engine, monkeypatch):
    """A successful creation must leave a real, chained audit row behind —
    not just return 201 with no durable trace."""
    import app.admin.routes as admin_routes

    monkeypatch.setattr(admin_routes, "engine", authdb_engine)

    async with admin_client() as c:
        r = await c.post(
            "/admin/v1/exemptions",
            headers=admin_auth_header(super_admin_token),
            json={
                "scope": "module",
                "moduleKey": "test-module",
                "reason": "verifying the audit trail end to end",
                "confirmPermanent": True,
            },
        )
    assert r.status_code == 201, r.text
    created = r.json()
    assert created["scope"] == "module"

    async with authdb_engine.connect() as conn:
        row = (
            await conn.execute(
                text(
                    "SELECT action, target_type, target_id FROM admin_audit_log "
                    "WHERE action = 'exemption.created' ORDER BY seq DESC LIMIT 1"
                )
            )
        ).mappings().one()
    assert row["target_type"] == "exemption"
    assert row["target_id"] == str(created["id"])


async def test_exemption_create_invalid_body_returns_422_not_500(super_admin_token):
    """A reason below the 3-character minimum is a request-validation error
    (422, caught before any handler/DB code runs), not an unhandled crash."""
    async with admin_client() as c:
        r = await c.post(
            "/admin/v1/exemptions",
            headers=admin_auth_header(super_admin_token),
            json={"scope": "module", "moduleKey": "x", "reason": "no"},
        )
    assert r.status_code == 422
    assert r.json()["error"]["code"] == "validation_error"


async def test_db_unavailable_returns_safe_error_no_leak(super_admin_token, monkeypatch):
    """If authdb itself cannot be reached, the client must get the canonical
    safe 500 envelope — never a raw traceback or a connection string.

    `raise_app_exceptions=False` is required here: httpx's ASGITransport
    defaults to re-raising any exception that reaches the ASGI app (useful
    for every other test in this file, where a leak WOULD be a bug we want
    to see immediately) — here the app is expected to catch it itself via
    `register_exception_handlers`' generic `Exception` handler, and we want
    to see the HTTP response that produces, not the raw exception."""
    import app.admin.routes as admin_routes
    import httpx
    from app.main import app

    class _ExplodingEngine:
        def begin(self):
            raise RuntimeError(
                "connection to server at really-secret-host.internal:5432 failed: FATAL password authentication"
            )

    monkeypatch.setattr(admin_routes, "engine", _ExplodingEngine())

    transport = httpx.ASGITransport(app=app, raise_app_exceptions=False)
    async with httpx.AsyncClient(transport=transport, base_url="http://test") as c:
        r = await c.get("/admin/v1/overview", headers=admin_auth_header(super_admin_token))
    assert r.status_code == 500
    body = r.json()
    assert body["error"]["code"] == "internal_error"
    assert "really-secret-host" not in r.text
    assert "password" not in r.text.lower()
