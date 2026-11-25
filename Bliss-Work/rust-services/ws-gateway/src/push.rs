//! `/internal/push` authentication and authorization, ported from `services/ws-gateway/internal/push`
//! (`svcjwt.go`, `replay.go`, the wire types of `push.go`) and `internal/server/push.go`.
//!
//! Two factors: `X-Internal-Token` says "an internal caller"; a short-lived Ed25519-signed JWT
//! (`X-Internal-Push-JWT`) says WHICH caller, for THIS exact request body, ONCE.
//!
//! * The role is the role whose configured PUBLIC KEY verified the signature, never a claim in the token;
//!   the token's `sub` must agree with it. `X-Internal-Caller` is only a cross-check.
//! * The token carries `iss=ws-gateway`, `aud=["ws-gateway-internal-push"]`, `sub=<role>`, a `jti`, `iat`,
//!   `exp` (at most 60 s after `iat`; minted with 30 s) and `bh`, the base64url SHA-256 of the exact body.
//! * 5 s clock skew is tolerated.
//! * A token id is accepted once per node (in-memory, bounded at 250,000 ids, failing CLOSED when full).
//!   KNOWN LIMIT, same as legacy: per node and per process, so a captured request can be replayed to
//!   another node within its remaining life, and a restart forgets everything.
//! * A request that carries a signed credential is judged on that credential ALONE; there is no fallback to
//!   the header form after an invalid signature (that would let a caller probe the weaker check). With no
//!   credential, only `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` plus a role with NO configured verify key is
//!   accepted: once a role has a key, the unsigned form is a downgrade attempt and is refused.
//!
//! Wire-compatible with the Go signer and verifier (tokens minted here verify there and vice versa):
//! EdDSA, `{"alg":"EdDSA","typ":"JWT"}`, `aud` as an array, NumericDate integers, unpadded base64url.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::{Value, json};

pub const PATH: &str = "/internal/push";
pub const TOKEN_HEADER: &str = "X-Internal-Token";
pub const CALLER_HEADER: &str = "X-Internal-Caller";
pub const PUSH_JWT_HEADER: &str = "X-Internal-Push-JWT";
pub const CALLER_DELIVERY_SVC: &str = "delivery-svc";
pub const CALLER_GATEWAY_PEER: &str = "ws-gateway-peer";
pub const MAX_BATCH_RECIPIENTS: usize = 50_000;
pub const MAX_BODY_BYTES: usize = 8 << 20;

const ISSUER: &str = "ws-gateway";
const AUDIENCE: &str = "ws-gateway-internal-push";
const BODY_HASH_CLAIM: &str = "bh";
const TTL_SECONDS: u64 = 30;
const MAX_LIFETIME_SECONDS: i64 = 60;
const SKEW_SECONDS: i64 = 5;
pub const DEFAULT_REPLAY_GUARD_SIZE: usize = 250_000;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PushError {
    #[error("push: {0}")]
    Invalid(String),
    #[error("push: token already used")]
    Replayed,
    #[error("push: replay guard saturated")]
    ReplayGuardFull,
}

fn invalid(message: impl Into<String>) -> PushError {
    PushError::Invalid(message.into())
}

/// `BodyHash`: base64url (no padding) SHA-256 of the exact request body.
pub fn body_hash(body: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, body).as_ref())
}

fn decode_key_b64(value: &str) -> Result<Vec<u8>, base64::DecodeError> {
    STANDARD
        .decode(value)
        .or_else(|_| STANDARD_NO_PAD.decode(value))
}

/// An Ed25519 signing key: a 32-byte seed, or a 64-byte private key (seed then public key), base64.
pub struct SigningKey(Ed25519KeyPair);

