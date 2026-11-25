//! The one place that decides whether a member-role mutation is allowed (`routes/rbac_policy.py`).
//!
//! Rules applied by every route that changes a role or a membership's standing (role change, suspend, reactivate, remove, leave):
//! `target == actor`: the owner gets 409 `OWNER_TRANSFER_REQUIRED` (with `details.transferPath`), anyone else 409
//! `SELF_ROLE_MODIFICATION_NOT_ALLOWED`; `target == owner`: anyone else 403 `INSUFFICIENT_ROLE_PERMISSIONS` (the owner's standing only ever changes by
//! a transfer).
//!
//! That is the WHOLE policy. An Owner and an admin hold the same member-management authority: either may promote a member, demote, suspend,
//! reactivate or remove any other admin or member, and invite anyone with any role. The ONLY thing that distinguishes the Owner is as a TARGET.
//! There is deliberately no "only the Owner may administer admins" rule any more (it was F-11): `assert_admin_governance` and its
//! `ADMIN_MANAGEMENT_REQUIRES_OWNER` code are gone, and nothing should reintroduce an actor-is-Owner test for these actions.
//!
//! `owner_id` MUST come from the database inside the caller's transaction after `members::lock_org_admins`, never from the token; a NULL owner
//! enforces the self rule only. Errors carry their machine code (`ApiErr::domain`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Map, Value, json};

use crate::error::ApiErr;

pub const SELF_ROLE_MODIFICATION_NOT_ALLOWED: &str = "SELF_ROLE_MODIFICATION_NOT_ALLOWED";
pub const OWNER_TRANSFER_REQUIRED: &str = "OWNER_TRANSFER_REQUIRED";
pub const INVALID_OWNERSHIP_SUCCESSOR: &str = "INVALID_OWNERSHIP_SUCCESSOR";
pub const OWNERSHIP_TRANSFER_FAILED: &str = "OWNERSHIP_TRANSFER_FAILED";
pub const INSUFFICIENT_ROLE_PERMISSIONS: &str = "INSUFFICIENT_ROLE_PERMISSIONS";
pub const OWNER_REQUIRED: &str = "OWNER_REQUIRED";
pub const ORG_DELETION_PENDING: &str = "ORG_DELETION_PENDING";
pub const SUCCESSOR_MFA_REQUIRED: &str = "SUCCESSOR_MFA_REQUIRED";
pub const OWNER_MFA_REQUIRED: &str = "OWNER_MFA_REQUIRED";
pub const STEP_UP_REQUIRED: &str = "STEP_UP_REQUIRED";
pub const TRANSFER_PATH: &str = "/auth/org/ownership/transfer";

pub fn rbac_error(
    status: u16,
    code: &str,
    message: &str,
    extra: Option<Map<String, Value>>,
) -> ApiErr {
    ApiErr::domain(status, code, message, extra)
}

pub fn insufficient_role(message: &str) -> ApiErr {
    rbac_error(403, INSUFFICIENT_ROLE_PERMISSIONS, message, None)
}

