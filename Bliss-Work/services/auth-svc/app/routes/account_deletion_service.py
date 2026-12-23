"""Transaction body for self-service account deletion (Microsoft Store audit finding MSA-10).

What "delete my account" means here, in one sentence: the person's identity and every membership it holds are ANONYMISED
immediately, in a single transaction, and every session dies; the rows themselves stay because other people's messages,
tasks and audit entries point at them and must keep rendering as "Deleted user". There is deliberately NO grace window and
no deferred job — the organisation-deletion executor is not scheduled in production, so promising a later erasure would be
false. docs/legal/ACCOUNT_DELETION_BEHAVIOUR.md is the operational spec (what is erased, what is retained and why).

Ordering, and why:

  1. identity lock (members_service._lock_identity), then every affected org's admin lock in sorted org order — the same
     order leave_org_tx uses (identity -> org admins -> audit), extended over several orgs by sorting so two concurrent
     deletions / leaves cannot deadlock. All audit writes happen last, again in sorted order.
  2. an already-deleted identity answers success without re-checking anything (double submit / retry after a lost response).
  3. credentials BEFORE preconditions: a wrong password must count toward the identity lockout whatever else is true.
  4. preconditions (blockers) are decided from the database under the locks, never from the token.
  5. everything below runs in the one caller-owned transaction; any failure rolls the whole thing back.
"""
from __future__ import annotations

import secrets
from datetime import datetime, timedelta, timezone

from fastapi import HTTPException, status
from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .. import service
from crypto import cryptor
from ..dates import iso_z
from ..events.outbox import TOPIC_AUTH, build_event, enqueue_event
from ..schemas import MfaStepUpRequest
from ..schemas_account import (
    CONFIRMATION_PHRASE,
    AccountDeletionBlockerDTO,
    AccountDeletionPreflightDTO,
    DeleteAccountRequest,
)
from ..security.passwords import verify_password_async
from . import mfa_service, session_events
from .members_service import (
    _apply_status,
    _emit,
    _lock_identity,
    _lock_org_admins,
    require_live_member,
)

ACCOUNT_DELETION_BLOCKED = "ACCOUNT_DELETION_BLOCKED"
ACCOUNT_DELETION_MFA_REQUIRED = "ACCOUNT_DELETION_MFA_REQUIRED"
ACCOUNT_DELETION_CONFIRMATION = "ACCOUNT_DELETION_CONFIRMATION"
ACCOUNT_DELETION_NOT_ALLOWED = "ACCOUNT_DELETION_NOT_ALLOWED"

# What every directory/lookup shows for an anonymised member. Stored (encrypted, like any display name) rather than computed,
# so every existing read path renders it with no special case. Not translated: it is data, not UI chrome.
TOMBSTONE_DISPLAY_NAME = "Deleted user"
# The old address sits in the outbox row of the confirmation e-mail until that row is redacted (jobs/redact_expired_secrets
# removes `recipientEmail` once `expiresAt` has passed). One day is far longer than an e-mail worker is ever down for, and is
# the whole of the retention of the old address after the deletion.
NOTICE_TTL = timedelta(hours=24)
# argon2 `verify` raises InvalidHashError on this and password_verify() maps that to False: no password can ever match.
_UNUSABLE_HASH = "!account-deleted"
_LOCKED = "account temporarily locked due to failed attempts; try again later"

_MESSAGES = {
    "owner_transfer_required": (
        "You own the workspace \u201c{org}\u201d, which still has other members. Transfer ownership to another member first."
    ),
    "last_admin": (
        "You are the only remaining admin of the workspace \u201c{org}\u201d. Make another member an admin first."
    ),
    "sole_member": (
        "You are the only member of the workspace \u201c{org}\u201d. Delete that workspace first, then delete your account."
    ),
    "workspace_deletion_pending": (
        "The workspace \u201c{org}\u201d, of which you are the only member, is already scheduled for deletion. "
        "You can delete your account once that deletion has completed."
    ),
}


def blocked_error(blockers: list[AccountDeletionBlockerDTO]) -> HTTPException:
    first = blockers[0]
    return HTTPException(
        status.HTTP_409_CONFLICT,
        {
            "code": ACCOUNT_DELETION_BLOCKED,
            "message": _MESSAGES[first.reason].format(org=first.orgName),
            "reason": first.reason,
            "blockers": [b.model_dump() for b in blockers],
        },
    )


def _forbidden(code: str, message: str) -> HTTPException:
    return HTTPException(status.HTTP_403_FORBIDDEN, {"code": code, "message": message})


