"""Member/audit DTOs (admin + org-admin screens) matching the canonical TS contract."""
from __future__ import annotations

from typing import Literal

from pydantic import BaseModel

from .schemas_core import Role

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
