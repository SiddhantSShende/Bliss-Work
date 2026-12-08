//! Ed25519 signing key, JWKS publication and access-token minting (`app/security/keys.py`).
//!
//! THE token contract every Rust and Python service verifies (`bliss-auth`: EdDSA only, issuer
//! check, 30 s leeway, `sub`/`exp`/`iat` required, NO audience: any truthy `aud` is refused, so none is
//! emitted; `bliss-authz`: integer `av` >= 1 compared with Redis `authz:v:<sub>`):
//!
//! ```text
//! header  {"alg":"EdDSA","kid":"<JWT_KID>","typ":"JWT"}            (PyJWT sorts header keys)
//! payload sub, org_id, roles[], username, plan, jti, iss, iat, exp,
//!         [memberships: [{"o": org, "u": user}, ... <= 24]], [sid], [av]     (this order; compact JSON)
//! ```
//!
//! * `roles` never contains `super_admin` unless the super-admin login asks for it (`allow_super_admin`).
//! * `av` is an INTEGER (`int(authz_version)`); owner decision D-07 (an integral float such as `2.0`)
//!   is moot on the minting side because `av` is only ever written as an integer. It is omitted for
//!   super-admin tokens, which belong to no `users` row.
//! * `memberships` is omitted when empty; `sid` is omitted when unknown.
//! * JWKS: `{"keys":[{kty:OKP, crv:Ed25519, x, kid, alg:EdDSA, use:sig}, ...]}`: the current key and,
//!   during rotation (`JWT_PUBLIC_KEY_PATH_PREVIOUS` + `JWT_KID_PREVIOUS`), the previous public key.
//!
//! Crypto/auth contracts are NOT changed (BW2-03): this is a port of `keys.py`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

use crate::pyjson;

pub const MAX_PRESENCE_MEMBERSHIPS: usize = 24;

/// PKCS#8 v1 prefix for an Ed25519 private key (RFC 8410): the 32-byte seed follows.
const PKCS8_V1_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];
/// SubjectPublicKeyInfo prefix for an Ed25519 public key; the 32 raw bytes follow.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("{0}")]
    Invalid(String),
    #[error("super_admin may only be minted by the super-admin login")]
    SuperAdminNotAllowed,
}

pub struct SigningKeys {
    pair: Ed25519KeyPair,
    kid: String,
    issuer: String,
    default_ttl: i64,
    previous: Option<Value>,
    /// The previous public key, raw, with its kid — what `previous` publishes, kept in a form
    /// that can verify a signature (see [`SigningKeys::verification_key`]).
    previous_raw: Option<([u8; 32], String)>,
}

/// Everything `mint_access_token` takes.
pub struct MintRequest<'a> {
    pub user_id: &'a str,
    pub org_id: &'a str,
    pub roles: &'a [String],
    pub username: &'a str,
    pub plan: &'a str,
    /// `[(org_id, user_id)]`: every ACTIVE membership of the identity, current one included.
    pub memberships: &'a [(String, String)],
    pub session_id: Option<&'a str>,
    pub ttl_seconds: Option<i64>,
    pub authz_version: Option<i64>,
    pub allow_super_admin: bool,
}

impl<'a> MintRequest<'a> {
    pub fn new(user_id: &'a str, org_id: &'a str, roles: &'a [String], username: &'a str) -> Self {
        Self {
            user_id,
            org_id,
            roles,
            username,
            plan: "free",
            memberships: &[],
            session_id: None,
            ttl_seconds: None,
            authz_version: None,
            allow_super_admin: false,
        }
    }
}

fn pem_body(pem: &str) -> Result<Vec<u8>, KeyError> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("-----"))
        .collect();
    STANDARD
        .decode(body.as_bytes())
        .map_err(|_| KeyError::Invalid("key file is not valid PEM".to_owned()))
}

/// Parse an unencrypted PKCS#8 Ed25519 private key (PEM).
pub fn parse_private_pem(pem: &str) -> Result<Ed25519KeyPair, KeyError> {
    if pem.contains("ENCRYPTED") {
        return Err(KeyError::Invalid(
            "JWT_PRIVATE_KEY_PATH must not be password protected".to_owned(),
        ));
    }
    let der = pem_body(pem)?;
    if der.len() == PKCS8_V1_PREFIX.len() + 32 && der.starts_with(&PKCS8_V1_PREFIX) {
        return Ed25519KeyPair::from_seed_unchecked(&der[PKCS8_V1_PREFIX.len()..]).map_err(|_| {
            KeyError::Invalid("JWT_PRIVATE_KEY_PATH is not an Ed25519 private key".to_owned())
        });
    }
    Ed25519KeyPair::from_pkcs8_maybe_unchecked(&der).map_err(|_| {
        KeyError::Invalid("JWT_PRIVATE_KEY_PATH is not an Ed25519 private key".to_owned())
    })
}

