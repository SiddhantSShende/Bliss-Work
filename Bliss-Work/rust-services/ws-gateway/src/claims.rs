//! The gateway's view of a verified access token, the port of `services/ws-gateway/internal/auth` `Claims`.
//!
//! The shared `bliss-auth` `Authenticator` already verifies the signature, issuer, expiry and the
//! authorization-version guard, and `verify_bearer_with_claims` hands back the VERIFIED claim set alongside the
//! common `Principal`. Everything the gateway needs beyond that (`memberships`, `exp`, `av`) is derived here from
//! that verified map, so no shared-crate change and no second token parser is needed: nothing in this module
//! looks at an unverified token.
//!
//! Memberships are PRESENCE metadata, NOT authorization: nothing here widens what a request may do; the org a
//! request acts in is `org_id` alone.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashSet;

use bliss_auth::authenticate::Principal;
use serde_json::{Map, Value};

/// One organization this person belongs to, and the user id they hold in it. A person has a DIFFERENT
/// `users.id` per organization (one identity, many membership rows), which is why presence needs the pair: the
/// org's online set is keyed by the member id, not by the person.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Membership {
    pub org_id: String,
    pub user_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claims {
    pub user_id: String,
    pub org_id: String,
    pub username: String,
    pub roles: Vec<String>,
    /// ALWAYS contains the current membership, so callers never special-case an absent claim.
    pub memberships: Vec<Membership>,
    /// Unix seconds of the `exp` claim; `None` when the token has none.
    pub expiry: Option<i64>,
    /// The refresh-token family (`sid`), so a connection can be force-closed when its session is revoked. Empty
    /// for a token minted before the claim existed.
    pub session_id: String,
    /// The `av` claim: the holder's authorization version at mint time; 0 when absent or not a positive
    /// integer.
    pub authz_version: i64,
}

impl Claims {
    /// Derive the gateway claims from a verified principal and its verified claim map.
    pub fn from_verified(principal: &Principal, claims: &Map<String, Value>) -> Self {
        Self {
            user_id: principal.user_id.clone(),
            org_id: principal.org_id.clone(),
            username: principal.username.clone(),
            roles: principal.roles.clone(),
            memberships: normalize_memberships(
                claims.get("memberships"),
                &principal.org_id,
                &principal.user_id,
            ),
            expiry: claims.get("exp").and_then(expiry_seconds),
            session_id: principal.session_id.clone().unwrap_or_default(),
            authz_version: claims.get("av").map_or(0, authz_version),
        }
    }

    /// True once `now` (unix seconds) is past the token's expiry. A token without an expiry never expires here
    /// (the verifier requires one, so this is unreachable for a verified token).
    pub fn is_expired(&self, now: i64) -> bool {
        self.expiry.is_some_and(|expiry| now >= expiry)
    }
}

/// `exp` is a NumericDate: an integer or a float of seconds.
fn expiry_seconds(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
}

/// The `av` claim counts only when it is a positive whole number (Go: `f >= 1 && f == float64(int64(f))`).
fn authz_version(value: &Value) -> i64 {
    match value {
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                return if int >= 1 { int } else { 0 };
            }
            match number.as_f64() {
                Some(f) if f >= 1.0 && f.is_finite() && f == f.trunc() && f < i64::MAX as f64 => {
                    f as i64
                }
                _ => 0,
            }
        }
        _ => 0,
    }
}