async def _identity_row(conn: AsyncConnection, iid: str, *, lock: bool):
    return (
        await conn.execute(
            text(
                "SELECT id, password_hash, failed_login_count, locked_until, deleted_at FROM identities "
                "WHERE id = :iid" + (" FOR UPDATE" if lock else "")
            ),
            {"iid": iid},
        )
    ).first()


async def _mfa_enrolled(conn: AsyncConnection, iid: str) -> bool:
    return (
        await conn.execute(
            text(
                "SELECT 1 FROM users WHERE identity_id = :iid AND mfa_enrolled AND mfa_totp_secret_enc IS NOT NULL LIMIT 1"
            ),
            {"iid": iid},
        )
    ).first() is not None


async def compute_blockers(conn: AsyncConnection, iid: str) -> list[AccountDeletionBlockerDTO]:
    """Every workspace in which this identity is ACTIVE and cannot simply leave. Cross-org: the caller must hold the trusted
    RLS bypass. A suspended or removed membership never blocks (it cannot be the one keeping a workspace running)."""
    rows = (
        await conn.execute(
            text(
                """
                SELECT u.id AS user_id, u.org_id, o.name AS org_name, o.owner_user_id, o.delete_requested_at,
                       (SELECT count(*) FROM users x
                         WHERE x.org_id = u.org_id AND x.status = 'active' AND x.id <> u.id) AS other_active,
                       EXISTS (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id
                                WHERE ur.user_id = u.id AND r.name = 'org_admin') AS is_admin,
                       (SELECT count(*) FROM users a
                          JOIN user_roles ur ON ur.user_id = a.id JOIN roles r ON r.id = ur.role_id
                         WHERE a.org_id = u.org_id AND a.status = 'active' AND a.id <> u.id
                           AND r.name = 'org_admin') AS other_admins
                FROM users u JOIN orgs o ON o.id = u.org_id
                WHERE u.identity_id = :iid AND u.status = 'active' AND o.deleted_at IS NULL
                ORDER BY o.id
                """
            ),
            {"iid": iid},
        )
    ).all()
    out: list[AccountDeletionBlockerDTO] = []
    for r in rows:
        reason: str | None = None
        is_owner = r.owner_user_id is not None and str(r.owner_user_id) == str(r.user_id)
        if r.other_active == 0:
            reason = "workspace_deletion_pending" if r.delete_requested_at is not None else "sole_member"
        elif is_owner:
            reason = "owner_transfer_required"
        elif r.is_admin and r.other_admins == 0:
            reason = "last_admin"
        if reason is not None:
            out.append(AccountDeletionBlockerDTO(reason=reason, orgId=str(r.org_id), orgName=r.org_name or ""))  # type: ignore[arg-type]
    return out


async def preflight(conn: AsyncConnection, principal) -> AccountDeletionPreflightDTO:
    """What the dialog needs before it asks for credentials. Read-only, no locks: the POST re-decides under locks."""
    await service.set_bypass_rls(conn)
    _refuse_super_admin(principal)
    iid = await service.identity_id_for_user(conn, principal.user_id)
    if iid is None:
        raise _forbidden(ACCOUNT_DELETION_NOT_ALLOWED, "this account cannot be deleted from here")
    blockers = await compute_blockers(conn, iid)
    return AccountDeletionPreflightDTO(
        canDelete=not blockers, mfaRequired=await _mfa_enrolled(conn, iid), blockers=blockers
    )


def _refuse_super_admin(principal) -> None:
    if "super_admin" in (principal.roles or []):
        raise _forbidden(ACCOUNT_DELETION_NOT_ALLOWED, "platform administrator accounts cannot be deleted from here")


async def _verify_credentials(conn: AsyncConnection, iid: str, ident, body: DeleteAccountRequest) -> None:
    """Password always; a current second factor too when any membership has MFA. Both failure paths are counted against the
    identity lockout the way /auth/login counts them (service.FailedAttempt, committed by record_failed_attempts)."""
    now = datetime.now(timezone.utc)
    if ident.locked_until is not None and ident.locked_until > now:
        retry = max(1, int((ident.locked_until - now).total_seconds()))
        raise HTTPException(status.HTTP_429_TOO_MANY_REQUESTS, _LOCKED, headers={"Retry-After": str(retry)})
    if await _mfa_enrolled(conn, iid):
        if not (body.totpCode or body.backupCode):
            raise _forbidden(ACCOUNT_DELETION_MFA_REQUIRED, "enter a code from your authenticator app or a backup code")
        await mfa_service.require_identity_step_up(
            conn,
            iid,
            MfaStepUpRequest(password=body.password, totpCode=body.totpCode, backupCode=body.backupCode),
        )
        return
    if not await verify_password_async(ident.password_hash, body.password):
        raise service.FailedAttempt(
            ident,
            HTTPException(status.HTTP_401_UNAUTHORIZED, "current password is incorrect"),
            locked_detail=_LOCKED,
        )


