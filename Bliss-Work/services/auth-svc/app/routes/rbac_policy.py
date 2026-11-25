"""The one place that decides whether a member-role mutation is allowed.

Three roles of the actor matter, and only three:

  * the OWNER — the single admin named in `orgs.owner_user_id`;
  * an ADMIN — anyone holding `org_admin`;
  * a MEMBER — everyone else (cannot reach these endpoints at all:
    `require_org_admin` 403s them, and `require_live_admin` re-checks the
    database so a stale token cannot).

The rule, applied by every route that changes a role or a membership's standing
(role change, suspend, reactivate, remove, leave):

    target == actor:   owner  -> OWNER_TRANSFER_REQUIRED
                       other  -> SELF_ROLE_MODIFICATION_NOT_ALLOWED
    target == owner:   anyone else -> INSUFFICIENT_ROLE_PERMISSIONS
                       (the owner's standing only ever changes by a transfer)

That is the whole policy. An Owner and an admin hold the same member-management
authority: either may promote a member, demote, suspend, reactivate or remove any
other admin or member, and invite anyone with any role. The ONLY thing that
distinguishes the Owner is as a TARGET — and the Owner's own way out is an
ownership transfer, never a role change. There is deliberately no "only the
Owner may administer admins" rule any more (it was F-11); the earlier
`assert_admin_governance` and its ADMIN_MANAGEMENT_REQUIRES_OWNER code are gone,
and nothing should reintroduce an actor-is-Owner test for these actions.

`owner_id` MUST come from the database inside the caller's transaction, after
`_lock_org_admins` — never from the token. A NULL owner (a legacy org with no
active admin at backfill time) enforces the self rule only.

Errors are `HTTPException`s whose `detail` is `{"code", "message", ...}`;
app/errors.py turns that into the canonical envelope with the code intact.
"""
from __future__ import annotations

from fastapi import HTTPException, status

SELF_ROLE_MODIFICATION_NOT_ALLOWED = "SELF_ROLE_MODIFICATION_NOT_ALLOWED"
OWNER_TRANSFER_REQUIRED = "OWNER_TRANSFER_REQUIRED"
INVALID_OWNERSHIP_SUCCESSOR = "INVALID_OWNERSHIP_SUCCESSOR"
OWNERSHIP_TRANSFER_FAILED = "OWNERSHIP_TRANSFER_FAILED"
INSUFFICIENT_ROLE_PERMISSIONS = "INSUFFICIENT_ROLE_PERMISSIONS"
OWNER_REQUIRED = "OWNER_REQUIRED"
ORG_DELETION_PENDING = "ORG_DELETION_PENDING"
SUCCESSOR_MFA_REQUIRED = "SUCCESSOR_MFA_REQUIRED"
OWNER_MFA_REQUIRED = "OWNER_MFA_REQUIRED"
STEP_UP_REQUIRED = "STEP_UP_REQUIRED"

TRANSFER_PATH = "/auth/org/ownership/transfer"


def rbac_error(
    http_status: int, code: str, message: str, **extra: object
) -> HTTPException:
    return HTTPException(http_status, {"code": code, "message": message, **extra})


def insufficient_role(message: str) -> HTTPException:
    return rbac_error(status.HTTP_403_FORBIDDEN, INSUFFICIENT_ROLE_PERMISSIONS, message)


def assert_member_mutation_allowed(
    *, actor_id: str, target_id: str, owner_id: str | None
) -> None:
    """Raise unless `actor_id` may change `target_id`'s role or standing.

    Self-actions keep the 409 the endpoints have always answered with; only the
    machine-readable code is new.
    """
    if target_id == actor_id:
        if owner_id is not None and actor_id == owner_id:
            raise rbac_error(
                status.HTTP_409_CONFLICT,
                OWNER_TRANSFER_REQUIRED,
                "the organization owner cannot change their own role — "
                "transfer ownership to another member first",
                transferPath=TRANSFER_PATH,
            )
        raise rbac_error(
            status.HTTP_409_CONFLICT,
            SELF_ROLE_MODIFICATION_NOT_ALLOWED,
            "you cannot do this to your own account — ask another admin, or the "
            "organization owner if a role change is required",
        )
    if owner_id is not None and target_id == owner_id:
        raise insufficient_role(
            "the organization owner's role and access can only change through "
            "an ownership transfer"
        )
