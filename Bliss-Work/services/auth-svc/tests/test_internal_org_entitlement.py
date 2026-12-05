"""GET /internal/v1/orgs/{org_id}/entitlement — what messaging-svc's external-mail
worker asks to decide, without a JWT, whether an org is still entitled.

Unit-level (the SQL is a single join; its result handling is what matters here):
the engine is stood in for, the route function itself is real.
"""
from __future__ import annotations

from types import SimpleNamespace

import pytest
from fastapi import HTTPException

from app.authz_publish import SUSPENDED_STATES
from app.routes import internal as internal_routes

TOKEN = "t" * 32


class _Result:
    def __init__(self, row):
        self._row = row

    def first(self):
        return self._row


class _Conn:
    def __init__(self, row, seen):
        self._row, self._seen = row, seen

    async def __aenter__(self):
        return self

    async def __aexit__(self, *a):
        return False

    async def execute(self, stmt, params=None):
        self._seen.append(params)
        return _Result(self._row)


def _engine(row, seen):
    return SimpleNamespace(connect=lambda: _Conn(row, seen))


@pytest.fixture(autouse=True)
def _patch(monkeypatch):
    monkeypatch.setattr(internal_routes, "_INTERNAL_TOKEN", TOKEN)

    async def _noop(conn, org_id):  # RLS scoping is exercised by the integration suite
        return None

    monkeypatch.setattr(internal_routes.service, "set_org_guc", _noop)

    async def _ent(conn, org_id):  # billing resolution is covered by the entitlement/billing suites
        return SimpleNamespace(subscription_type="TRIAL", access=True, status=SimpleNamespace(value="TRIAL_ACTIVE"))

    monkeypatch.setattr(internal_routes, "get_entitlement", _ent)


async def test_reports_plan_and_not_suspended(monkeypatch):
    seen: list = []
    monkeypatch.setattr(internal_routes, "engine", _engine(SimpleNamespace(plan="enterprise", subscription_status="PAID_ACTIVE"), seen))
    out = await internal_routes.internal_org_entitlement("org-1", x_internal_token=TOKEN)
    assert out == {"orgId": "org-1", "plan": "enterprise", "suspended": False,
                   "subscriptionType": "TRIAL", "access": True}
    assert seen == [{"o": "org-1"}]


@pytest.mark.parametrize("state", SUSPENDED_STATES)
async def test_every_suspension_state_reads_as_suspended(monkeypatch, state):
    monkeypatch.setattr(internal_routes, "engine", _engine(SimpleNamespace(plan="enterprise", subscription_status=state), []))
    out = await internal_routes.internal_org_entitlement("org-1", x_internal_token=TOKEN)
    assert out["suspended"] is True


async def test_missing_plan_and_missing_subscription_default_safely(monkeypatch):
    monkeypatch.setattr(internal_routes, "engine", _engine(SimpleNamespace(plan=None, subscription_status=None), []))
    out = await internal_routes.internal_org_entitlement("org-1", x_internal_token=TOKEN)
    assert out == {"orgId": "org-1", "plan": "free", "suspended": False,
                   "subscriptionType": "TRIAL", "access": True}


async def test_unknown_org_is_404_not_free(monkeypatch):
    monkeypatch.setattr(internal_routes, "engine", _engine(None, []))
    with pytest.raises(HTTPException) as e:
        await internal_routes.internal_org_entitlement("nope", x_internal_token=TOKEN)
    assert e.value.status_code == 404


@pytest.mark.parametrize("tok", ["", "wrong", TOKEN + "x"])
async def test_requires_the_internal_token(monkeypatch, tok):
    monkeypatch.setattr(internal_routes, "engine", _engine(SimpleNamespace(plan="enterprise", subscription_status=None), []))
    with pytest.raises(HTTPException) as e:
        await internal_routes.internal_org_entitlement("org-1", x_internal_token=tok)
    assert e.value.status_code == 401


@pytest.mark.parametrize("sub_type,access", [("PAID", True), ("COMPLIMENTARY", True), ("TRIAL", True), ("PAID", False)])
async def test_reports_the_billing_entitlement_not_the_retired_plan_label(monkeypatch, sub_type, access):
    """messaging-svc caps meeting length from these two keys; `plan` stays 'free'
    here (orgs.plan is retired) and must not influence them."""
    async def _ent(conn, org_id):
        return SimpleNamespace(subscription_type=sub_type, access=access, status=SimpleNamespace(value="ACTIVE" if access else "SUSPENDED"))

    monkeypatch.setattr(internal_routes, "get_entitlement", _ent)
    monkeypatch.setattr(internal_routes, "engine", _engine(SimpleNamespace(plan="free", subscription_status="ACTIVE"), []))
    out = await internal_routes.internal_org_entitlement("org-1", x_internal_token=TOKEN)
    assert out["plan"] == "free"
    assert out["subscriptionType"] == sub_type
    assert out["access"] is access