def _confirmation_ok(typed: str) -> bool:
    return " ".join(typed.split()).upper() == CONFIRMATION_PHRASE


async def delete_account_tx(conn: AsyncConnection, principal, body: DeleteAccountRequest) -> bool:
    """Anonymise the caller's identity and every membership. Returns False when it was ALREADY deleted (idempotent replay),
    True when this call did it. Caller owns the transaction (`record_failed_attempts(), engine.begin()`)."""
    await service.set_bypass_rls(conn)  # cross-org by nature, like leave_org_tx; every write below is predicated explicitly
    _refuse_super_admin(principal)
    iid = await service.identity_id_for_user(conn, principal.user_id)
    if iid is None:
        raise _forbidden(ACCOUNT_DELETION_NOT_ALLOWED, "this account cannot be deleted from here")

    await _lock_identity(conn, iid)
    ident = await _identity_row(conn, iid, lock=True)
    if ident is None:
        raise _forbidden(ACCOUNT_DELETION_NOT_ALLOWED, "this account cannot be deleted from here")
    if ident.deleted_at is not None:
        return False  # a double submit, or a retry after a response was lost: the first one did the work

    if not _confirmation_ok(body.confirmation):
        raise HTTPException(
            status.HTTP_400_BAD_REQUEST,
            {"code": ACCOUNT_DELETION_CONFIRMATION, "message": f"type {CONFIRMATION_PHRASE} exactly to confirm"},
        )
    await require_live_member(conn, principal)  # the session in hand must still be live, per the database
    await _verify_credentials(conn, iid, ident, body)

    memberships = (
        await conn.execute(
            text(
                "SELECT u.id, u.org_id, u.status, u.email_enc, u.email FROM users u "
                "JOIN orgs o ON o.id = u.org_id "
                "WHERE u.identity_id = :iid AND o.deleted_at IS NULL ORDER BY u.org_id, u.id FOR UPDATE OF u"
            ),
            {"iid": iid},
        )
    ).all()
    org_ids = sorted({str(m.org_id) for m in memberships})
    for org_id in org_ids:
        await _lock_org_admins(conn, org_id)

    blockers = await compute_blockers(conn, iid)  # decided from the database, under the locks
    if blockers:
        raise blocked_error(blockers)

    # The address the confirmation e-mail goes to — captured BEFORE anything is erased.
    old_email = await _old_email(conn, memberships)
    user_ids = [str(m.id) for m in memberships]

    for m in memberships:
        org_id, user_id = str(m.org_id), str(m.id)
        if m.status != "removed":
            # Flip status to removed, drop the role grant, release the seat, revoke this membership's refresh tokens.
            await _apply_status(conn, org_id, user_id, "removed")
            await _emit(conn, org_id, user_id, "user.removed", user_id)  # the existing lifecycle event downstream already handles
            await session_events.session_ended(conn, org_id, user_id, audit=False)
        await _anonymise_membership(conn, org_id, user_id)

    await _erase_credentials_and_tokens(conn, iid, user_ids)
    await _scrub_invites(conn, user_ids, old_email)
    await conn.execute(
        text(
            "UPDATE identities SET email_bidx = :bidx, password_hash = :ph, email_verified = false, "
            "failed_login_count = 0, locked_until = NULL, last_user_id = NULL, deleted_at = now() WHERE id = :iid"
        ),
        {"bidx": secrets.token_bytes(32), "ph": _UNUSABLE_HASH, "iid": iid},
    )
    # Every access token this person holds dies with the next authz_version check (<= JWT_ACCESS_TTL), and AuthzPublishMiddleware
    # publishes the new versions to Redis before the response leaves; the ws-gateway closes live sockets from the same signal.
    await service.revoke_all_identity_tokens(conn, iid)

    if old_email:
        await enqueue_event(
            conn,
            topic=TOPIC_AUTH,
            kafka_key=principal.user_id,
            event=build_event(
                "account.deleted",
                principal.org_id,
                userId=principal.user_id,
                recipientEmail=old_email,  # stripped before Kafka (SECRET_EVENT_TYPES); redacted from the outbox after expiresAt
                expiresAt=iso_z(datetime.now(timezone.utc) + NOTICE_TTL),
            ),
        )
    # Audit last, sorted: a minimal, PII-free record in every workspace they belonged to (no ip, no user agent, no name).
    for m in sorted(memberships, key=lambda x: (str(x.org_id), str(x.id))):
        await service.write_audit(
            conn,
            org_id=str(m.org_id),
            actor_id=str(m.id),
            action="account_deleted",
            target=str(m.id),
            meta=None,
        )
    return True


