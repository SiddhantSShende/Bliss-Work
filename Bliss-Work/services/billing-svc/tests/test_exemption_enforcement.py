"""Unit tests for the billing side of exemption enforcement.

These deliberately do not need Postgres: the point is the decision order in
``debit_credits`` (retry before exemption, then a zero-delta ledger entry) and
the bounded failure behaviour of the auth-svc client.
"""
from __future__ import annotations

from types import SimpleNamespace

import httpx
import pytest

ORG = "11111111-1111-1111-1111-111111111111"
USER = "22222222-2222-2222-2222-222222222222"


@pytest.mark.asyncio
async def test_no_token_disables_check_without_network(monkeypatch):
    from app import exemptions

    monkeypatch.setattr(exemptions.settings, "auth_internal_token", "")

    class _MustNotBeCalled:
        def __init__(self, *args, **kwargs):
            raise AssertionError("network client must not be constructed")

    monkeypatch.setattr(exemptions.httpx, "AsyncClient", _MustNotBeCalled)
    assert await exemptions.check(workspace_id=ORG, module_key="tasks") is None


@pytest.mark.asyncio
async def test_check_sends_all_target_keys_and_consume(monkeypatch):
    from app import exemptions

    captured: dict[str, object] = {}

    class _Response:
        status_code = 200

        def json(self):
            return {"exempt": True, "exemption": {"id": "ex-1", "scope": "feature"}}

    class _Client:
        def __init__(self, *args, **kwargs):
            captured["base_url"] = kwargs.get("base_url")

        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            return False

        async def post(self, url, *, headers, json):
            captured["url"] = url
            captured["headers"] = headers
            captured["json"] = json
            return _Response()

    monkeypatch.setattr(exemptions.settings, "auth_internal_token", "internal-token")
    monkeypatch.setattr(exemptions.settings, "auth_internal_base", "http://auth-svc:8001")
    monkeypatch.setattr(exemptions.httpx, "AsyncClient", _Client)

    result = await exemptions.check(
        workspace_id=ORG,
        user_id=USER,
        module_key="tasks",
        feature_key="task.create",
        consume=True,
    )

    assert result == {"id": "ex-1", "scope": "feature"}
    assert captured["base_url"] == "http://auth-svc:8001"
    assert captured["url"] == "/internal/v1/admin/exemptions/check"
    assert captured["headers"] == {"X-Internal-Token": "internal-token"}
    assert captured["json"] == {
        "workspaceId": ORG,
        "userId": USER,
        "moduleKey": "tasks",
        "featureKey": "task.create",
        "consume": True,
    }


@pytest.mark.asyncio
async def test_check_fails_open_for_server_error_without_raising(monkeypatch):
    from app import exemptions

    class _Response:
        status_code = 503

        def json(self):
            return {}

    class _Client:
        def __init__(self, *args, **kwargs):
            pass

        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            return False

        async def post(self, *args, **kwargs):
            return _Response()

    monkeypatch.setattr(exemptions.settings, "auth_internal_token", "internal-token")
    monkeypatch.setattr(exemptions.httpx, "AsyncClient", _Client)

    assert await exemptions.check(workspace_id=ORG, module_key="tasks") is None


@pytest.mark.asyncio
async def test_check_fails_open_on_transport_error(monkeypatch):
    from app import exemptions

    class _Client:
        def __init__(self, *args, **kwargs):
            pass

        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            return False

        async def post(self, *args, **kwargs):
            raise httpx.ConnectError("auth-svc down")

    monkeypatch.setattr(exemptions.settings, "auth_internal_token", "internal-token")
    monkeypatch.setattr(exemptions.httpx, "AsyncClient", _Client)

    assert await exemptions.check(workspace_id=ORG, module_key="tasks") is None


