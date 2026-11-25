//! AEIV-hosted donations ("Design 1"): the hand-over token claims and the event routing (`billing/donation.py`).
//!
//! BlissWork records the donation and signs its amount into a hand-over token; AEIV hosts the checkout, takes the payment and reports the outcome
//! with signed `donation.*` events. This module holds no payment decision: it builds the token claims exactly as AEIV's contract specifies, and
//! the forwarding of verified snapshots to billing-svc (which owns the donation rows) lives in `aeiv.rs` / `billing_svc.rs`.
//!
//! Token: the SAME format and key set as checkout/manage (`aeiv::mint_handover_token`); only the claims differ. `purpose` is exactly `"donation"`,
//! the amount is integer USD cents, and one `jti` belongs to one donation. Nothing from the browser is ever signed.

use serde_json::{Map, Value, json};

/// The contract allows at most 900 s; we use 600.
pub const TOKEN_TTL_SECONDS: i64 = 600;
pub const MIN_AMOUNT_MINOR: i64 = 100;
/// The contract ceiling; billing-svc enforces the (lower) operational limit.
pub const MAX_AMOUNT_MINOR: i64 = 100_000_000;
pub const CURRENCY: &str = "USD";
pub const EVENT_TYPES: [&str; 4] = [
    "donation.paid",
    "donation.partially_refunded",
    "donation.refunded",
    "donation.disputed",
];
/// Informational only: it never settles anything.
pub const RETURN_PATH: &str = "/app/settings?donation=return";

/// The values cannot form a token AEIV would accept. Never shown to the user verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidDonationClaims(pub &'static str);

impl std::fmt::Display for InvalidDonationClaims {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// `str(uuid.UUID(s))`: Python accepts an optional `urn:` / `uuid:` prefix, braces and hyphens anywhere, then exactly 32 hex digits.
pub fn canonical_uuid(raw: &str) -> Option<String> {
    let s = raw.replace("urn:", "").replace("uuid:", "");
    let hex: String = s.trim_matches(['{', '}']).replace('-', "");
    if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let h = hex.to_ascii_lowercase();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    ))
}

