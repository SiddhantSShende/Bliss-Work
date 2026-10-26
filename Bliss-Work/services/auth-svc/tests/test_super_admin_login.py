from __future__ import annotations

import pytest
from fastapi import HTTPException

from app.config import settings
from app.routes import super_admin
from app.schemas import SuperAdminLoginRequest
from app.security.passwords import hash_password_async


@pytest.mark.asyncio
async def test_super_admin_login_accepts_helper_compatible_argon2id_hash(monkeypatch):
    email = "admin-test@example.com"
    password = "Generated-Only-For-This-Test-2026!x"
    password_hash = await hash_password_async(password)
    monkeypatch.setattr(settings, "super_admin_email", email)
    monkeypatch.setattr(settings, "super_admin_password_hash", password_hash)
    monkeypatch.setattr(
        super_admin,
        "mint_access_token",
        lambda **_kwargs: ("test-token", 3600),
    )

    response = await super_admin.super_admin_login(
        SuperAdminLoginRequest(email=email, password=password)
    )

    assert response.email == email
    assert response.accessToken == "test-token"
    assert response.expiresIn == 3600


@pytest.mark.asyncio
async def test_super_admin_login_rejects_wrong_password_for_same_hash(monkeypatch):
    email = "admin-test@example.com"
    password_hash = await hash_password_async("Generated-Only-For-This-Test-2026!x")
    monkeypatch.setattr(settings, "super_admin_email", email)
    monkeypatch.setattr(settings, "super_admin_password_hash", password_hash)
    monkeypatch.setattr(
        super_admin,
        "mint_access_token",
        lambda **_kwargs: ("test-token", 3600),
    )

    with pytest.raises(HTTPException) as error:
        await super_admin.super_admin_login(
            SuperAdminLoginRequest(
                email=email,
                password="Different-Only-For-This-Test-2026!x",
            )
        )

    assert error.value.status_code == 401
