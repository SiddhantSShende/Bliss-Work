"""Organization deletion: request, cancel, and read the pending state.

The QA report asked for an org to be auto-deleted once its last member is
removed. That is not what this implements, deliberately, and the reasoning is
worth having in one place:

  * The state is unreachable by construction. `members.py::_reject_self` stops
    an admin acting on their own account and `would_orphan_org` refuses any
    change leaving zero active admins, so reaching "no members" means removing
    the invariant that keeps an org administerable.
  * Removal is REVERSIBLE. It is a soft revoke that reactivation undoes
    (`set_status_tx`), so an admin who removes their last colleague has said
    nothing at all about wanting the workspace destroyed.
  * It would be a denial-of-service primitive: one compromised admin account
    could erase a workspace's entire history in two clicks, with no second
    party and no delay.

So destruction is explicit, typed-confirmed, delayed and cancellable. The
"everyone is gone" case is still detected — `set_status_tx` writes an
`org.orphaned` audit entry — it simply does not act on it.

The purge itself is NOT here. It runs from `app/jobs/purge_orgs.py` on a timer,
because an irreversible cross-service deletion should not be something an HTTP
request can complete: a request that times out halfway leaves nobody holding
the outcome, and a scheduled job can be ordered after the nightly backup.
"""
from __future__ import annotations

from datetime import datetime, timedelta, timezone

from fastapi import APIRouter, Depends, HTTPException, Request, status
from sqlalchemy import text

from .. import service
from ..config import settings
from ..db import engine
from ..events.outbox import TOPIC_AUTH, build_event, enqueue_event
from ..logging_config import log
from ..schemas import DeleteOrgRequest, OrgLifecycleDTO, OrgMfaSettingsDTO, OrgMfaSettingsRequest
from ..net import request_context
from ..security.auth_dep import Principal, get_principal, require_org_admin
from ..security.origin import enforce_origin
from ..dates import iso_z
from ..org_delete_notices import owner_notice_fields
from .members_service import require_live_admin, require_live_owner
from . import session_events
from .rbac_policy import INSUFFICIENT_ROLE_PERMISSIONS, OWNER_REQUIRED

router = APIRouter(prefix="/auth", tags=["org"])


async def _load(conn, org_id: str) -> OrgLifecycleDTO:
    row = (
        await conn.execute(
            text(
                "SELECT id, name, slug, delete_requested_at, purge_after, deleted_at, owner_user_id "
                "FROM orgs WHERE id = :org"
            ),
            {"org": org_id},
        )
    ).first()
    if row is None:
        raise HTTPException(status.HTTP_404_NOT_FOUND, "organization not found")
    return OrgLifecycleDTO(
        id=str(row.id),
        name=row.name,
        slug=row.slug,
        deleteRequestedAt=iso_z(row.delete_requested_at) if row.delete_requested_at else None,
        purgeAfter=iso_z(row.purge_after) if row.purge_after else None,
        deletedAt=iso_z(row.deleted_at) if row.deleted_at else None,
        ownerUserId=str(row.owner_user_id) if row.owner_user_id else None,
    )


@router.get("/org", response_model=OrgLifecycleDTO)
async def get_org(principal: Principal = Depends(require_org_admin)) -> OrgLifecycleDTO:
    """The current org plus any pending deletion, for the countdown banner."""
    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        return await _load(conn, principal.org_id)


_DENIAL_CODES = {OWNER_REQUIRED, INSUFFICIENT_ROLE_PERMISSIONS}


async def _audit_denied(principal: Principal, action: str, exc: HTTPException, request: Request) -> None:
    """Record a refused lifecycle attempt in its own transaction. Best effort by
    necessity (the refused transaction rolled back), but never silent: a failure
    to record is logged at error level. Ids and the machine code only."""
    detail = exc.detail if isinstance(exc.detail, dict) else {}
    if detail.get("code") not in _DENIAL_CODES:
        return
    ip, user_agent, request_id = request_context(request)
    try:
        async with engine.begin() as conn:
            await service.set_org_guc(conn, principal.org_id)
            await service.write_audit(
                conn,
                org_id=principal.org_id,
                actor_id=principal.user_id,
                action=action,
                target=principal.org_id,
                meta=session_events.context_meta(
                    ip=ip, user_agent=user_agent, request_id=request_id,
                    status="denied", code=detail.get("code"), tokenRole=sorted(principal.roles),
                ),
            )
    except Exception:
        log.error("org_lifecycle_denial_audit_failed", org_id=principal.org_id, action=action)


@router.post(
    "/org/delete",
    response_model=OrgLifecycleDTO,
    dependencies=[Depends(enforce_origin)],
)
async def request_delete(
    request: Request,
    body: DeleteOrgRequest,
    principal: Principal = Depends(get_principal),
) -> OrgLifecycleDTO:
    """Owner-only. Any other caller — admin, member, former Owner, stale or
    forged claim — gets 403 and an `org.delete_denied` audit entry."""
    try:
        return await _request_delete(body, principal)
    except HTTPException as exc:
        await _audit_denied(principal, "org.delete_denied", exc, request)
        raise