/// Parse an Ed25519 SubjectPublicKeyInfo (PEM) into its 32 raw bytes.
pub fn parse_public_pem(pem: &str) -> Result<[u8; 32], KeyError> {
    let der = pem_body(pem)?;
    if der.len() == SPKI_PREFIX.len() + 32 && der.starts_with(&SPKI_PREFIX) {
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&der[SPKI_PREFIX.len()..]);
        return Ok(raw);
    }
    Err(KeyError::Invalid(
        "JWT_PUBLIC_KEY_PATH_PREVIOUS is not an Ed25519 public key".to_owned(),
    ))
}

/// `_jwk_from_public`: key order kty, crv, x, kid, alg, use.
pub fn jwk_from_public(raw: &[u8], kid: &str) -> Value {
    json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "x": URL_SAFE_NO_PAD.encode(raw),
        "kid": kid,
        "alg": "EdDSA",
        "use": "sig",
    })
}

impl SigningKeys {
    pub fn new(
        pair: Ed25519KeyPair,
        kid: impl Into<String>,
        issuer: impl Into<String>,
        default_ttl: i64,
        previous: Option<([u8; 32], String)>,
    ) -> Self {
        Self {
            pair,
            kid: kid.into(),
            issuer: issuer.into(),
            default_ttl,
            previous: previous
                .as_ref()
                .map(|(raw, kid)| jwk_from_public(raw, kid)),
            previous_raw: previous,
        }
    }

