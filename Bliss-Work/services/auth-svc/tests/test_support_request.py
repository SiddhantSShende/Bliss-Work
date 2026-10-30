"""POST /auth/support must enqueue support.requested with a server-fixed
recipient (never client-supplied), the submitter's verified email as Reply-To
when available, and must not leak an unverified/absent email as Reply-To.

submit_support_request is an ordinary async function, not a FastAPI-wrapped
endpoint, so it's called directly here with a fake Principal/engine — no
TestClient or dependency overrides needed (same pattern as
test_update_me_theme_event.py).
"""
from __future__ import annotations

from unittest.mock import AsyncMock

import pytest

fastapi = pytest.importorskip("fastapi", reason="auth-svc deps not installed locally; CI installs requirements.txt.")

from app.routes import support as support_routes  # noqa: E402
from app.schemas_support import SupportRequest  # noqa: E402
from app.security.auth_dep import Principal  # noqa: E402


class _Conn:
    async def execute(self, *_a, **_k):
        return None


class _Ctx:
    async def __aenter__(self):
        return _Conn()

    async def __aexit__(self, *_exc):
        return False


class _Engine:
    def begin(self):
        return _Ctx()


def _principal() -> Principal:
    return Principal(user_id="u1", org_id="o1", roles=["member"], username="ada")


def _patch_common(monkeypatch, *, dto):
    monkeypatch.setattr(support_routes, "engine", _Engine())
    service = support_routes.service
    monkeypatch.setattr(service, "set_org_guc", AsyncMock())
    monkeypatch.setattr(service, "user_dto", AsyncMock(return_value=dto))
    enqueue = AsyncMock()
    monkeypatch.setattr(support_routes, "enqueue_event", enqueue)
    return enqueue


def _dto(*, email: str, verified: bool):
    from app.schemas import UserDTO

    return UserDTO(
        id="u1", orgId="o1", username="ada", displayName="Ada",
        email=email, roles=["member"], emailVerified=verified,
    )


@pytest.mark.asyncio
async def test_sets_reply_to_from_verified_email(monkeypatch):
    enqueue = _patch_common(monkeypatch, dto=_dto(email="ada@example.com", verified=True))

    result = await support_routes.submit_support_request(
        SupportRequest(message="it's broken"), principal=_principal()
    )

    assert "submitted" in result.message.lower()
    event = enqueue.await_args.kwargs["event"]
    assert event["type"] == "support.requested"
    assert event["replyTo"] == "ada@example.com"
    assert event["message"] == "it's broken"


@pytest.mark.asyncio
async def test_recipient_is_always_the_fixed_address_never_client_supplied(monkeypatch):
    enqueue = _patch_common(monkeypatch, dto=_dto(email="ada@example.com", verified=True))

    await support_routes.submit_support_request(
        SupportRequest(message="hi"), principal=_principal()
    )

    event = enqueue.await_args.kwargs["event"]
    assert event["recipient"] == support_routes.SUPPORT_RECIPIENT
    # SupportRequest has no recipient/to field at all — nothing to override with.
    assert not hasattr(SupportRequest(message="hi"), "recipient")
    assert not hasattr(SupportRequest(message="hi"), "to")


@pytest.mark.asyncio
async def test_unverified_email_is_not_used_as_reply_to(monkeypatch):
    enqueue = _patch_common(monkeypatch, dto=_dto(email="ada@example.com", verified=False))

    await support_routes.submit_support_request(
        SupportRequest(message="hi"), principal=_principal()
    )

    event = enqueue.await_args.kwargs["event"]
    assert event.get("replyTo") is None


@pytest.mark.asyncio
async def test_missing_user_dto_does_not_crash_and_omits_reply_to(monkeypatch):
    enqueue = _patch_common(monkeypatch, dto=None)

    await support_routes.submit_support_request(
        SupportRequest(message="hi"), principal=_principal()
    )

    event = enqueue.await_args.kwargs["event"]
    assert event.get("replyTo") is None


def test_message_length_bounds_are_validated():
    with pytest.raises(Exception):
        SupportRequest(message="")
    with pytest.raises(Exception):
        SupportRequest(message="x" * 4001)
    SupportRequest(message="x" * 4000)  # at the boundary: must not raise
