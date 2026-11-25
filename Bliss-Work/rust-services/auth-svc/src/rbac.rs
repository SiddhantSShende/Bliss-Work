//! The one place that decides whether a member-role mutation is allowed (`routes/rbac_policy.py`).
//!
//! Rules applied by every route that changes a role or a membership's standing (role change, suspend, remove, leave):
//! `target == actor`: the owner gets 409 `OWNER_TRANSFER_REQUIRED` (with `details.transferPath`), anyone else 409
//! `SELF_ROLE_MODIFICATION_NOT_ALLOWED`; `target == owner`: anyone else 403 `INSUFFICIENT_ROLE_PERMISSIONS`. Separately
//! ([`assert_admin_governance`]) administrators are governed by the Owner alone: a non-owner may not change/suspend/reactivate/remove
//! an admin nor grant `org_admin` -> 403 `ADMIN_MANAGEMENT_REQUIRES_OWNER`. `owner_id` MUST come from the database inside the
//! caller's transaction after `members::lock_org_admins`, never from the token; a NULL owner enforces the self rule only.
//! Errors carry their machine code (`ApiErr::domain`).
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
pub const ADMIN_MANAGEMENT_REQUIRES_OWNER: &str = "ADMIN_MANAGEMENT_REQUIRES_OWNER";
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

/// `assert_admin_governance`.
pub fn assert_admin_governance(
    actor_id: &str,
    owner_id: Option<&str>,
    target_is_admin: bool,
    grants_admin: bool,
) -> Result<(), ApiErr> {
    if !(target_is_admin || grants_admin) {
        return Ok(());
    }
    if owner_id == Some(actor_id) {
        return Ok(());
    }
    Err(rbac_error(
        403,
        ADMIN_MANAGEMENT_REQUIRES_OWNER,
        "only the organization owner can change, suspend or remove an administrator or grant the administrator role",
        None,
    ))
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

    #[test]
    fn admin_governance_is_owner_only() {
        assert!(assert_admin_governance("a", Some("o"), false, false).is_ok());
        assert_eq!(
            assert_admin_governance("a", Some("o"), true, false)
                .unwrap_err()
                .code(),
            ADMIN_MANAGEMENT_REQUIRES_OWNER
        );
        assert!(assert_admin_governance("o", Some("o"), true, true).is_ok());
        assert!(assert_admin_governance("a", None, false, true).is_err());
    }
}