@pytest.mark.asyncio
async def test_exempt_debit_writes_zero_delta_with_exemption_reference(monkeypatch):
    from app import ledger

    calls: dict[str, object] = {}
    sentinel = object()

    async def fake_check(**kwargs):
        calls["check"] = kwargs
        return {"id": "ex-1"}

    async def fake_apply(*args):
        calls["apply"] = args
        return sentinel

    async def no_existing(*args):
        return None

    async def no_idempotency_lock(*args):
        return None

    monkeypatch.setattr(ledger.exemptions, "check", fake_check)
    monkeypatch.setattr(ledger, "_apply_delta", fake_apply)
    monkeypatch.setattr(ledger, "_existing_entry", no_existing)
    monkeypatch.setattr(ledger, "_lock_debit_idempotency", no_idempotency_lock, raising=False)

    db = object()
    result = await ledger.debit_credits(
        db,
        ORG,
        7,
        "feature_usage",
        reference_type="task",
        reference_id="task-1",
        idempotency_key="debit-1",
        user_id=USER,
        module_key="tasks",
        feature_key="task.create",
    )

    assert result is sentinel
    assert calls["check"] == {
        "workspace_id": ORG,
        "user_id": USER,
        "module_key": "tasks",
        "feature_key": "task.create",
        "consume": True,
    }
    assert calls["apply"] == (db, ORG, 0, "exemption_applied", "exemption", "ex-1", "debit-1")


@pytest.mark.asyncio
async def test_retry_returns_existing_entry_before_consuming_exemption(monkeypatch):
    from app import ledger

    existing = object()
    order: list[str] = []

    async def fake_existing(*args):
        order.append("existing")
        return existing

    async def fake_check(**kwargs):
        order.append("exemption")
        return {"id": "ex-1"}

    async def fake_apply(*args):
        order.append("apply")
        return object()

    async def no_idempotency_lock(*args):
        order.append("lock")
        return None

    monkeypatch.setattr(ledger, "_existing_entry", fake_existing)
    monkeypatch.setattr(ledger.exemptions, "check", fake_check)
    monkeypatch.setattr(ledger, "_apply_delta", fake_apply)
    monkeypatch.setattr(ledger, "_lock_debit_idempotency", no_idempotency_lock, raising=False)

    db = object()
    result = await ledger.debit_credits(
        db,
        ORG,
        7,
        "feature_usage",
        idempotency_key="same-key",
        module_key="tasks",
    )

    assert result is existing
    assert order == ["lock", "existing"]


@pytest.mark.asyncio
async def test_non_exempt_debit_applies_full_negative_delta(monkeypatch):
    from app import ledger

    calls: dict[str, object] = {}
    sentinel = object()

    async def fake_check(**kwargs):
        calls["check"] = kwargs
        return None

    async def fake_apply(*args):
        calls["apply"] = args
        return sentinel

    async def no_existing(*args):
        return None

    monkeypatch.setattr(ledger.exemptions, "check", fake_check)
    monkeypatch.setattr(ledger, "_apply_delta", fake_apply)
    monkeypatch.setattr(ledger, "_existing_entry", no_existing)

    db = object()
    result = await ledger.debit_credits(db, ORG, 7, "feature_usage", module_key="tasks")

    assert result is sentinel
    assert calls["check"] == {
        "workspace_id": ORG,
        "user_id": None,
        "module_key": "tasks",
        "feature_key": None,
        "consume": True,
    }
    assert calls["apply"] == (db, ORG, -7, "feature_usage", None, None, None)


@pytest.mark.asyncio
async def test_debit_checks_workspace_exemption_without_user_or_module(monkeypatch):
    from app import ledger

    calls: dict[str, object] = {}
    sentinel = object()

    async def fake_check(**kwargs):
        calls["check"] = kwargs
        return None

    async def fake_apply(*args):
        calls["apply"] = args
        return sentinel

    async def no_existing(*args):
        return None

    db = object()
    monkeypatch.setattr(ledger.exemptions, "check", fake_check)
    monkeypatch.setattr(ledger, "_apply_delta", fake_apply)
    monkeypatch.setattr(ledger, "_existing_entry", no_existing)

    result = await ledger.debit_credits(db, ORG, 7, "feature_usage")

    assert result is sentinel
    assert calls["check"] == {
        "workspace_id": ORG,
        "user_id": None,
        "module_key": None,
        "feature_key": None,
        "consume": True,
    }
    assert calls["apply"] == (db, ORG, -7, "feature_usage", None, None, None)


@pytest.mark.asyncio
async def test_zero_debit_is_still_rejected(monkeypatch):
    from app import ledger

    with pytest.raises(ValueError):
        await ledger.debit_credits(SimpleNamespace(), ORG, 0, "bad")
