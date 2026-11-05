"""Member/audit DTOs (admin + org-admin screens) matching the canonical TS contract."""
from __future__ import annotations

from typing import Literal
from uuid import UUID

from pydantic import BaseModel, ConfigDict

from .schemas_core import Role
from .schemas_mfa import MfaStepUpRequest

# `removed` keeps the users row (messages, tasks, channel membership and audit
# entries all reference user_id — a hard delete would orphan every one of them)
# while revoking the membership. `suspended` is the reversible middle state.
MemberStatus = Literal["active", "suspended", "removed"]


class MemberDTO(BaseModel):
    """A member as the admin screen sees them: the directory fields plus the
    lifecycle state that `UserDTO` deliberately does not carry."""

    id: str
    username: str
    displayName: str
    email: str
    roles: list[Role]
    status: MemberStatus
    emailVerified: bool = True
    createdAt: str
    removedAt: str | None = None
    avatarUrl: str | None = None
    # True for the org's single Owner (orgs.owner_user_id). Informational — the
    # server re-derives it from the database on every mutation.
    isOwner: bool = False
    # Whether this member has completed MFA enrolment (a successor must, to
    # receive ownership). Admin-only roster field; the server re-checks the
    # database itself at transfer time.
    mfaEnrolled: bool = False


class AuditEntryDTO(BaseModel):
    id: str
    actorId: str | None = None
    action: str
    target: str | None = None
    meta: dict | None = None
    at: str


class AuditPage(BaseModel):
    """Keyset page over audit_log, newest first. `nextCursor` is the id to pass
    back as `before`; null means the caller has reached the first entry.

    `id`/`nextCursor` are the audit_log uuid (UUIDv7, time-ordered) as of
    migrations/0018_audit_log_uuid_id.sql — previously the bigserial id
    stringified as an int.
    """

    entries: list[AuditEntryDTO]
    nextCursor: str | None = None


class TransferOwnershipRequest(BaseModel):
    """POST /auth/org/ownership/transfer. `successorUserId` and `confirm` are
    deliberately lenient here (None / False rather than a 422) so the refusal is
    the domain error the client switches on — INVALID_OWNERSHIP_SUCCESSOR /
    OWNERSHIP_TRANSFER_FAILED — and so it is audited like any other refusal.
    `operationId` is client-generated per user intent: re-sending the same one
    after a timeout replays the original outcome instead of transferring twice.
    """

    model_config = ConfigDict(extra="forbid")

    successorUserId: str | None = None
    formerOwnerRole: Role
    confirm: bool = False
    operationId: UUID
    # Step-up by the CURRENT Owner: password + a live second factor, verified in
    # this request. Optional only so its absence is a domain error
    # (STEP_UP_REQUIRED) rather than a 422. Never stored, never audited, and
    # ignored when replaying an operation that already committed.
    stepUp: MfaStepUpRequest | None = None


class TransferOwnershipResponse(BaseModel):
    operationId: str
    organizationId: str
    previousOwnerId: str
    newOwnerId: str
    formerOwnerRole: Role
    # True when this was a replay of an operationId that had already committed.
    alreadyApplied: bool = False