/// Turn the raw `memberships` claim into the list presence iterates, and GUARANTEE the caller's current
/// membership is in it (`normalizeMemberships`).
///
/// * Claim absent: tokens minted before it existed stay valid for their full TTL and keep single-org presence.
/// * Claim present but missing the current org: it is a snapshot from mint time, and this is the one membership
///   known first-hand from a verified `sub` + `org_id`.
/// * Malformed entries are DROPPED, not repaired: an entry with an empty user id would add a blank member to an
///   org's online set, which surfaces as a ghost nobody can account for.
///
/// Duplicates are dropped so a claim that already lists the current membership does not make presence write it
/// twice; first-seen order is kept.
pub fn normalize_memberships(raw: Option<&Value>, org_id: &str, user_id: &str) -> Vec<Membership> {
    let mut out = Vec::new();
    let mut seen: HashSet<Membership> = HashSet::new();
    let mut add = |membership: Membership| {
        if membership.org_id.is_empty()
            || membership.user_id.is_empty()
            || seen.contains(&membership)
        {
            return;
        }
        seen.insert(membership.clone());
        out.push(membership);
    };
    if let Some(Value::Array(entries)) = raw {
        for entry in entries {
            let Value::Object(object) = entry else {
                continue;
            };
            let org = object.get("o").and_then(Value::as_str).unwrap_or_default();
            let user = object.get("u").and_then(Value::as_str).unwrap_or_default();
            add(Membership {
                org_id: org.to_owned(),
                user_id: user.to_owned(),
            });
        }
    }
    add(Membership {
        org_id: org_id.to_owned(),
        user_id: user_id.to_owned(),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(org: &str, user: &str) -> Membership {
        Membership {
            org_id: org.to_owned(),
            user_id: user.to_owned(),
        }
    }

    #[test]
    fn an_absent_claim_falls_back_to_the_single_current_membership() {
        assert_eq!(normalize_memberships(None, "o1", "u1"), [m("o1", "u1")]);
        assert_eq!(
            normalize_memberships(Some(&json!("garbage")), "o1", "u1"),
            [m("o1", "u1")]
        );
        assert_eq!(
            normalize_memberships(Some(&json!({"o": "x"})), "o1", "u1"),
            [m("o1", "u1")]
        );
    }

    #[test]
    fn the_current_membership_is_always_present_even_when_the_snapshot_lacks_it() {
        let raw = json!([{"o": "o2", "u": "u2"}, {"o": "o3", "u": "u3"}]);
        assert_eq!(
            normalize_memberships(Some(&raw), "o1", "u1"),
            [m("o2", "u2"), m("o3", "u3"), m("o1", "u1")]
        );
    }

    #[test]
    fn a_claim_that_already_lists_the_current_membership_does_not_duplicate_it() {
        let raw = json!([{"o": "o1", "u": "u1"}, {"o": "o2", "u": "u2"}, {"o": "o1", "u": "u1"}]);
        assert_eq!(
            normalize_memberships(Some(&raw), "o1", "u1"),
            [m("o1", "u1"), m("o2", "u2")]
        );
    }

    #[test]
    fn half_formed_entries_are_dropped_not_repaired() {
        let raw = json!([
            {"o": "o2", "u": ""},
            {"o": "", "u": "u3"},
            {"o": "o4"},
            {"u": "u5"},
            {"o": 7, "u": "u6"},
            "not-an-object",
            null,
            {"o": "o8", "u": "u8"}
        ]);
        assert_eq!(
            normalize_memberships(Some(&raw), "o1", "u1"),
            [m("o8", "u8"), m("o1", "u1")],
            "an empty user id would add a blank member (a ghost) to an org's online set"
        );
    }

    #[test]
    fn the_same_user_in_two_orgs_and_two_users_in_one_org_are_distinct_memberships() {
        let raw = json!([{"o": "o1", "u": "ua"}, {"o": "o2", "u": "ua"}, {"o": "o1", "u": "ub"}]);
        assert_eq!(normalize_memberships(Some(&raw), "o9", "u9").len(), 4);
    }

    #[test]
    fn claims_are_derived_from_the_verified_principal_and_claim_map() {
        let principal = Principal {
            user_id: "u1".to_owned(),
            org_id: "o1".to_owned(),
            roles: vec!["member".to_owned()],
            username: "ada".to_owned(),
            session_id: Some("sid-1".to_owned()),
        };
        let verified = json!({
            "sub": "u1", "org_id": "o1", "exp": 1_900_000_000, "av": 7,
            "memberships": [{"o": "o2", "u": "u2"}]
        });
        let claims = Claims::from_verified(&principal, verified.as_object().unwrap());
        assert_eq!(claims.user_id, "u1");
        assert_eq!(claims.org_id, "o1");
        assert_eq!(claims.username, "ada");
        assert_eq!(claims.roles, ["member"]);
        assert_eq!(claims.session_id, "sid-1");
        assert_eq!(claims.expiry, Some(1_900_000_000));
        assert_eq!(claims.authz_version, 7);
        assert_eq!(claims.memberships, [m("o2", "u2"), m("o1", "u1")]);
        assert!(!claims.is_expired(1_899_999_999));
        assert!(claims.is_expired(1_900_000_000));
    }

    #[test]
    fn a_token_without_sid_av_or_memberships_still_yields_usable_claims() {
        let principal = Principal {
            user_id: "u1".to_owned(),
            org_id: "o1".to_owned(),
            roles: Vec::new(),
            username: String::new(),
            session_id: None,
        };
        let claims = Claims::from_verified(&principal, json!({"sub": "u1"}).as_object().unwrap());
        assert_eq!(claims.session_id, "");
        assert_eq!(claims.authz_version, 0);
        assert_eq!(claims.expiry, None);
        assert!(!claims.is_expired(i64::MAX));
        assert_eq!(claims.memberships, [m("o1", "u1")]);
    }

    #[test]
    fn the_authorization_version_counts_only_as_a_positive_whole_number() {
        assert_eq!(authz_version(&json!(1)), 1);
        assert_eq!(authz_version(&json!(41)), 41);
        assert_eq!(authz_version(&json!(3.0)), 3);
        assert_eq!(authz_version(&json!(0)), 0);
        assert_eq!(authz_version(&json!(-5)), 0);
        assert_eq!(authz_version(&json!(2.5)), 0);
        assert_eq!(authz_version(&json!("7")), 0);
        assert_eq!(authz_version(&json!(null)), 0);
    }

    #[test]
    fn a_float_expiry_is_accepted() {
        assert_eq!(expiry_seconds(&json!(1_900_000_000.9)), Some(1_900_000_000));
        assert_eq!(expiry_seconds(&json!("x")), None);
    }
}