async def _request_delete(body: DeleteOrgRequest, principal: Principal) -> OrgLifecycleDTO:
    """Schedule this organization for destruction after a grace period.

    Guards, and each earns its place:

    `require_live_owner` re-reads, from the DATABASE and under the org lock, that
    the caller is the Owner. The token is only used to say who is asking: claims
    survive a demotion or transfer for JWT_ACCESS_TTL_SECONDS (300 s), which is
    not tolerable for the single most consequential endpoint in the product. It
    used to need only a live admin, which let one admin lock out the Owner and
    everyone else.

    The body must echo the org's slug. Typed confirmation is friction on
    purpose; an action with no undo after the grace period should not be one
    click from a misplaced cursor.

    Every OTHER member's tokens are revoked immediately, so the workspace stops
    being usable the moment deletion is requested rather than appearing to work
    right up until the data vanishes. The Owner's own sessions are kept, and only
    the Owner may sign in while deletion is pending (service.org_pending_deletion)
    — that, not a 5-minute access token, is how deletion stays cancellable.
    """
    async with engine.begin() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_owner(conn, principal)
        org = await _load(conn, principal.org_id)

        if org.deletedAt:
            raise HTTPException(status.HTTP_409_CONFLICT, "organization is already deleted")
        if org.purgeAfter:
            return org  # idempotent: already scheduled, same answer

        if body.slug.strip() != (org.slug or ""):
            raise HTTPException(
                status.HTTP_400_BAD_REQUEST,
                "type the organization's slug exactly to confirm deletion",
            )

        purge_after = datetime.now(timezone.utc) + timedelta(
            days=settings.org_delete_grace_days
        )
        # `AND deleted_at IS NULL`: the purge job (app/jobs/purge_orgs.py) can
        # commit between the _load() check above and this UPDATE. Without the
        # guard the UPDATE would apply unconditionally to an org that is
        # already gone — resurrecting delete-scheduling fields on it — and the
        # rowcount check below is what notices that happened.
        result = await conn.execute(
            text(
                "UPDATE orgs SET delete_requested_at = now(), delete_requested_by = :by, "
                "purge_after = :after WHERE id = :org AND deleted_at IS NULL"
            ),
            {"by": principal.user_id, "after": purge_after, "org": principal.org_id},
        )
        if result.rowcount == 0:
            # The purge job won the race: do not write a misleading
            # org.delete_requested audit entry/event for an org that is
            # already purged.
            raise HTTPException(status.HTTP_409_CONFLICT, "organization is already deleted")

        # Sign everyone out now. Leaving sessions alive would let members keep
        # writing into a workspace that is scheduled to be destroyed, and every
        # one of those writes is data someone will later be surprised to lose.
        await conn.execute(
            text(
                "UPDATE refresh_tokens SET revoked = true "
                "WHERE NOT revoked AND user_id <> :owner AND user_id IN "
                "(SELECT id FROM users WHERE org_id = :org)"
            ),
            {"org": principal.org_id, "owner": principal.user_id},
        )
        await service.bump_authz(
            conn,
            [
                str(r)
                for r in (
                    await conn.execute(
                        text("SELECT id FROM users WHERE org_id = :org AND id <> :owner"),
                        {"org": principal.org_id, "owner": principal.user_id},
                    )
                ).scalars()
            ],
        )

        await enqueue_event(
            conn,
            topic=TOPIC_AUTH,
            kafka_key=principal.org_id,
            event=build_event(
                "org.delete_requested",
                principal.org_id,
                actorId=principal.user_id,
                purgeAfter=iso_z(purge_after),
                **await owner_notice_fields(conn, principal.org_id, principal.user_id),
            ),
        )
        await service.write_audit(
            conn,
            org_id=principal.org_id,
            actor_id=principal.user_id,
            action="org.delete_requested",
            target=principal.org_id,
            meta={"purgeAfter": iso_z(purge_after)},
        )
        log.warning(
            "org_delete_requested",
            org_id=principal.org_id,
            actor_id=principal.user_id,
            purge_after=iso_z(purge_after),
        )
        return await _load(conn, principal.org_id)


@router.post(
    "/org/delete/cancel",
    response_model=OrgLifecycleDTO,
    dependencies=[Depends(enforce_origin)],
)
async def cancel_delete(
    request: Request,
    principal: Principal = Depends(get_principal),
) -> OrgLifecycleDTO:
    """Owner-only, like the request."""
    try:
        return await _cancel_delete(principal)
    except HTTPException as exc:
        await _audit_denied(principal, "org.delete_cancel_denied", exc, request)
        raise