impl SigningKey {
    pub fn parse(b64: &str) -> Result<Self, PushError> {
        let raw = decode_key_b64(b64.trim())
            .map_err(|error| invalid(format!("decode signing key: {error}")))?;
        let seed = match raw.len() {
            32 => &raw[..],
            64 => &raw[..32],
            other => {
                return Err(invalid(format!(
                    "signing key must be 32 or 64 bytes, got {other}"
                )));
            }
        };
        Ed25519KeyPair::from_seed_unchecked(seed)
            .map(Self)
            .map_err(|_| invalid("signing key rejected"))
    }

    pub fn from_seed(seed: &[u8]) -> Result<Self, PushError> {
        Ed25519KeyPair::from_seed_unchecked(seed)
            .map(Self)
            .map_err(|_| invalid("signing key rejected"))
    }
}

/// A role's Ed25519 public key (32 bytes, base64).
pub fn parse_verify_key(b64: &str) -> Result<Vec<u8>, PushError> {
    let raw = decode_key_b64(b64.trim())
        .map_err(|error| invalid(format!("decode verify key: {error}")))?;
    if raw.len() != 32 {
        return Err(invalid(format!(
            "verify key must be 32 bytes, got {}",
            raw.len()
        )));
    }
    Ok(raw)
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

/// `MintPushJWT`: a credential asserting `role`, bound to `body`, valid for 30 seconds.
pub fn mint_push_jwt(role: &str, key: &SigningKey, body: &[u8]) -> Result<String, PushError> {
    mint_at(role, key, body, now_seconds())
}

fn mint_at(role: &str, key: &SigningKey, body: &[u8], now: i64) -> Result<String, PushError> {
    let mut jti = [0u8; 16];
    SystemRandom::new()
        .fill(&mut jti)
        .map_err(|_| invalid("jti"))?;
    let header = json!({"alg": "EdDSA", "typ": "JWT"});
    let claims = json!({
        "iss": ISSUER,
        "aud": [AUDIENCE],
        "sub": role,
        "jti": URL_SAFE_NO_PAD.encode(jti),
        "iat": now,
        "exp": now + i64::try_from(TTL_SECONDS).unwrap_or(30),
        BODY_HASH_CLAIM: body_hash(body),
    });
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = key.0.sign(signing_input.as_bytes());
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.as_ref())
    ))
}

/// What a verified push token established.
#[derive(Debug, PartialEq, Eq)]
pub struct PushClaims {
    /// The role whose public key verified the signature.
    pub role: String,
    pub id: String,
    pub expires: i64,
}

