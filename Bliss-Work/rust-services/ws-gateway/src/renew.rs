//! Token renewal, the port of `services/ws-gateway/internal/server/renew.go` (the pure decisions; the socket
//! loop in `bin/ws-gateway.rs` performs the I/O).
//!
//! The access token is verified at the handshake and again on every ping tick, and a socket whose token has
//! expired is closed. With a 300 s token that used to end every socket within five minutes, because the only
//! thing that ever told a client to renew was a FAILED renewal: a circle nothing could enter. Each forced close
//! cost a reconnect, a presence offline-online flap for the whole org, a replay and a REST resync. The protocol:
//!
//! ```text
//! server -> client  token.refresh.required      shortly before expiry
//! client -> server  auth.renew {token}          a fresh access token
//! server -> client  auth.renewed {expiresAt}    accepted; the socket stays up
//! server -> client  auth.renew_failed {reason}  refused; the client recovers
//! ```
//!
//! One mechanism, driven by the server's own clock, so no client needs a timer and clients that predate the
//! success/failure frames still renew (they already answer `token.refresh.required`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};

use crate::claims::{Claims, Membership};

/// Bounds how many times one expiry is announced. Nudges ride the ping tick, so three cover the lead window
/// with room for a client whose first refresh attempt failed; after that the expiry check closes the socket.
pub const MAX_RENEW_NUDGES: u32 = 3;

/// Default `WS_TOKEN_RENEW_LEAD_SECONDS`: production tokens last 300 s, so 60 s leaves four fifths of the
/// lifetime before the first request.
pub const DEFAULT_RENEW_LEAD_SECONDS: u64 = 60;

/// Failure reasons carried by `auth.renew_failed`: stable wire values (also the `result` label of
/// `ws_token_renewals_total`).
pub const RENEW_INVALID: &str = "invalid";
pub const RENEW_IDENTITY_MISMATCH: &str = "identity_mismatch";
pub const RENEW_SESSION_MISMATCH: &str = "session_mismatch";
pub const RENEW_AUTHZ: &str = "authorization_changed";

pub const RENEW_REQUIRED_FRAME: &str = r#"{"type":"token.refresh.required"}"#;

/// The renewal requests sent for one token expiry. Owned by the socket task alone.
#[derive(Debug, Default)]
pub struct RenewNudge {
    exp: Option<i64>,
    sent: u32,
}

impl RenewNudge {
    /// Whether a renewal request should be sent now (unix seconds), recording it.
    ///
    /// Keyed on the expiry instant: a successful renewal installs a token with a later expiry, which resets the
    /// count, so the next lifetime gets its own requests without any explicit signal from the renewal path.
    pub fn due(&mut self, now: i64, exp: Option<i64>, lead: Duration) -> bool {
        let Some(exp) = exp else {
            return false;
        };
        if lead.is_zero() {
            return false;
        }
        if self.exp != Some(exp) {
            self.exp = Some(exp);
            self.sent = 0;
        }
        if self.sent >= MAX_RENEW_NUDGES {
            return false;
        }
        let lead = i64::try_from(lead.as_secs()).unwrap_or(i64::MAX);
        if now < exp.saturating_sub(lead) || now >= exp {
            return false;
        }
        self.sent += 1;
        true
    }
}

/// Floors a configured lead at two ping intervals: the request can only be sent on a ping tick, so a smaller
/// lead could be missed entirely. Zero stays zero: that is how renewal is switched off.
pub fn effective_renew_lead(lead: Duration, ping_interval: Duration) -> Duration {
    if lead.is_zero() {
        return Duration::ZERO;
    }
    lead.max(ping_interval * 2)
}

/// What to do with a client-supplied replacement token that VERIFIED (signature, issuer, expiry, authorization
/// version, exactly as a handshake token does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewDecision {
    /// Swap the claims in, WITHOUT touching the socket: no close, no presence reset, no replay.
    Accept,
    /// Refuse (`auth.renew_failed` invalid) but keep the socket: the client refreshes and tries once more.
    Invalid,
    /// Not recoverable by trying again: `auth.renew_failed` and CLOSE; the client's reconnect authenticates
    /// from scratch.
    CloseIdentity,
    CloseSession,
}

/// A socket never changes identity, and stays on its own session (refresh-token family) when it was opened by
/// one: otherwise a token from a different login could adopt a socket whose own session was later revoked, and
/// the session-scoped revoke would no longer find it. A replacement that expires EARLIER than the held token
/// would shorten the session and, because its membership list is older, roll membership (and presence) back;
/// an equal expiry is the same token sent twice, which is harmless.
pub fn decide_renewal(
    old: &Claims,
    new: &Claims,
    connection_session: Option<&str>,
) -> RenewDecision {
    if new.user_id != old.user_id {
        return RenewDecision::CloseIdentity;
    }
    if let Some(session) = connection_session.filter(|session| !session.is_empty())
        && new.session_id != session
    {
        return RenewDecision::CloseSession;
    }
    if let (Some(new_exp), Some(old_exp)) = (new.expiry, old.expiry)
        && new_exp < old_exp
    {
        return RenewDecision::Invalid;
    }
    RenewDecision::Accept
}

