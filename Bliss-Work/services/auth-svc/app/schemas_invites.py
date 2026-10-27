"""Invite request/response DTOs matching the canonical TS contract."""
from __future__ import annotations

from pydantic import BaseModel, EmailStr, Field

from .schemas_core import Role


class CreateInviteRequest(BaseModel):
    email: EmailStr
    role: Role


class AcceptInviteRequest(BaseModel):
    token: str = Field(min_length=1, max_length=512)
    password: str = Field(min_length=8, max_length=256)
    displayName: str = Field(min_length=1, max_length=80)
    username: str = Field(min_length=1, max_length=50)


class CreateInviteResponse(BaseModel):
    id: str


class InviteListItem(BaseModel):
    id: str
    email: str
    role: Role
    status: str
    expiresAt: str
    createdAt: str


class InviteVerifyResponse(BaseModel):
    email: str | None = None
    orgName: str | None = None
    valid: bool
