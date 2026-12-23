"""Request/response models for self-service account deletion (routes/account_deletion.py)."""
from __future__ import annotations

from typing import Literal

from pydantic import BaseModel, Field

# The phrase the person must type. Fixed ASCII (not translated) so the server can check it exactly and every locale shows
# the same literal; the surrounding sentence is localised by the client.
CONFIRMATION_PHRASE = "DELETE MY ACCOUNT"

BlockerReason = Literal[
    "owner_transfer_required",  # owner of a workspace that has other active members: transfer ownership first
    "last_admin",  # the only remaining admin of a workspace that has other active members: promote someone first
    "sole_member",  # the only active member of a workspace: delete the workspace first
    "workspace_deletion_pending",  # sole member of a workspace already scheduled for deletion: wait until it is purged
]


class DeleteAccountRequest(BaseModel):
    """Password always; plus a current second factor when ANY membership has MFA enrolled (the same step-up
    leaving an organisation uses); plus the typed phrase."""

    password: str = Field(min_length=1, max_length=256)
    totpCode: str | None = Field(default=None, min_length=6, max_length=10)
    backupCode: str | None = Field(default=None, min_length=1, max_length=32)
    confirmation: str = Field(min_length=1, max_length=64)


class AccountDeletionBlockerDTO(BaseModel):
    reason: BlockerReason
    orgId: str
    orgName: str


class AccountDeletionPreflightDTO(BaseModel):
    canDelete: bool
    mfaRequired: bool
    confirmationPhrase: str = CONFIRMATION_PHRASE
    blockers: list[AccountDeletionBlockerDTO] = []