/// Whether a verification refusal means the holder's authorization changed (or cannot be vouched for), so the
/// socket must not continue under its old claims. `detail` is the `bliss-auth` refusal detail.
pub fn is_authz_refusal(detail: &str) -> bool {
    matches!(detail, "stale_authorization" | "authorization_unavailable")
}

pub fn renew_failed_frame(reason: &str) -> Value {
    json!({"type": "auth.renew_failed", "reason": reason})
}

pub fn renewed_frame(expires_at: i64) -> Value {
    json!({"type": "auth.renewed", "expiresAt": expires_at})
}

/// The presence changes a renewal's membership DELTA implies, by org.
///
/// Before this existed `auth.renew` swapped the claims and stopped there: joining a new org left that org's
/// members unaware this person was connected until their next full reconnect; leaving an org was worse, the
/// person kept showing online and reachable for signalling to every remaining member of an org they had just
/// been removed from, for as long as the socket stayed open. auth-svc's token-refresh contract says a
/// membership change "reaches presence within one token lifetime without a re-login"; this is what makes that
/// true on the gateway side. An org present in both lists (nothing changed) is in neither result.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MembershipDelta {
    pub added: Vec<Membership>,
    pub removed: Vec<Membership>,
}

pub fn membership_delta(old: &[Membership], new: &[Membership]) -> MembershipDelta {
    let old_by_org: HashMap<&str, &Membership> =
        old.iter().map(|m| (m.org_id.as_str(), m)).collect();
    let new_by_org: HashMap<&str, &Membership> =
        new.iter().map(|m| (m.org_id.as_str(), m)).collect();
    // Iterate the original slices (not the maps) so the result order is deterministic.
    MembershipDelta {
        added: new
            .iter()
            .filter(|m| !old_by_org.contains_key(m.org_id.as_str()))
            .cloned()
            .collect(),
        removed: old
            .iter()
            .filter(|m| !new_by_org.contains_key(m.org_id.as_str()))
            .cloned()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PING: Duration = Duration::from_secs(20);

    fn claims(user: &str, session: &str, expiry: Option<i64>) -> Claims {
        Claims {
            user_id: user.to_owned(),
            org_id: "o1".to_owned(),
            username: String::new(),
            roles: Vec::new(),
            memberships: Vec::new(),
            expiry,
            session_id: session.to_owned(),
            authz_version: 0,
        }
    }

    fn m(org: &str, user: &str) -> Membership {
        Membership {
            org_id: org.to_owned(),
            user_id: user.to_owned(),
        }
    }

    #[test]
    fn the_lead_is_floored_at_two_ping_intervals_and_zero_switches_renewal_off() {
        assert_eq!(
            effective_renew_lead(Duration::from_secs(60), PING),
            Duration::from_secs(60)
        );
        assert_eq!(
            effective_renew_lead(Duration::from_secs(10), PING),
            Duration::from_secs(40)
        );
        assert_eq!(
            effective_renew_lead(Duration::from_secs(40), PING),
            Duration::from_secs(40)
        );
        assert_eq!(effective_renew_lead(Duration::ZERO, PING), Duration::ZERO);
    }

    #[test]
    fn nudges_start_at_the_lead_stop_at_expiry_and_are_bounded() {
        let mut nudge = RenewNudge::default();
        let lead = Duration::from_secs(60);
        let exp = Some(1_000);
        assert!(!nudge.due(939, exp, lead), "before the lead window");
        assert!(nudge.due(940, exp, lead), "the window opens at exp - lead");
        assert!(nudge.due(960, exp, lead));
        assert!(nudge.due(980, exp, lead));
        assert!(!nudge.due(990, exp, lead), "at most three per expiry");
        assert!(!nudge.due(1_000, exp, lead), "never at or after expiry");
    }

    #[test]
    fn a_renewed_token_with_a_later_expiry_resets_the_count() {
        let mut nudge = RenewNudge::default();
        let lead = Duration::from_secs(60);
        for now in [940, 960, 980] {
            assert!(nudge.due(now, Some(1_000), lead));
        }
        assert!(!nudge.due(985, Some(1_000), lead));
        // The client renewed: a new lifetime gets its own requests.
        assert!(!nudge.due(990, Some(1_300), lead), "outside the new window");
        assert!(nudge.due(1_250, Some(1_300), lead));
    }

    #[test]
    fn no_nudges_when_disabled_or_when_the_token_has_no_expiry() {
        let mut nudge = RenewNudge::default();
        assert!(!nudge.due(950, Some(1_000), Duration::ZERO));
        assert!(!nudge.due(950, None, Duration::from_secs(60)));
    }

    #[test]
    fn the_same_user_and_session_with_a_later_or_equal_expiry_is_accepted() {
        let old = claims("u1", "s1", Some(1_000));
        assert_eq!(
            decide_renewal(&old, &claims("u1", "s1", Some(1_300)), Some("s1")),
            RenewDecision::Accept
        );
        assert_eq!(
            decide_renewal(&old, &claims("u1", "s1", Some(1_000)), Some("s1")),
            RenewDecision::Accept
        );
    }

    #[test]
    fn another_user_closes_the_socket() {
        let old = claims("u1", "s1", Some(1_000));
        assert_eq!(
            decide_renewal(&old, &claims("u2", "s1", Some(1_300)), Some("s1")),
            RenewDecision::CloseIdentity
        );
    }

    #[test]
    fn another_session_closes_the_socket_so_a_revoked_session_cannot_be_adopted() {
        let old = claims("u1", "s1", Some(1_000));
        assert_eq!(
            decide_renewal(&old, &claims("u1", "s2", Some(1_300)), Some("s1")),
            RenewDecision::CloseSession
        );
        // A token minted without a session on a socket opened with one is a different session too.
        assert_eq!(
            decide_renewal(&old, &claims("u1", "", Some(1_300)), Some("s1")),
            RenewDecision::CloseSession
        );
    }

    #[test]
    fn a_socket_opened_without_a_session_accepts_any_session_of_the_same_user() {
        let old = claims("u1", "", Some(1_000));
        assert_eq!(
            decide_renewal(&old, &claims("u1", "s9", Some(1_300)), None),
            RenewDecision::Accept
        );
        assert_eq!(
            decide_renewal(&old, &claims("u1", "s9", Some(1_300)), Some("")),
            RenewDecision::Accept
        );
    }

    #[test]
    fn a_replacement_that_expires_earlier_is_refused_without_closing() {
        let old = claims("u1", "s1", Some(1_000));
        assert_eq!(
            decide_renewal(&old, &claims("u1", "s1", Some(999)), Some("s1")),
            RenewDecision::Invalid
        );
    }

    #[test]
    fn identity_is_judged_before_session_before_expiry() {
        let old = claims("u1", "s1", Some(1_000));
        assert_eq!(
            decide_renewal(&old, &claims("u2", "s2", Some(1)), Some("s1")),
            RenewDecision::CloseIdentity
        );
        assert_eq!(
            decide_renewal(&old, &claims("u1", "s2", Some(1)), Some("s1")),
            RenewDecision::CloseSession
        );
    }

    #[test]
    fn only_stale_or_unverifiable_authorization_is_an_authz_refusal() {
        assert!(is_authz_refusal("stale_authorization"));
        assert!(is_authz_refusal("authorization_unavailable"));
        assert!(!is_authz_refusal("organization_suspended"));
        assert!(!is_authz_refusal("invalid token"));
        assert!(!is_authz_refusal("auth keys unavailable"));
    }

    #[test]
    fn the_wire_frames_are_the_documented_shapes() {
        assert_eq!(
            renew_failed_frame(RENEW_AUTHZ),
            json!({"type":"auth.renew_failed","reason":"authorization_changed"})
        );
        assert_eq!(
            renewed_frame(1_300),
            json!({"type":"auth.renewed","expiresAt":1300})
        );
        assert_eq!(
            serde_json::from_str::<Value>(RENEW_REQUIRED_FRAME).unwrap(),
            json!({"type":"token.refresh.required"})
        );
        assert_eq!(
            [
                RENEW_INVALID,
                RENEW_IDENTITY_MISMATCH,
                RENEW_SESSION_MISMATCH,
                RENEW_AUTHZ
            ],
            [
                "invalid",
                "identity_mismatch",
                "session_mismatch",
                "authorization_changed"
            ]
        );
    }

    #[test]
    fn the_membership_delta_names_added_and_removed_orgs_and_ignores_unchanged_ones() {
        let old = [m("a", "ua"), m("b", "ub"), m("c", "uc")];
        let new = [m("b", "ub"), m("c", "uc"), m("d", "ud")];
        let delta = membership_delta(&old, &new);
        assert_eq!(delta.added, [m("d", "ud")]);
        assert_eq!(delta.removed, [m("a", "ua")]);
        assert_eq!(membership_delta(&old, &old), MembershipDelta::default());
    }

    #[test]
    fn an_org_is_keyed_by_org_only_so_a_changed_member_id_in_the_same_org_is_not_a_delta() {
        // Go keys by org id; the membership user id of an org does not change for a person.
        let delta = membership_delta(&[m("a", "u1")], &[m("a", "u2")]);
        assert_eq!(delta, MembershipDelta::default());
    }
}
