"""Invite request/response DTOs matching the canonical TS contract."""
from __future__ import annotations

from pydantic import BaseModel, EmailStr, Field, field_validator

from .schemas_core import Role

# Bulk-invite batches are bounded server-side regardless of what the UI
# shows — see routes/invites_batch.py's module docstring.
MAX_BATCH_EMAILS = 500


class CreateInviteRequest(BaseModel):
    email: EmailStr
    role: Role


class CreateInviteBatchRequest(BaseModel):
    # Client-generated so a retried request (network blip, double-click) is
    # answered with the SAME result instead of re-processing — see
    # routes/invites_batch.py.
    batchId: str = Field(min_length=1, max_length=64)
    # Deliberately `str`, not `EmailStr`: a batch mixes good and bad addresses
    # by design (spec: 7 bad out of 100 must not block the other 93), and
    # pydantic would reject the WHOLE request on the first invalid item if
    # this were EmailStr. routes/invites_batch.py validates each one itself
    # and buckets a bad address into `failed` instead of 422-ing everyone.
    emails: list[str] = Field(min_length=1, max_length=MAX_BATCH_EMAILS)
    role: Role

    @field_validator("emails")
    @classmethod
    def _cap_length(cls, emails: list[str]) -> list[str]:
        # A pathological single "email" (megabytes of garbage) shouldn't ride
        # through to the per-item EmailStr check just to fail there — same
        # ceiling CreateInviteRequest.email gets for free from EmailStr itself.
        return [e[:320] for e in emails]


class InviteBatchItemFailure(BaseModel):
    email: str
    reason: str


class CreateInviteBatchResponse(BaseModel):
    batchId: str
    total: int
    invited: list[str]
    resentExistingInvite: list[str]
    skippedExistingMember: list[str]
    skippedDuplicateInBatch: list[str]
    failed: list[InviteBatchItemFailure]


class ParseInviteImportResponse(BaseModel):
    emails: list[str]
    ambiguousColumns: list[str] | None = None
    totalRowsSeen: int
    truncated: bool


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
    # Why a link is not usable (only when `valid` is false): "expired", "revoked", "accepted",
    # "superseded" (a newer invite replaced it) or "invalid" (no such link). Additive — a client that
    # ignores it keeps today's behaviour. The link IS the credential (256-bit random), so telling its
    # holder which of these applies leaks nothing a guesser could use.
    reason: str | None = None