/// `^[A-Za-z0-9_.:-]{1,64}$` (Python's `$` also matches before one trailing newline).
fn org_id_ok(org_id: &str) -> bool {
    let s = org_id.strip_suffix('\n').unwrap_or(org_id);
    (1..=64).contains(&s.chars().count())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

/// An amount is valid only as an integer JSON number (not a float, string, bool or null) within the contract range.
fn amount_ok(v: &Value) -> Option<i64> {
    let n = match v {
        Value::Number(n) => n.as_i64()?,
        _ => return None,
    };
    (MIN_AMOUNT_MINOR..=MAX_AMOUNT_MINOR)
        .contains(&n)
        .then_some(n)
}

/// `build_claims`: key order is the legacy dict's (`return_url` last, only when `app_url` is https).
#[allow(clippy::too_many_arguments)]
pub fn build_claims(
    donation_id: &str,
    amount_minor: &Value,
    org_id: &str,
    org_name: &str,
    admin_user_id: &str,
    admin_email: &str,
    jti: &str,
    now: i64,
    app_url: &str,
) -> Result<Map<String, Value>, InvalidDonationClaims> {
    let Some(amount) = amount_ok(amount_minor) else {
        return Err(InvalidDonationClaims(
            "amount_minor must be an integer of USD cents within the contract range",
        ));
    };
    let Some(did) = canonical_uuid(donation_id) else {
        return Err(InvalidDonationClaims("donation_id must be a UUID"));
    };
    let org_name: String = org_name.trim().chars().take(200).collect();
    if !org_id_ok(org_id)
        || org_name.is_empty()
        || !(1..=64).contains(&admin_user_id.chars().count())
        || admin_email.is_empty()
        || !(8..=64).contains(&jti.chars().count())
    {
        return Err(InvalidDonationClaims("identity claims out of range"));
    }
    let mut claims = Map::new();
    for (k, v) in [
        ("purpose", json!("donation")),
        ("org_id", json!(org_id)),
        ("org_name", json!(org_name)),
        ("admin_user_id", json!(admin_user_id)),
        ("admin_email", json!(admin_email)),
        ("jti", json!(jti)),
        ("iat", json!(now)),
        ("exp", json!(now + TOKEN_TTL_SECONDS)),
        ("donation_id", json!(did)),
        ("amount_minor", json!(amount)),
        ("currency", json!(CURRENCY)),
    ] {
        claims.insert(k.to_owned(), v);
    }
    // AEIV ignores anything else; we build it, the browser never supplies it.
    let base = app_url.trim_end_matches('/');
    if base.starts_with("https://") {
        claims.insert(
            "return_url".to_owned(),
            json!(format!("{base}{RETURN_PATH}")),
        );
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(over: impl FnOnce(&mut Args)) -> Result<Map<String, Value>, InvalidDonationClaims> {
        let mut a = Args {
            donation_id: "018f3b1e-7c3a-7b3e-8a11-0123456789ab".into(),
            amount: json!(2500),
            org_id: "org_123".into(),
            org_name: "Acme Ltd".into(),
            admin_user_id: "user_9".into(),
            admin_email: "admin@acme.test".into(),
            jti: "a".repeat(32),
            app_url: "https://app.example.test".into(),
        };
        over(&mut a);
        build_claims(
            &a.donation_id,
            &a.amount,
            &a.org_id,
            &a.org_name,
            &a.admin_user_id,
            &a.admin_email,
            &a.jti,
            1_800_000_000,
            &a.app_url,
        )
    }

    struct Args {
        donation_id: String,
        amount: Value,
        org_id: String,
        org_name: String,
        admin_user_id: String,
        admin_email: String,
        jti: String,
        app_url: String,
    }

    #[test]
    fn claims_carry_exactly_the_contracts_fields_in_order() {
        let c = claims(|_| {}).expect("claims");
        let keys: Vec<&str> = c.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "purpose",
                "org_id",
                "org_name",
                "admin_user_id",
                "admin_email",
                "jti",
                "iat",
                "exp",
                "donation_id",
                "amount_minor",
                "currency",
                "return_url"
            ]
        );
        assert_eq!(c["purpose"], "donation");
        assert_eq!(c["currency"], "USD");
        assert_eq!(c["amount_minor"], 2500);
        assert_eq!(c["exp"].as_i64().unwrap() - c["iat"].as_i64().unwrap(), 600);
        assert_eq!(
            c["return_url"],
            "https://app.example.test/app/settings?donation=return"
        );
    }

    #[test]
    fn an_amount_outside_the_contract_cannot_be_signed() {
        for bad in [
            json!(99),
            json!(0),
            json!(-5),
            json!(100_000_001),
            json!(25.5),
            json!(2500.0),
            json!("2500"),
            json!(true),
            Value::Null,
        ] {
            assert!(claims(|a| a.amount = bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_contracts_amount_bounds_are_inclusive() {
        for ok in [100, 2500, 100_000_000] {
            assert_eq!(
                claims(|a| a.amount = json!(ok)).unwrap()["amount_minor"],
                ok
            );
        }
    }

    #[test]
    fn identity_claims_outside_the_contract_are_refused() {
        assert!(claims(|a| a.donation_id = "not-a-uuid".into()).is_err());
        assert!(claims(|a| a.org_id = "bad org!".into()).is_err());
        assert!(claims(|a| a.org_id = "x".repeat(65)).is_err());
        assert!(claims(|a| a.org_name = "  ".into()).is_err());
        assert!(claims(|a| a.admin_user_id = String::new()).is_err());
        assert!(claims(|a| a.admin_user_id = "u".repeat(65)).is_err());
        assert!(claims(|a| a.admin_email = String::new()).is_err());
        assert!(claims(|a| a.jti = "short".into()).is_err());
        assert!(claims(|a| a.jti = "j".repeat(65)).is_err());
        assert!(claims(|a| a.org_id = "x".repeat(64)).is_ok());
    }

    #[test]
    fn the_return_url_is_only_ever_https_and_built_by_us() {
        assert!(
            !claims(|a| a.app_url = String::new())
                .unwrap()
                .contains_key("return_url")
        );
        assert!(
            !claims(|a| a.app_url = "http://app.example.test".into())
                .unwrap()
                .contains_key("return_url")
        );
        assert_eq!(
            claims(|a| a.app_url = "https://app.example.test/".into()).unwrap()["return_url"],
            "https://app.example.test/app/settings?donation=return"
        );
    }

    #[test]
    fn an_org_name_longer_than_the_contract_allows_is_truncated_not_rejected() {
        let c = claims(|a| a.org_name = "N".repeat(500)).unwrap();
        assert_eq!(c["org_name"].as_str().unwrap().len(), 200);
    }

    #[test]
    fn the_donation_id_is_canonicalised_like_python_uuid() {
        let want = "018f3b1e-7c3a-7b3e-8a11-0123456789ab";
        assert_eq!(canonical_uuid(want).as_deref(), Some(want));
        assert_eq!(
            canonical_uuid("018F3B1E7C3A7B3E8A110123456789AB").as_deref(),
            Some(want)
        );
        assert_eq!(
            canonical_uuid(&format!("{{{want}}}")).as_deref(),
            Some(want)
        );
        assert_eq!(
            canonical_uuid(&format!("urn:uuid:{want}")).as_deref(),
            Some(want)
        );
        assert_eq!(canonical_uuid("../subscriptions/x"), None);
        assert_eq!(canonical_uuid("1' OR '1'='1"), None);
        assert_eq!(canonical_uuid(""), None);
        assert_eq!(canonical_uuid(&want[..35]), None);
    }

    #[test]
    fn event_types_are_exactly_the_four_contract_types() {
        assert_eq!(EVENT_TYPES.len(), 4);
        for t in ["donation.failed", "donation.unknown", "donation."] {
            assert!(!EVENT_TYPES.contains(&t));
        }
    }
}