async def _old_email(conn: AsyncConnection, memberships) -> str | None:
    c = cryptor()
    for m in memberships:
        if m.email_enc is not None:
            value = await c.decrypt(conn, str(m.org_id), m.email_enc)
            if value:
                return str(value)
        if m.email:
            return str(m.email)
    return None


async def _anonymise_membership(conn: AsyncConnection, org_id: str, user_id: str) -> None:
    c = cryptor()
    tag = secrets.token_hex(8)
    await conn.execute(
        text(
            """
            UPDATE users SET
                username = :username,
                display_name_enc = :dn, email_enc = :em, avatar_enc = NULL,
                email = NULL, display_name = NULL,
                email_bidx = :bidx,
                password_hash = :ph,
                mfa_enrolled = false, mfa_totp_secret_enc = NULL, mfa_totp_last_counter = NULL, mfa_enrolled_at = NULL,
                theme_prefs = NULL,
                failed_login_count = 0, locked_until = NULL,
                anonymised_at = now()
            WHERE id = :id AND org_id = :org
            """
        ),
        {
            "username": f"deleted-{tag}",
            "dn": await c.encrypt(conn, org_id, TOMBSTONE_DISPLAY_NAME),
            # `.invalid` is reserved (RFC 2606): the address can never be delivered to, and the random local part keeps it unique.
            "em": await c.encrypt(conn, org_id, f"deleted-{secrets.token_hex(16)}@deleted.invalid"),
            "bidx": secrets.token_bytes(32),  # not a real HMAC of any address: frees the original e-mail for a future sign-up
            "ph": _UNUSABLE_HASH,
            "id": user_id,
            "org": org_id,
        },
    )
    # Downstream projections (messaging-svc, task-svc) learn the tombstone from this event; the old name/e-mail they cached
    # are NOT cleared until those consumers handle it (see docs/legal/ACCOUNT_DELETION_BEHAVIOUR.md, "Downstream stores").
    await enqueue_event(
        conn,
        topic=TOPIC_AUTH,
        kafka_key=user_id,
        event=build_event(
            "user.anonymised",
            org_id,
            userId=user_id,
            displayName=TOMBSTONE_DISPLAY_NAME,
            username=f"deleted-{tag}",
        ),
    )


async def _erase_credentials_and_tokens(conn: AsyncConnection, iid: str, user_ids: list[str]) -> None:
    ids = {"ids": user_ids}
    # single-use e-mail tokens (reset / verify / MFA-pending) and the hashed backup codes: nothing here is worth keeping.
    await conn.execute(text("DELETE FROM user_tokens WHERE user_id = ANY(CAST(:ids AS uuid[]))"), ids)
    await conn.execute(text("DELETE FROM mfa_backup_codes WHERE user_id = ANY(CAST(:ids AS uuid[]))"), ids)
    # the sessions themselves are revoked (not deleted) so a replayed old refresh token is refused, then pruned by the normal job.
    await conn.execute(text("UPDATE refresh_tokens SET revoked = true WHERE user_id = ANY(CAST(:ids AS uuid[]))"), ids)


async def _scrub_invites(conn: AsyncConnection, user_ids: list[str], old_email: str | None) -> None:
    """Invitations they sent stop working (revoked), and their address is removed from every invitation row addressed to it
    (accepted, pending, expired alike) — `invites.email` is plain text, not encrypted."""
    await conn.execute(
        text(
            "UPDATE invites SET status = 'revoked' "
            "WHERE status = 'pending' AND invited_by = ANY(CAST(:ids AS uuid[]))"
        ),
        {"ids": user_ids},
    )
    await conn.execute(
        text(
            "UPDATE invites SET status = CASE WHEN status = 'pending' THEN 'revoked' ELSE status END, "
            "email = 'deleted-' || replace(id::text, '-', '') || '@deleted.invalid' "
            "WHERE accepted_user_id = ANY(CAST(:ids AS uuid[])) "
            "   OR (CAST(:em AS text) IS NOT NULL AND email = CAST(:em AS citext))"
        ),
        {"ids": user_ids, "em": old_email},
    )