    /// Read the key files named by the settings. Fails fast (startup), as `jwks()` does in the lifespan.
    pub fn load(settings: &crate::config::Settings) -> Result<Self, KeyError> {
        let pem = std::fs::read_to_string(&settings.jwt_private_key_path)
            .map_err(|_| KeyError::Invalid("cannot read JWT_PRIVATE_KEY_PATH".to_owned()))?;
        let pair = parse_private_pem(&pem)?;
        let previous = if !settings.jwt_public_key_path_previous.is_empty()
            && !settings.jwt_kid_previous.is_empty()
        {
            let pem =
                std::fs::read_to_string(&settings.jwt_public_key_path_previous).map_err(|_| {
                    KeyError::Invalid("cannot read JWT_PUBLIC_KEY_PATH_PREVIOUS".to_owned())
                })?;
            Some((parse_public_pem(&pem)?, settings.jwt_kid_previous.clone()))
        } else {
            None
        };
        Ok(Self::new(
            pair,
            settings.jwt_kid.clone(),
            settings.jwt_issuer.clone(),
            settings.jwt_access_ttl_seconds,
            previous,
        ))
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    pub fn public_raw(&self) -> &[u8] {
        self.pair.public_key().as_ref()
    }

    /// The public key for `kid` IF this process itself publishes it (the current key, or the
    /// previous one while its kid differs), else `None` so the caller falls back to the JWKS cache.
    ///
    /// auth-svc is the issuer: verifying its own access tokens through an HTTP fetch of its own
    /// `/.well-known/jwks.json` (a compose service name, so DNS and a round-robin to some replica)
    /// made every authenticated route a 503 whenever that self-call failed after the cache expired.
    /// Same keys, same kid match; the signature/issuer/expiry checks are unchanged.
    pub fn verification_key(&self, kid: &str) -> Option<[u8; 32]> {
        if kid.is_empty() {
            return None;
        }
        if kid == self.kid {
            return <[u8; 32]>::try_from(self.public_raw()).ok();
        }
        self.previous_raw
            .as_ref()
            .filter(|(_, previous_kid)| previous_kid == kid)
            .map(|(raw, _)| *raw)
    }

    /// `jwks()`: current key, plus the previous one while its kid differs.
    pub fn jwks(&self) -> Value {
        let mut keys = vec![jwk_from_public(self.public_raw(), &self.kid)];
        if let Some(previous) = &self.previous
            && previous.get("kid").and_then(Value::as_str) != Some(self.kid.as_str())
        {
            keys.push(previous.clone());
        }
        json!({ "keys": keys })
    }

    /// `mint_access_token`: returns `(signed JWT, expires_in_seconds)`.
    pub fn mint(&self, request: &MintRequest<'_>) -> Result<(String, i64), KeyError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| KeyError::Invalid("clock before 1970".to_owned()))?
            .as_secs() as i64;
        self.mint_at(request, now, &uuid::Uuid::new_v4().to_string())
    }

    /// As [`Self::mint`] with an injected clock and `jti` (tests).
    pub fn mint_at(
        &self,
        request: &MintRequest<'_>,
        now: i64,
        jti: &str,
    ) -> Result<(String, i64), KeyError> {
        if request.roles.iter().any(|r| r == "super_admin") && !request.allow_super_admin {
            return Err(KeyError::SuperAdminNotAllowed);
        }
        let ttl = request.ttl_seconds.unwrap_or(self.default_ttl);
        let mut claims = serde_json::Map::new();
        claims.insert("sub".into(), json!(request.user_id));
        claims.insert("org_id".into(), json!(request.org_id));
        claims.insert("roles".into(), json!(request.roles));
        claims.insert("username".into(), json!(request.username));
        claims.insert("plan".into(), json!(request.plan));
        claims.insert("jti".into(), json!(jti));
        claims.insert("iss".into(), json!(self.issuer));
        claims.insert("iat".into(), json!(now));
        claims.insert("exp".into(), json!(now + ttl));
        if !request.memberships.is_empty() {
            let list: Vec<Value> = request
                .memberships
                .iter()
                .take(MAX_PRESENCE_MEMBERSHIPS)
                .map(|(o, u)| json!({"o": o, "u": u}))
                .collect();
            claims.insert("memberships".into(), Value::Array(list));
        }
        if let Some(sid) = request.session_id.filter(|s| !s.is_empty()) {
            claims.insert("sid".into(), json!(sid));
        }
        if let Some(av) = request.authz_version {
            claims.insert("av".into(), json!(av));
        }
        // PyJWT sorts the header keys.
        let header = format!(
            r#"{{"alg":"EdDSA","kid":{},"typ":"JWT"}}"#,
            pyjson::dumps_compact(&json!(self.kid))
        );
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.as_bytes()),
            URL_SAFE_NO_PAD.encode(pyjson::dumps_compact(&Value::Object(claims)).as_bytes())
        );
        let signature = self.pair.sign(signing_input.as_bytes());
        Ok((
            format!(
                "{signing_input}.{}",
                URL_SAFE_NO_PAD.encode(signature.as_ref())
            ),
            ttl,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bliss_auth::jwt;

    fn keys() -> SigningKeys {
        // A fixed seed: tests must not depend on a key file.
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).expect("seed");
        SigningKeys::new(pair, "kid-1", "task-board", 300, None)
    }

    #[test]
    fn minted_token_verifies_with_the_shared_verifier_and_carries_the_contract_claims() {
        let k = keys();
        let roles = vec!["org_admin".to_owned()];
        let memberships = vec![("o1".to_owned(), "u1".to_owned())];
        let mut req = MintRequest::new("u1", "o1", &roles, "alice");
        req.plan = "trial";
        req.memberships = &memberships;
        req.session_id = Some("fam-1");
        req.authz_version = Some(4);
        let (token, ttl) = k.mint_at(&req, 1_700_000_000, "jti-1").expect("mint");
        assert_eq!(ttl, 300);
        let mut raw = [0u8; 32];
        raw.copy_from_slice(k.public_raw());
        let claims =
            jwt::decode(&token, &raw, "task-board", 30.0, 1_700_000_010.0).expect("verifies");
        assert_eq!(claims["sub"], "u1");
        assert_eq!(claims["org_id"], "o1");
        assert_eq!(claims["av"], 4);
        assert_eq!(claims["sid"], "fam-1");
        assert_eq!(claims["memberships"][0]["o"], "o1");
        assert!(claims.get("aud").is_none());
        let header = jwt::unverified_header(&token).expect("header");
        assert_eq!(header["kid"], "kid-1");
        assert_eq!(header["alg"], "EdDSA");
    }

    #[test]
    fn super_admin_is_refused_unless_explicitly_allowed() {
        let k = keys();
        let roles = vec!["super_admin".to_owned()];
        let mut req = MintRequest::new("sa", "-", &roles, "root");
        assert!(matches!(
            k.mint_at(&req, 1, "j"),
            Err(KeyError::SuperAdminNotAllowed)
        ));
        req.allow_super_admin = true;
        assert!(k.mint_at(&req, 1, "j").is_ok());
    }

    #[test]
    fn optional_claims_are_omitted() {
        let k = keys();
        let roles: Vec<String> = vec![];
        let req = MintRequest::new("u", "o", &roles, "n");
        let (token, _) = k.mint_at(&req, 100, "j").expect("mint");
        let payload = token.split('.').nth(1).expect("payload");
        let bytes = URL_SAFE_NO_PAD.decode(payload).expect("b64");
        let v: Value = serde_json::from_slice(&bytes).expect("json");
        assert!(v.get("av").is_none() && v.get("sid").is_none() && v.get("memberships").is_none());
    }

    #[test]
    fn jwks_lists_previous_key_only_when_kid_differs() {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[1u8; 32]).expect("seed");
        let k = SigningKeys::new(pair, "new", "iss", 300, Some(([9u8; 32], "old".to_owned())));
        let set = k.jwks();
        assert_eq!(set["keys"].as_array().map(Vec::len), Some(2));
        assert_eq!(set["keys"][0]["kid"], "new");
        assert_eq!(set["keys"][1]["kid"], "old");
        let pair = Ed25519KeyPair::from_seed_unchecked(&[1u8; 32]).expect("seed");
        let same = SigningKeys::new(
            pair,
            "same",
            "iss",
            300,
            Some(([9u8; 32], "same".to_owned())),
        );
        assert_eq!(same.jwks()["keys"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn verification_key_resolves_every_published_key_and_nothing_else() {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[3u8; 32]).expect("seed");
        let current_pub: [u8; 32] = pair.public_key().as_ref().try_into().expect("32 bytes");
        let previous_pub = [9u8; 32];
        let k = SigningKeys::new(
            pair,
            "new",
            "iss",
            300,
            Some((previous_pub, "old".to_owned())),
        );
        // Two ACTIVE verification keys: both resolve, each to its own bytes.
        assert_eq!(k.verification_key("new"), Some(current_pub));
        assert_eq!(k.verification_key("old"), Some(previous_pub));
        // Parity with what the JWKS endpoint serves.
        for jwk in k.jwks()["keys"].as_array().expect("keys") {
            let kid = jwk["kid"].as_str().expect("kid");
            let raw = k.verification_key(kid).expect("published => resolvable");
            assert_eq!(&jwk_from_public(&raw, kid), jwk);
        }
        // Not published => not resolved locally (falls back to the JWKS cache).
        assert_eq!(k.verification_key("retired"), None);
        assert_eq!(k.verification_key(""), None);
        // No previous key configured.
        let alone = keys();
        assert!(alone.verification_key("kid-1").is_some());
        assert_eq!(alone.verification_key("old"), None);
    }

    #[test]
    fn rotation_old_tokens_verify_until_the_previous_key_is_retired() {
        let old_pair = Ed25519KeyPair::from_seed_unchecked(&[1u8; 32]).expect("seed");
        let old_pub: [u8; 32] = old_pair.public_key().as_ref().try_into().expect("32");
        let roles = vec!["member".to_owned()];
        let req = MintRequest::new("u1", "o1", &roles, "alice");
        // 1. A signs.
        let a = SigningKeys::new(old_pair, "A", "iss", 300, None);
        let (old_token, _) = a.mint_at(&req, 1_700_000_000, "j1").expect("mint");
        // 2. Rollover: B signs, A is published as the previous key.
        let b_pair = Ed25519KeyPair::from_seed_unchecked(&[2u8; 32]).expect("seed");
        let b = SigningKeys::new(b_pair, "B", "iss", 300, Some((old_pub, "A".to_owned())));
        let key_for = |k: &SigningKeys, token: &str| {
            let kid = jwt::unverified_header(token).expect("header")["kid"]
                .as_str()
                .expect("kid")
                .to_owned();
            k.verification_key(&kid)
        };
        let key = key_for(&b, &old_token).expect("old kid still resolves during the overlap");
        assert!(jwt::decode(&old_token, &key, "iss", 30.0, 1_700_000_010.0).is_ok());
        // 3. A is retired: its tokens no longer resolve locally (=> JWKS cache => 401 unknown key).
        let b_pair = Ed25519KeyPair::from_seed_unchecked(&[2u8; 32]).expect("seed");
        let b_alone = SigningKeys::new(b_pair, "B", "iss", 300, None);
        assert_eq!(key_for(&b_alone, &old_token), None);
        // A token signed by A never verifies under B's key (a wrong key under a published kid is rejected).
        let b_key = b.verification_key("B").expect("B");
        assert!(jwt::decode(&old_token, &b_key, "iss", 30.0, 1_700_000_010.0).is_err());
    }

    #[test]
    fn pkcs8_v1_pem_round_trip() {
        let mut der = PKCS8_V1_PREFIX.to_vec();
        der.extend_from_slice(&[5u8; 32]);
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(&der)
        );
        assert!(parse_private_pem(&pem).is_ok());
        assert!(
            parse_private_pem("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----")
                .is_err()
        );
    }
}