fn numeric_date(claims: &Value, name: &str) -> Option<i64> {
    let value = claims.get(name)?;
    value
        .as_i64()
        .or_else(|| value.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
}

/// The standard claim checks `jwt.Parse(WithValidate)` performs, with the 5 s skew.
fn validate_standard(claims: &Value, now: i64) -> Result<(), PushError> {
    if claims.get("iss").and_then(Value::as_str) != Some(ISSUER) {
        return Err(invalid("issuer mismatch"));
    }
    let audience_ok = match claims.get("aud") {
        Some(Value::String(single)) => single == AUDIENCE,
        Some(Value::Array(items)) => items.iter().any(|item| item.as_str() == Some(AUDIENCE)),
        _ => false,
    };
    if !audience_ok {
        return Err(invalid("audience mismatch"));
    }
    if let Some(exp) = numeric_date(claims, "exp")
        && now > exp + SKEW_SECONDS
    {
        return Err(invalid("token is expired"));
    }
    if let Some(nbf) = numeric_date(claims, "nbf")
        && now + SKEW_SECONDS < nbf
    {
        return Err(invalid("token is not yet valid"));
    }
    if let Some(iat) = numeric_date(claims, "iat")
        && iat > now + SKEW_SECONDS
    {
        return Err(invalid("token issued in the future"));
    }
    Ok(())
}

/// `checkPushClaims`: the claims signature validation does not cover.
fn check_push_claims(role: &str, claims: &Value, body: &[u8]) -> Result<PushClaims, PushError> {
    if claims.get("sub").and_then(Value::as_str) != Some(role) {
        return Err(invalid("jwt subject does not match signing key role"));
    }
    let id = claims
        .get("jti")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if id.is_empty() {
        return Err(invalid("jwt has no jti"));
    }
    let (iat, exp) = (
        numeric_date(claims, "iat").unwrap_or(0),
        numeric_date(claims, "exp").unwrap_or(0),
    );
    if iat == 0 || exp == 0 || exp - iat > MAX_LIFETIME_SECONDS {
        return Err(invalid("jwt lifetime missing or too long"));
    }
    let got = claims
        .get(BODY_HASH_CLAIM)
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !constant_time_eq(got.as_bytes(), body_hash(body).as_bytes()) {
        return Err(invalid("jwt is not bound to this request body"));
    }
    Ok(PushClaims {
        role: role.to_owned(),
        id: id.to_owned(),
        expires: exp,
    })
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// `VerifyPushJWT`. Fails closed on an empty token, an empty key set, a signature matching no key, an
/// expired or over-long-lived token, a wrong audience or issuer, a missing `jti`, or a body mismatch.
pub fn verify_push_jwt(
    token: &str,
    keys: &HashMap<String, Vec<u8>>,
    body: &[u8],
) -> Result<PushClaims, PushError> {
    verify_at(token, keys, body, now_seconds())
}

fn verify_at(
    token: &str,
    keys: &HashMap<String, Vec<u8>>,
    body: &[u8],
    now: i64,
) -> Result<PushClaims, PushError> {
    if token.is_empty() {
        return Err(invalid("empty jwt"));
    }
    if keys.is_empty() {
        return Err(invalid("no verify keys configured"));
    }
    let parts: Vec<&str> = token.split('.').collect();
    let [header_b64, payload_b64, signature_b64] = parts[..] else {
        return Err(invalid("jwt verification failed: malformed token"));
    };
    let signature = URL_SAFE_NO_PAD
        .decode(signature_b64)
        .map_err(|_| invalid("jwt verification failed: bad signature encoding"))?;
    let header: Value = URL_SAFE_NO_PAD
        .decode(header_b64)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or_else(|| invalid("jwt verification failed: bad header"))?;
    if header.get("alg").and_then(Value::as_str) != Some("EdDSA") {
        return Err(invalid("jwt verification failed: unsupported algorithm"));
    }
    let claims: Value = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or_else(|| invalid("jwt verification failed: bad payload"))?;
    let signing_input = format!("{header_b64}.{payload_b64}");

    let mut last = invalid("signature did not match any configured key");
    for (role, public) in keys {
        if UnparsedPublicKey::new(&ED25519, public)
            .verify(signing_input.as_bytes(), &signature)
            .is_err()
        {
            continue;
        }
        if let Err(error) = validate_standard(&claims, now) {
            last = error;
            continue;
        }
        // Once a key has verified the signature, a claim failure is final: other keys are not tried.
        return check_push_claims(role, &claims, body);
    }
    Err(invalid(format!("jwt verification failed: {last}")))
}

/// `ReplayGuard`: makes each push token single-use on this node.
pub struct ReplayGuard {
    seen: Mutex<HashMap<String, i64>>,
    max: usize,
}

impl ReplayGuard {
    pub fn new(max: usize) -> Self {
        Self {
            seen: Mutex::new(HashMap::new()),
            max,
        }
    }

    /// Record a token id until its expiry (plus skew) has passed, or report that it was already used.
    pub fn admit(&self, id: &str, expires: i64) -> Result<(), PushError> {
        self.admit_at(id, expires, now_seconds())
    }

    fn admit_at(&self, id: &str, expires: i64, now: i64) -> Result<(), PushError> {
        let mut seen = self
            .seen
            .lock()
            .map_err(|_| invalid("replay guard poisoned"))?;
        if seen.get(id).is_some_and(|until| *until > now) {
            return Err(PushError::Replayed);
        }
        if seen.len() >= self.max {
            seen.retain(|_, until| *until > now);
            if seen.len() >= self.max {
                // Fail closed: accepting a token it cannot record would make replay possible exactly when
                // something is flooding it.
                return Err(PushError::ReplayGuardFull);
            }
        }
        seen.insert(id.to_owned(), expires + SKEW_SECONDS);
        Ok(())
    }
}

/// Why a push request was refused: the `ws_push_received_total{result}` label and the HTTP status.
#[derive(Debug, PartialEq, Eq)]
pub struct Rejection {
    pub result: &'static str,
    pub status: u16,
}

/// Everything needed to decide who a push caller is.
pub struct PushAuth {
    pub verify_keys: HashMap<String, Vec<u8>>,
    pub allow_legacy: bool,
    pub replay: ReplayGuard,
}

impl PushAuth {
    pub fn new(verify_keys: HashMap<String, Vec<u8>>, allow_legacy: bool) -> Self {
        Self {
            verify_keys,
            allow_legacy,
            replay: ReplayGuard::new(DEFAULT_REPLAY_GUARD_SIZE),
        }
    }

    /// `authenticatePush`: the caller's role, or the refusal to send.
    pub fn authenticate(
        &self,
        jwt: Option<&str>,
        caller_header: Option<&str>,
        body: &[u8],
    ) -> Result<String, Rejection> {
        match jwt.filter(|value| !value.is_empty()) {
            None => self.authenticate_legacy(caller_header),
            Some(token) => {
                let verified = verify_push_jwt(token, &self.verify_keys, body).and_then(|claims| {
                    self.replay
                        .admit(&claims.id, claims.expires)
                        .map(|()| claims)
                });
                match verified {
                    Ok(claims) => {
                        if let Some(claimed) = caller_header
                            .filter(|claimed| !claimed.is_empty() && *claimed != claims.role)
                        {
                            tracing::warn!(claimed, verified = %claims.role, "push: X-Internal-Caller does not match verified signer; verified identity used");
                        }
                        Ok(claims.role)
                    }
                    Err(error) => {
                        // Never logs the token itself.
                        tracing::warn!(error = %error, "push: signed caller identity rejected");
                        let result = match error {
                            PushError::Replayed => "replayed",
                            PushError::ReplayGuardFull => "replay_guard_full",
                            PushError::Invalid(_) => "unauthorized",
                        };
                        Err(Rejection {
                            result,
                            status: 401,
                        })
                    }
                }
            }
        }
    }

    fn authenticate_legacy(&self, caller_header: Option<&str>) -> Result<String, Rejection> {
        let caller = caller_header.unwrap_or_default();
        if !self.allow_legacy {
            return Err(Rejection {
                result: "legacy_rejected",
                status: 401,
            });
        }
        if self.verify_keys.contains_key(caller) {
            // This role is provisioned for signing; an unsigned request claiming it is a downgrade attempt.
            return Err(Rejection {
                result: "downgrade_rejected",
                status: 401,
            });
        }
        if caller != CALLER_DELIVERY_SVC && caller != CALLER_GATEWAY_PEER {
            return Err(Rejection {
                result: "unauthorized",
                status: 401,
            });
        }
        metrics::counter!("ws_push_received_total", "result" => "legacy_header_path").increment(1);
        Ok(caller.to_owned())
    }
}

// ---------------------------------------------------------------------------------------------
// Batch shape and authorization
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Broadcast {
    #[serde(default)]
    pub user_ids: Vec<String>,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    #[serde(default)]
    pub deliveries: Vec<Delivery>,
    #[serde(default)]
    pub broadcast: Option<Broadcast>,
}

/// The event types a gateway peer relays for its own sockets: presence transitions and client-originated
/// signalling frames. The entire vocabulary of the Broadcast shape.
pub fn is_peer_frame(frame_type: &str) -> bool {
    matches!(
        frame_type,
        "presence.online"
            | "presence.offline"
            | "presence.snapshot"
            | "rtc.offer"
            | "rtc.answer"
            | "rtc.ice"
            | "rtc.cancel"
            | "typing"
            | "call.invite"
            | "call.accept"
            | "call.decline"
            | "call.cancel"
            | "call.end"
            | "call.resolved"
    )
}

/// Absent and JSON `null` are the same thing: both are skipped.
pub fn has_payload(payload: &Value) -> bool {
    !payload.is_null()
}

fn payload_type(payload: &Value) -> &str {
    payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// `authorizePushBatch`: which batch shape and event types a verified role may send, in bounded numbers.
pub fn authorize_batch(caller: &str, batch: &Batch) -> Result<(), Rejection> {
    let recipients =
        batch.deliveries.len() + batch.broadcast.as_ref().map_or(0, |b| b.user_ids.len());
    if recipients > MAX_BATCH_RECIPIENTS {
        return Err(Rejection {
            result: "too_large",
            status: 413,
        });
    }
    if !batch.deliveries.is_empty() && caller != CALLER_DELIVERY_SVC {
        return Err(Rejection {
            result: "forbidden",
            status: 403,
        });
    }
    if let Some(broadcast) = &batch.broadcast
        && has_payload(&broadcast.payload)
        && caller != CALLER_GATEWAY_PEER
    {
        return Err(Rejection {
            result: "forbidden",
            status: 403,
        });
    }
    for delivery in &batch.deliveries {
        // A fan-out event is anything the contract produces EXCEPT the peer vocabulary: delivery-svc must not
        // be able to forge presence or a call signalling frame that appears to come from another user.
        if has_payload(&delivery.payload) {
            let kind = payload_type(&delivery.payload);
            if kind.is_empty() || is_peer_frame(kind) {
                return Err(Rejection {
                    result: "forbidden_type",
                    status: 403,
                });
            }
        }
    }
    if let Some(broadcast) = &batch.broadcast
        && has_payload(&broadcast.payload)
        && !is_peer_frame(payload_type(&broadcast.payload))
    {
        return Err(Rejection {
            result: "forbidden_type",
            status: 403,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed() -> [u8; 32] {
        [7u8; 32]
    }

    fn keypair() -> (SigningKey, Vec<u8>) {
        use ring::signature::KeyPair;
        let key = SigningKey::from_seed(&seed()).unwrap();
        let public = key.0.public_key().as_ref().to_vec();
        (key, public)
    }

    fn keys(role: &str, public: Vec<u8>) -> HashMap<String, Vec<u8>> {
        HashMap::from([(role.to_owned(), public)])
    }

    #[test]
    fn a_minted_token_verifies_for_its_role_and_body_only() {
        let (key, public) = keypair();
        let token = mint_at(CALLER_DELIVERY_SVC, &key, b"{\"a\":1}", 1_000).unwrap();
        let claims = verify_at(
            &token,
            &keys(CALLER_DELIVERY_SVC, public.clone()),
            b"{\"a\":1}",
            1_001,
        )
        .unwrap();
        assert_eq!(claims.role, CALLER_DELIVERY_SVC);
        assert_eq!(claims.expires, 1_030);
        assert!(
            verify_at(
                &token,
                &keys(CALLER_DELIVERY_SVC, public.clone()),
                b"{\"a\":2}",
                1_001
            )
            .is_err(),
            "body binding"
        );
        // The role is the KEY's role: the same token under the other role's key slot is a subject mismatch.
        assert!(
            verify_at(
                &token,
                &keys(CALLER_GATEWAY_PEER, public),
                b"{\"a\":1}",
                1_001
            )
            .is_err()
        );
    }

    #[test]
    fn expiry_skew_and_lifetime_are_enforced() {
        let (key, public) = keypair();
        let set = keys(CALLER_DELIVERY_SVC, public);
        let token = mint_at(CALLER_DELIVERY_SVC, &key, b"x", 1_000).unwrap();
        assert!(
            verify_at(&token, &set, b"x", 1_035).is_ok(),
            "exp + 5 s skew still accepted"
        );
        assert!(verify_at(&token, &set, b"x", 1_036).is_err(), "expired");
        assert!(
            verify_at(&token, &set, b"x", 990).is_err(),
            "issued more than the skew in the future"
        );
    }

    #[test]
    fn malformed_tokens_and_empty_key_sets_fail_closed() {
        let (_, public) = keypair();
        assert!(verify_at("", &keys("r", public.clone()), b"", 0).is_err());
        assert!(verify_at("a.b", &keys("r", public.clone()), b"", 0).is_err());
        assert!(verify_at("a.b.c", &HashMap::new(), b"", 0).is_err());
        assert!(verify_at("a.b.c", &keys("r", public), b"", 0).is_err());
    }

    #[test]
    fn a_wrong_key_never_verifies() {
        let (key, _) = keypair();
        let other = SigningKey::from_seed(&[9u8; 32]).unwrap();
        use ring::signature::KeyPair;
        let other_public = other.0.public_key().as_ref().to_vec();
        let token = mint_at(CALLER_DELIVERY_SVC, &key, b"x", 1_000).unwrap();
        assert!(
            verify_at(
                &token,
                &keys(CALLER_DELIVERY_SVC, other_public),
                b"x",
                1_001
            )
            .is_err()
        );
    }

    #[test]
    fn the_replay_guard_is_single_use_bounded_and_fails_closed() {
        let guard = ReplayGuard::new(2);
        assert_eq!(guard.admit_at("a", 100, 50), Ok(()));
        assert_eq!(guard.admit_at("a", 100, 60), Err(PushError::Replayed));
        assert_eq!(guard.admit_at("b", 100, 60), Ok(()));
        assert_eq!(
            guard.admit_at("c", 100, 60),
            Err(PushError::ReplayGuardFull),
            "full and nothing expired"
        );
        assert_eq!(
            guard.admit_at("c", 200, 106),
            Ok(()),
            "expired ids (exp + skew) are reclaimed"
        );
        assert_eq!(
            guard.admit_at("a", 300, 106),
            Ok(()),
            "an id may be reused once its window has passed"
        );
    }

    #[test]
    fn keys_parse_in_padded_and_unpadded_base64() {
        let raw = [1u8; 32];
        assert_eq!(parse_verify_key(&STANDARD.encode(raw)).unwrap(), raw);
        assert_eq!(parse_verify_key(&STANDARD_NO_PAD.encode(raw)).unwrap(), raw);
        assert!(parse_verify_key(&STANDARD.encode([1u8; 31])).is_err());
        assert!(SigningKey::parse(&STANDARD.encode(seed())).is_ok());
        assert!(SigningKey::parse(&STANDARD.encode([0u8; 64])).is_ok());
        assert!(SigningKey::parse(&STANDARD.encode([0u8; 40])).is_err());
    }

    fn auth(allow_legacy: bool, public: Option<Vec<u8>>) -> PushAuth {
        let keys = public
            .map(|p| keys(CALLER_DELIVERY_SVC, p))
            .unwrap_or_default();
        PushAuth::new(keys, allow_legacy)
    }

    #[test]
    fn legacy_header_auth_needs_opt_in_a_known_role_and_no_configured_key() {
        let off = auth(false, None);
        assert_eq!(
            off.authenticate(None, Some(CALLER_DELIVERY_SVC), b"")
                .unwrap_err()
                .result,
            "legacy_rejected"
        );
        let on = auth(true, None);
        assert_eq!(
            on.authenticate(None, Some(CALLER_DELIVERY_SVC), b"")
                .unwrap(),
            CALLER_DELIVERY_SVC
        );
        assert_eq!(
            on.authenticate(None, Some("gateway-peer"), b"")
                .unwrap_err()
                .result,
            "unauthorized",
            "the Go constant is ws-gateway-peer"
        );
        assert_eq!(
            on.authenticate(None, None, b"").unwrap_err().result,
            "unauthorized"
        );
        let (_, public) = keypair();
        let downgrade = auth(true, Some(public));
        assert_eq!(
            downgrade
                .authenticate(None, Some(CALLER_DELIVERY_SVC), b"")
                .unwrap_err()
                .result,
            "downgrade_rejected"
        );
    }

    #[test]
    fn a_signed_request_is_judged_on_the_credential_alone_and_only_once() {
        let (key, public) = keypair();
        let guard = auth(true, Some(public));
        let token = mint_push_jwt(CALLER_DELIVERY_SVC, &key, b"body").unwrap();
        assert_eq!(
            guard
                .authenticate(Some(&token), Some("anything"), b"body")
                .unwrap(),
            CALLER_DELIVERY_SVC
        );
        assert_eq!(
            guard
                .authenticate(Some(&token), None, b"body")
                .unwrap_err()
                .result,
            "replayed"
        );
        let other = mint_push_jwt(CALLER_DELIVERY_SVC, &key, b"body").unwrap();
        assert_eq!(
            guard
                .authenticate(Some(&other), Some(CALLER_DELIVERY_SVC), b"different")
                .unwrap_err()
                .result,
            "unauthorized"
        );
        // An invalid credential does NOT fall back to the header form, even with legacy allowed.
        assert_eq!(
            guard
                .authenticate(Some("x.y.z"), Some(CALLER_GATEWAY_PEER), b"")
                .unwrap_err()
                .result,
            "unauthorized"
        );
    }

    fn batch(value: Value) -> Batch {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn each_role_may_send_only_its_own_shape_and_vocabulary() {
        let deliveries =
            batch(json!({"deliveries": [{"userId": "u", "payload": {"type": "task.assigned"}}]}));
        assert!(authorize_batch(CALLER_DELIVERY_SVC, &deliveries).is_ok());
        assert_eq!(
            authorize_batch(CALLER_GATEWAY_PEER, &deliveries)
                .unwrap_err()
                .result,
            "forbidden"
        );

        let forged =
            batch(json!({"deliveries": [{"userId": "u", "payload": {"type": "presence.online"}}]}));
        assert_eq!(
            authorize_batch(CALLER_DELIVERY_SVC, &forged)
                .unwrap_err()
                .result,
            "forbidden_type"
        );
        let untyped = batch(json!({"deliveries": [{"userId": "u", "payload": {"x": 1}}]}));
        assert_eq!(
            authorize_batch(CALLER_DELIVERY_SVC, &untyped)
                .unwrap_err()
                .result,
            "forbidden_type"
        );
        let null_payload = batch(json!({"deliveries": [{"userId": "u", "payload": null}]}));
        assert!(
            authorize_batch(CALLER_DELIVERY_SVC, &null_payload).is_ok(),
            "an absent payload is skipped, not refused"
        );

        let presence =
            batch(json!({"broadcast": {"userIds": ["a"], "payload": {"type": "presence.online"}}}));
        assert!(authorize_batch(CALLER_GATEWAY_PEER, &presence).is_ok());
        assert_eq!(
            authorize_batch(CALLER_DELIVERY_SVC, &presence)
                .unwrap_err()
                .result,
            "forbidden"
        );
        let fanout_on_broadcast =
            batch(json!({"broadcast": {"userIds": ["a"], "payload": {"type": "task.assigned"}}}));
        assert_eq!(
            authorize_batch(CALLER_GATEWAY_PEER, &fanout_on_broadcast)
                .unwrap_err()
                .result,
            "forbidden_type"
        );
    }

    #[test]
    fn oversized_recipient_lists_are_refused_with_413() {
        let ids: Vec<String> = (0..=MAX_BATCH_RECIPIENTS).map(|n| n.to_string()).collect();
        let big = batch(json!({"broadcast": {"userIds": ids, "payload": {"type": "typing"}}}));
        let refusal = authorize_batch(CALLER_GATEWAY_PEER, &big).unwrap_err();
        assert_eq!((refusal.result, refusal.status), ("too_large", 413));
    }
}
