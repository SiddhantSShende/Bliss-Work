"""The one place that decides whether a member-role mutation is allowed.

Three roles of the actor matter, and only three:

  * the OWNER — the single admin named in `orgs.owner_user_id`;
  * an ADMIN — anyone holding `org_admin`;
  * a MEMBER — everyone else (cannot reach these endpoints at all:
    `require_org_admin` 403s them, and `require_live_admin` re-checks the
    database so a stale token cannot).

The rule, applied by every route that changes a role or a membership's standing
(role change, suspend, remove, leave):

    target == actor:   owner  -> OWNER_TRANSFER_REQUIRED
                       other  -> SELF_ROLE_MODIFICATION_NOT_ALLOWED
    target == owner:   anyone else -> INSUFFICIENT_ROLE_PERMISSIONS
                       (the owner's standing only ever changes by a transfer)

and, separately (`assert_admin_governance`), a non-Owner admin may not demote
or reactivate another admin, nor grant `org_admin` to anyone (role change or
invite) -> ADMIN_MANAGEMENT_REQUIRES_OWNER. Those stay Owner-only. SUSPENDING or
REMOVING an admin is the one exception: any live admin may do it to any other
admin (`peer_action=True`), because the Owner is already excluded as a target by
`assert_member_mutation_allowed`, which every such route runs first. Admins keep
managing ordinary members.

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
ADMIN_MANAGEMENT_REQUIRES_OWNER = "ADMIN_MANAGEMENT_REQUIRES_OWNER"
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


def assert_admin_governance(
    *,
    actor_id: str,
    owner_id: str | None,
    target_is_admin: bool,
    grants_admin: bool = False,
    peer_action: bool = False,
    target_id: str | None = None,
) -> None:
    """Raise unless `actor_id` may administer an admin account.

    "Administering an admin" is changing the standing of someone who holds
    `org_admin` (demote, reactivate) or giving `org_admin` to anyone (role
    change, admin invite). Only the Owner may. A non-Owner admin keeps full
    authority over ordinary members, so this is a no-op for them.

    `peer_action` marks suspend and remove, which any admin may apply to another
    admin. It lifts ONLY the Owner-only requirement for those two actions and
    never combines with `grants_admin`. The Owner is refused as a target by
    `assert_member_mutation_allowed` before this runs; `target_id` repeats that
    refusal here so the exemption stays safe if the call order ever changes.

    `owner_id` comes from the database under `_lock_org_admins`, like every other
    input here. An org with no Owner on record has nobody who qualifies, so its
    admin accounts are frozen until one is assigned (docs/operations/
    OWNER_RECOVERY.md) — the alternative, letting any admin act when the Owner
    is missing, would be exactly the admin-versus-admin power this removes. That
    freeze covers demote, reactivate and granting admin; suspending or removing
    an admin (`peer_action`) is open to every admin whether or not an Owner exists.
    """
    if peer_action and not grants_admin:
        if owner_id is not None and target_id == owner_id:
            raise insufficient_role(
                "the organization owner's role and access can only change through "
                "an ownership transfer"
            )
        return
    if not (target_is_admin or grants_admin):
        return
    if owner_id is not None and actor_id == owner_id:
        return
    raise rbac_error(
        status.HTTP_403_FORBIDDEN,
        ADMIN_MANAGEMENT_REQUIRES_OWNER,
        "only the organization owner can demote or reactivate an administrator "
        "or grant the administrator role",
    )