async def _cancel_delete(principal: Principal) -> OrgLifecycleDTO:
    """Call off a scheduled deletion. Valid right up until the purge runs.

    Note the ordering problem this cannot solve: the purge job and this endpoint
    race in the last moments before `purge_after`. The job re-reads the row
    inside its own transaction, so a cancel that COMMITS first wins cleanly and
    one that loses the race returns 409 below on the next read. What must never
    happen is a cancel that appears to succeed against an org already purged,
    which is why `deleted_at` is checked rather than assumed.
    """
    async with engine.begin() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_owner(conn, principal)
        org = await _load(conn, principal.org_id)

        if org.deletedAt:
            raise HTTPException(status.HTTP_409_CONFLICT, "organization is already deleted")
        if not org.purgeAfter:
            return org  # idempotent: nothing scheduled

        result = await conn.execute(
            text(
                "UPDATE orgs SET delete_requested_at = NULL, delete_requested_by = NULL, "
                "purge_after = NULL, delete_warned_at = NULL WHERE id = :org AND deleted_at IS NULL"
            ),
            {"org": principal.org_id},
        )
        if result.rowcount == 0:
            # The guard above matched 0 rows: the purge job won the race and
            # this org is already gone. Without this check the function would
            # fall through and write a misleading org.delete_cancelled audit
            # entry/event for an org that was actually just purged.
            raise HTTPException(status.HTTP_409_CONFLICT, "organization is already deleted")
        await enqueue_event(
            conn,
            topic=TOPIC_AUTH,
            kafka_key=principal.org_id,
            event=build_event(
                "org.delete_cancelled",
                principal.org_id,
                actorId=principal.user_id,
                **await owner_notice_fields(conn, principal.org_id, principal.user_id),
            ),
        )
        await service.write_audit(
            conn,
            org_id=principal.org_id,
            actor_id=principal.user_id,
            action="org.delete_cancelled",
            target=principal.org_id,
            meta=None,
        )
        log.info("org_delete_cancelled", org_id=principal.org_id, actor_id=principal.user_id)
        return await _load(conn, principal.org_id)


async def _load_mfa_settings(conn, org_id: str) -> OrgMfaSettingsDTO:
    row = (
        await conn.execute(
            text("SELECT require_mfa_for_admins, mfa_grace_period_ends_at FROM orgs WHERE id = :org"),
            {"org": org_id},
        )
    ).first()
    if row is None:
        raise HTTPException(status.HTTP_404_NOT_FOUND, "organization not found")
    return OrgMfaSettingsDTO(
        requireMfaForAdmins=bool(row.require_mfa_for_admins),
        mfaGracePeriodEndsAt=iso_z(row.mfa_grace_period_ends_at) if row.mfa_grace_period_ends_at else None,
    )


@router.get("/org/mfa", response_model=OrgMfaSettingsDTO)
async def get_mfa_settings(principal: Principal = Depends(require_org_admin)) -> OrgMfaSettingsDTO:
    """The mandatory-MFA-for-admins policy + grace-period deadline, for the
    settings screen (see docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 7)."""
    async with engine.connect() as conn:
        await service.set_org_guc(conn, principal.org_id)
        return await _load_mfa_settings(conn, principal.org_id)


@router.post(
    "/org/mfa",
    response_model=OrgMfaSettingsDTO,
    dependencies=[Depends(enforce_origin)],
)
async def set_mfa_settings(
    body: OrgMfaSettingsRequest, principal: Principal = Depends(require_org_admin)
) -> OrgMfaSettingsDTO:
    """Toggle the mandatory-MFA-for-admins policy.

    Turning it ON stamps a fresh grace-period deadline (mfa_grace_period_days
    out) — non-enrolled admins see a banner during the window and are blocked
    at the password step only once it passes (see mfa_service.mfa_gate).
    Turning it OFF clears the deadline outright: a policy that is off again
    should not leave a stale future date around for the next time it's
    switched back on.
    """
    async with engine.begin() as conn:
        await service.set_org_guc(conn, principal.org_id)
        await require_live_admin(conn, principal)
        grace_ends = (
            datetime.now(timezone.utc) + timedelta(days=settings.mfa_grace_period_days)
            if body.requireMfaForAdmins
            else None
        )
        await conn.execute(
            text(
                "UPDATE orgs SET require_mfa_for_admins = :req, mfa_grace_period_ends_at = :ends "
                "WHERE id = :org"
            ),
            {"req": body.requireMfaForAdmins, "ends": grace_ends, "org": principal.org_id},
        )
        await service.write_audit(
            conn,
            org_id=principal.org_id,
            actor_id=principal.user_id,
            action="org.mfa_policy_changed",
            target=principal.org_id,
            meta={"requireMfaForAdmins": body.requireMfaForAdmins},
        )
        log.info(
            "org_mfa_policy_changed",
            org_id=principal.org_id,
            actor_id=principal.user_id,
            require_mfa_for_admins=body.requireMfaForAdmins,
        )
        return await _load_mfa_settings(conn, principal.org_id)
