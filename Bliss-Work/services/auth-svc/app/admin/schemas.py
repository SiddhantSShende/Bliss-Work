"""Validated request bodies for the admin API.

Response shapes are assembled from SQL mappings because they are mostly
aggregates; request bodies are Pydantic so FastAPI rejects malformed grants
before any database work happens.
"""
from __future__ import annotations

from datetime import datetime
from typing import Literal

from pydantic import BaseModel, Field, model_validator

Scope = Literal["user", "workspace", "module", "feature"]


class ExemptionCreate(BaseModel):
    scope: Scope
    userId: str | None = None
    workspaceId: str | None = None
    moduleKey: str | None = Field(default=None, max_length=120)
    featureKey: str | None = Field(default=None, max_length=120)
    startsAt: datetime | None = None
    expiresAt: datetime | None = None
    usageLimit: int | None = Field(default=None, gt=0)
    reason: str = Field(min_length=3, max_length=2000)
    # A permanent grant (no expiry) must be deliberate: the UI sends this only
    # after an explicit "permanent" confirmation.
    confirmPermanent: bool = False

    @model_validator(mode="after")
    def _permanent_requires_confirmation(self) -> "ExemptionCreate":
        if self.expiresAt is None and not self.confirmPermanent:
            raise ValueError("a permanent exemption requires confirmPermanent=true")
        return self


class ExemptionRevoke(BaseModel):
    reason: str = Field(min_length=3, max_length=2000)


class AlertAction(BaseModel):
    note: str | None = Field(default=None, max_length=2000)


class AlertSettingsUpdate(BaseModel):
    values: dict[str, float] = Field(min_length=1, max_length=30)


class IntegrationUpdate(BaseModel):
    status: Literal["not_connected", "connected", "error"] | None = None
    accountLabel: str | None = Field(default=None, max_length=200)
    lastSyncError: str | None = Field(default=None, max_length=2000)
    setupHint: str | None = Field(default=None, max_length=2000)


class SettingsUpdate(BaseModel):
    values: dict[str, object] = Field(min_length=1, max_length=30)


class ExemptionCheckRequest(BaseModel):
    userId: str | None = None
    workspaceId: str | None = None
    moduleKey: str | None = None
    featureKey: str | None = None
    consume: bool = False

    @model_validator(mode="after")
    def _needs_a_target(self) -> "ExemptionCheckRequest":
        if not any((self.userId, self.workspaceId, self.moduleKey, self.featureKey)):
            raise ValueError("at least one of userId, workspaceId, moduleKey, featureKey is required")
        return self