/// `assert_member_mutation_allowed`.
pub fn assert_member_mutation_allowed(
    actor_id: &str,
    target_id: &str,
    owner_id: Option<&str>,
) -> Result<(), ApiErr> {
    if target_id == actor_id {
        if owner_id == Some(actor_id) {
            let mut extra = Map::new();
            extra.insert("transferPath".into(), json!(TRANSFER_PATH));
            return Err(rbac_error(
                409,
                OWNER_TRANSFER_REQUIRED,
                "the organization owner cannot change their own role \u{2014} transfer ownership to another member first",
                Some(extra),
            ));
        }
        return Err(rbac_error(
            409,
            SELF_ROLE_MODIFICATION_NOT_ALLOWED,
            "you cannot do this to your own account \u{2014} ask another admin, or the organization owner if a role change is required",
            None,
        ));
    }
    if owner_id == Some(target_id) {
        return Err(insufficient_role(
            "the organization owner's role and access can only change through an ownership transfer",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_and_owner_rules() {
        let e = assert_member_mutation_allowed("o", "o", Some("o")).unwrap_err();
        assert_eq!(
            (e.status, e.code().as_str()),
            (409, OWNER_TRANSFER_REQUIRED)
        );
        assert_eq!(
            e.details.as_ref().and_then(|d| d.get("transferPath")),
            Some(&json!(TRANSFER_PATH))
        );
        let e = assert_member_mutation_allowed("a", "a", Some("o")).unwrap_err();
        assert_eq!(e.code(), SELF_ROLE_MODIFICATION_NOT_ALLOWED);
        let e = assert_member_mutation_allowed("a", "o", Some("o")).unwrap_err();
        assert_eq!(
            (e.status, e.code().as_str()),
            (403, INSUFFICIENT_ROLE_PERMISSIONS)
        );
        assert!(assert_member_mutation_allowed("a", "m", Some("o")).is_ok());
        // A NULL owner enforces the self rule only.
        assert!(assert_member_mutation_allowed("a", "o", None).is_ok());
    }

    const OWNER: &str = "owner";
    const ADMIN: &str = "admin";
    const OTHER_ADMIN: &str = "other-admin";
    const MEMBER: &str = "member";

    fn code(actor: &str, target: &str, owner: Option<&str>) -> Option<(u16, String)> {
        assert_member_mutation_allowed(actor, target, owner)
            .err()
            .map(|e| (e.status, e.code()))
    }

    fn denied(status: u16, c: &str) -> Option<(u16, String)> {
        Some((status, c.to_owned()))
    }

    #[test]
    fn the_legacy_matrix() {
        assert_eq!(
            code(OWNER, OWNER, Some(OWNER)),
            denied(409, OWNER_TRANSFER_REQUIRED)
        );
        assert_eq!(
            code(ADMIN, ADMIN, Some(OWNER)),
            denied(409, SELF_ROLE_MODIFICATION_NOT_ALLOWED)
        );
        assert_eq!(
            code(MEMBER, MEMBER, Some(OWNER)),
            denied(409, SELF_ROLE_MODIFICATION_NOT_ALLOWED)
        );
        assert_eq!(
            code(ADMIN, OWNER, Some(OWNER)),
            denied(403, INSUFFICIENT_ROLE_PERMISSIONS)
        );
        assert_eq!(
            code(OWNER, ADMIN, Some(OWNER)),
            None,
            "the owner administers others as any admin does"
        );
        assert_eq!(
            code(ADMIN, OTHER_ADMIN, Some(OWNER)),
            None,
            "an admin administers another admin exactly as the Owner does"
        );
        assert_eq!(code(ADMIN, MEMBER, Some(OWNER)), None);
        // An org with no owner on record: the self rule still holds, nothing owner-specific.
        assert_eq!(
            code(ADMIN, ADMIN, None),
            denied(409, SELF_ROLE_MODIFICATION_NOT_ALLOWED)
        );
        assert_eq!(code(ADMIN, OTHER_ADMIN, None), None);
    }

    #[test]
    fn owner_and_admins_have_identical_authority_over_admins_and_members() {
        // Every member-management action (promote, demote, suspend, reactivate, remove) goes through this one function, which takes no "is the
        // actor the Owner" input for them at all: there is nothing that could make an admin weaker than the Owner.
        for actor in [OWNER, ADMIN, OTHER_ADMIN] {
            let admin_target = if actor == OTHER_ADMIN {
                ADMIN
            } else {
                OTHER_ADMIN
            };
            assert_eq!(
                code(actor, admin_target, Some(OWNER)),
                None,
                "{actor} -> admin"
            );
            assert_eq!(code(actor, MEMBER, Some(OWNER)), None, "{actor} -> member");
        }
    }

    #[test]
    fn nobody_but_a_transfer_touches_the_owner() {
        for actor in [ADMIN, OTHER_ADMIN, MEMBER] {
            assert_eq!(
                code(actor, OWNER, Some(OWNER)),
                denied(403, INSUFFICIENT_ROLE_PERMISSIONS)
            );
        }
    }

    #[test]
    fn the_owner_exception_is_about_the_target_not_the_actor() {
        // Swapping who the Owner is moves the protection with them.
        assert_eq!(
            code(ADMIN, OTHER_ADMIN, Some(OTHER_ADMIN)),
            denied(403, INSUFFICIENT_ROLE_PERMISSIONS)
        );
        assert_eq!(code(OTHER_ADMIN, ADMIN, Some(OTHER_ADMIN)), None);
    }
}
