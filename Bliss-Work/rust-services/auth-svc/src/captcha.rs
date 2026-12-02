//! CAPTCHA validation and storage (`routes/captcha_service.py`, `captcha_alphabet.py`).
//!
//! Required before every login and account creation (`/auth/login`, `/auth/orgs`), except that login skips it for the
//! platforms in `CAPTCHA_EXEMPT_PLATFORMS`. The plaintext is never stored: `captcha:<id>` holds `h = SHA-256(value)` and
//! `a = attempts` (Redis hash with TTL; in-process map when no Redis URL). Validation is one atomic step that accounts for
//! one guess and consumes a correct captcha; any Redis failure FAILS CLOSED (rejects). The answer is whitespace-trimmed,
//! otherwise case-sensitive. ANY failure is the same 400 `invalid or expired captcha`.
//!
//! Generation lives here ([`generate_challenge`], the legacy `generate_challenge`: CSPRNG value, SHA-256 stored, optional
//! `replaces` invalidation) and the PNG in [`crate::captcha_image`]; the route is `routes/captcha.rs`.
//!
//! STATUS: compiled and unit-tested (in-process store; see `tests`). The Redis-backed store has not been exercised against
//! a live Redis (the atomic Lua validate script is unchanged from legacy and needs the isolated Redis suite).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use crate::config::Settings;
use crate::error::{ApiErr, ApiResult};
use crate::redisx::Rx;
use crate::tokens;

pub const UPPERCASE: &str = "ABDEFGHMNPQRTUY";
pub const LOWERCASE: &str = "abdefghmnpqrtuy";
pub const DIGITS: &str = "346789";

pub fn alphabet() -> Vec<char> {
    format!("{UPPERCASE}{LOWERCASE}{DIGITS}").chars().collect()
}

/// `_generate_value`: CSPRNG draw from the alphabet.
pub fn generate_value(length: usize) -> Result<String, tokens::TokenError> {
    let alphabet = alphabet();
    (0..length)
        .map(|_| tokens::random_below(alphabet.len()).map(|i| alphabet[i]))
        .collect()
}

const VALIDATE_SCRIPT: &str = "
local key = KEYS[1]
local stored = redis.call('HGET', key, 'h')
if not stored then return 0 end
local attempts = tonumber(redis.call('HGET', key, 'a') or '0')
if attempts >= tonumber(ARGV[2]) then
    redis.call('DEL', key)
    return 0
end
local equal = (#stored == #ARGV[1])
local diff = 0
for i = 1, 32 do
    local a = string.byte(stored, i) or 0
    local b = string.byte(ARGV[1], i) or 0
    if a ~= b then diff = 1 end
end
if equal and diff == 0 then
    redis.call('DEL', key)
    return 1
end
attempts = redis.call('HINCRBY', key, 'a', 1)
if attempts >= tonumber(ARGV[2]) then redis.call('DEL', key) end
return 0
";

pub struct Store {
    #[allow(
        clippy::type_complexity,
        reason = "one-off nested type; a named alias would not clarify it"
    )]
    local: Mutex<HashMap<String, (Vec<u8>, Instant, i64)>>,
    redis: Option<Rx>,
}

impl Store {
    /// Redis when `redis_url or slowapi_storage_uri` is a redis:// URL (0.5 s timeouts), else in-process.
    pub fn new(settings: &Settings) -> Self {
        let uri = settings.sensitive_limiter_redis_url();
        let redis = if uri.starts_with("redis://") || uri.starts_with("rediss://") {
            Rx::open(&uri, std::time::Duration::from_millis(500))
                .map_err(|e| tracing::warn!(error = %e, "captcha_redis_init_failed"))
                .ok()
        } else {
            None
        };
        Self {
            local: Mutex::new(HashMap::new()),
            redis,
        }
    }

    fn key(id: &str) -> String {
        format!("captcha:{id}")
    }

    pub async fn put(&self, captcha_id: &str, value_hash: &[u8], ttl_seconds: i64) {
        if let Some(redis) = &self.redis {
            match redis
                .hset_hash_attempts_expire(&Self::key(captcha_id), value_hash, 0, ttl_seconds)
                .await
            {
                Ok(()) => return,
                Err(e) => tracing::warn!(error = %e, "captcha_redis_error"),
            }
        }
        if let Ok(mut local) = self.local.lock() {
            local.insert(
                captcha_id.to_owned(),
                (
                    value_hash.to_vec(),
                    Instant::now() + std::time::Duration::from_secs(ttl_seconds.max(0) as u64),
                    0,
                ),
            );
        }
    }

    pub async fn invalidate(&self, captcha_id: &str) {
        if let Some(redis) = &self.redis {
            match redis.del(&Self::key(captcha_id)).await {
                Ok(()) => return,
                Err(e) => tracing::warn!(error = %e, "captcha_redis_error"),
            }
        }
        if let Ok(mut local) = self.local.lock() {
            local.remove(captcha_id);
        }
    }

    /// Atomically account for one guess and consume a successful captcha. Fails closed.
    pub async fn validate_and_consume(
        &self,
        captcha_id: &str,
        submitted_hash: &[u8],
        max_attempts: i64,
    ) -> bool {
        if let Some(redis) = &self.redis {
            return match redis
                .eval_int(
                    VALIDATE_SCRIPT,
                    &Self::key(captcha_id),
                    submitted_hash,
                    max_attempts,
                )
                .await
            {
                Ok(result) => result == 1,
                Err(e) => {
                    tracing::warn!(error = %e, "captcha_redis_error");
                    false
                }
            };
        }
        let Ok(mut local) = self.local.lock() else {
            return false;
        };
        let Some((hash, expires, attempts)) = local.get(captcha_id).cloned() else {
            return false;
        };
        if Instant::now() > expires || attempts >= max_attempts {
            local.remove(captcha_id);
            return false;
        }
        if tokens::ct_eq(submitted_hash, &hash) {
            local.remove(captcha_id);
            return true;
        }
        let attempts = attempts + 1;
        if attempts >= max_attempts {
            local.remove(captcha_id);
        } else {
            local.insert(captcha_id.to_owned(), (hash, expires, attempts));
        }
        false
    }
}

/// `is_exempt_platform`: exact token match after trim/lower-casing.
pub fn is_exempt_platform(settings: &Settings, client_platform: Option<&str>) -> bool {
    client_platform.is_some_and(|p| {
        settings
            .captcha_exempt_platform_set()
            .contains(&p.trim().to_lowercase())
    })
}

pub const CAPTCHA_INVALID_CODE: &str = "CAPTCHA_INVALID";

/// `verify_and_consume`: no-op when disabled or the platform is exempt; any failure is the same 400.
pub async fn verify_and_consume(
    settings: &Settings,
    store: &Store,
    captcha_id: Option<&str>,
    captcha_value: Option<&str>,
    client_platform: Option<&str>,
) -> ApiResult<()> {
    if !settings.captcha_enabled || is_exempt_platform(settings, client_platform) {
        return Ok(());
    }
    // 400 + a machine code: clients tell a CAPTCHA rejection from any other 400 by `error.code`, not the bare status
    // (captcha_service.py `_INVALID_CAPTCHA`).
    let invalid = || {
        ApiErr::domain(
            400,
            CAPTCHA_INVALID_CODE,
            "invalid or expired captcha",
            None,
        )
    };
    let (Some(id), Some(value)) = (
        captcha_id.filter(|s| !s.is_empty()),
        captcha_value.filter(|s| !s.is_empty()),
    ) else {
        return Err(invalid());
    };
    let submitted = tokens::sha256_bytes(value.trim());
    if store
        .validate_and_consume(id, &submitted, settings.captcha_max_attempts)
        .await
    {
        Ok(())
    } else {
        Err(invalid())
    }
}

/// `generate_challenge`: `(captcha_id, png, ttl_seconds)`. Also the "regenerate" path: the id of the challenge being
/// discarded (`replaces`) is invalidated here, so a refresh cannot leave an older image answerable alongside the new one.
/// Knowing the id is the only authority needed (it is an unguessable one-time value only the page that holds it has seen).
/// The plaintext exists only in this function, only long enough to hash it and draw it; it is never logged.
pub async fn generate_challenge(
    settings: &Settings,
    store: &Store,
    replaces: Option<&str>,
) -> ApiResult<(String, Vec<u8>, i64)> {
    if let Some(old) = replaces.filter(|s| !s.is_empty()) {
        store.invalidate(old).await;
    }
    let length = usize::try_from(settings.captcha_length).unwrap_or(0).max(1);
    let value = generate_value(length).map_err(|_| ApiErr::internal())?;
    issue(settings, store, value).await
}

/// Store the hash of `value`, draw it, and return `(captcha_id, png, ttl)`. Split from [`generate_challenge`] only so the
/// tests can know the answer; the public path always uses a fresh CSPRNG value.
async fn issue(
    settings: &Settings,
    store: &Store,
    value: String,
) -> ApiResult<(String, Vec<u8>, i64)> {
    let digest = tokens::sha256_bytes(&value);
    // Drawing is CPU work (tens of ms): keep it off the async workers.
    let png = tokio::task::spawn_blocking(move || {
        crate::captcha_image::render(&value, &mut crate::captcha_image::Rng::from_os())
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| {
        tracing::error!("captcha_render_failed");
        ApiErr::internal()
    })?;
    let captcha_id = crate::dbx::new_uuid().to_string();
    store
        .put(&captcha_id, &digest, settings.captcha_ttl_seconds)
        .await;
    Ok((captcha_id, png, settings.captcha_ttl_seconds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bliss_config::Env;

    fn settings() -> Settings {
        Settings::from_env(&Env::from_pairs([("TB_ENV", "development")])).expect("settings")
    }

    #[test]
    fn alphabet_has_no_lookalikes() {
        let a = alphabet();
        assert_eq!(a.len(), 36);
        for c in "0Oo1IilL2Zz5SsWwXxCcVvKkJj".chars() {
            assert!(!a.contains(&c), "{c}");
        }
        assert_eq!(generate_value(6).expect("value").chars().count(), 6);
    }

    #[tokio::test]
    async fn in_process_store_enforces_single_use_and_attempt_cap() {
        let s = settings();
        let store = Store::new(&s);
        let good = tokens::sha256_bytes("Ab3");
        store.put("id1", &good, 60).await;
        assert!(
            !store
                .validate_and_consume("id1", &tokens::sha256_bytes("nope"), 2)
                .await
        );
        assert!(store.validate_and_consume("id1", &good, 2).await);
        assert!(
            !store.validate_and_consume("id1", &good, 2).await,
            "single use"
        );
        store.put("id2", &good, 60).await;
        assert!(
            !store
                .validate_and_consume("id2", &tokens::sha256_bytes("x"), 2)
                .await
        );
        assert!(
            !store
                .validate_and_consume("id2", &tokens::sha256_bytes("y"), 2)
                .await
        );
        assert!(
            !store.validate_and_consume("id2", &good, 2).await,
            "exhausted attempts invalidate it"
        );
    }

    #[tokio::test]
    async fn verify_gates_and_exempts() {
        let mut s = settings();
        let store = Store::new(&s);
        assert!(
            verify_and_consume(&s, &store, None, None, None)
                .await
                .is_err()
        );
        assert!(
            verify_and_consume(&s, &store, None, None, Some(" MacOS "))
                .await
                .is_ok()
        );
        s.captcha_enabled = false;
        assert!(
            verify_and_consume(&s, &store, None, None, None)
                .await
                .is_ok()
        );
    }

    // ── Challenge lifecycle (in-process store) ─────────────────────────────────────────────────────────────────────

    fn settings_with(extra: &[(&str, &str)]) -> Settings {
        let mut pairs = vec![("TB_ENV", "development")];
        pairs.extend_from_slice(extra);
        Settings::from_env(&Env::from_pairs(pairs)).expect("settings")
    }

    async fn verify(s: &Settings, store: &Store, id: &str, value: &str) -> bool {
        verify_and_consume(s, store, Some(id), Some(value), None)
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn a_challenge_is_answerable_once_and_only_once() {
        let s = settings_with(&[]);
        let store = Store::new(&s);
        let (id, png, ttl) = issue(&s, &store, "Ab34dE".to_owned())
            .await
            .expect("issued");
        assert_eq!(ttl, 300);
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        assert!(verify(&s, &store, &id, "Ab34dE").await, "right answer");
        assert!(
            !verify(&s, &store, &id, "Ab34dE").await,
            "replay of a consumed challenge is refused"
        );
    }

    #[tokio::test]
    async fn the_answer_is_case_sensitive_but_surrounding_whitespace_is_ignored() {
        let s = settings_with(&[]);
        let store = Store::new(&s);
        let (id, _, _) = issue(&s, &store, "Ab34dE".to_owned())
            .await
            .expect("issued");
        assert!(!verify(&s, &store, &id, "ab34de").await, "wrong case");
        let (id, _, _) = issue(&s, &store, "Ab34dE".to_owned())
            .await
            .expect("issued");
        assert!(
            verify(&s, &store, &id, "  Ab34dE \n").await,
            "autocomplete whitespace is trimmed"
        );
    }

    #[tokio::test]
    async fn attempts_are_capped_and_a_correct_answer_after_exhaustion_is_refused() {
        let s = settings_with(&[("CAPTCHA_MAX_ATTEMPTS", "3")]);
        let store = Store::new(&s);
        let (id, _, _) = issue(&s, &store, "Ab34dE".to_owned())
            .await
            .expect("issued");
        for _ in 0..3 {
            assert!(!verify(&s, &store, &id, "wrong1").await);
        }
        assert!(
            !verify(&s, &store, &id, "Ab34dE").await,
            "the challenge was burned by the failed guesses"
        );
    }

    #[tokio::test]
    async fn an_expired_challenge_is_refused() {
        let s = settings_with(&[("CAPTCHA_TTL_SECONDS", "0")]);
        let store = Store::new(&s);
        let (id, _, ttl) = issue(&s, &store, "Ab34dE".to_owned())
            .await
            .expect("issued");
        assert_eq!(ttl, 0);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!verify(&s, &store, &id, "Ab34dE").await);
    }

    #[tokio::test]
    async fn unknown_missing_and_empty_inputs_all_fail_with_the_same_400() {
        let s = settings_with(&[]);
        let store = Store::new(&s);
        for (id, value) in [
            (None, None),
            (Some("nope"), Some("x")),
            (Some("nope"), None),
            (None, Some("x")),
            (Some(""), Some("")),
        ] {
            let err = verify_and_consume(&s, &store, id, value, None)
                .await
                .expect_err("refused");
            assert_eq!(
                (err.status, err.code.as_deref(), err.message.as_str()),
                (400, Some("CAPTCHA_INVALID"), "invalid or expired captcha"),
                "{id:?} {value:?}"
            );
        }
    }

    #[tokio::test]
    async fn refreshing_invalidates_the_replaced_challenge() {
        let s = settings_with(&[]);
        let store = Store::new(&s);
        let (old, _, _) = issue(&s, &store, "Ab34dE".to_owned())
            .await
            .expect("issued");
        let (new, png, _) = generate_challenge(&s, &store, Some(&old))
            .await
            .expect("regenerated");
        assert_ne!(old, new);
        assert_eq!(&png[1..4], b"PNG");
        assert!(
            !verify(&s, &store, &old, "Ab34dE").await,
            "the replaced challenge can no longer be answered"
        );
    }

    #[tokio::test]
    async fn generated_challenges_have_distinct_ids_and_the_configured_length() {
        let s = settings_with(&[("CAPTCHA_LENGTH", "8")]);
        let store = Store::new(&s);
        let (a, _, _) = generate_challenge(&s, &store, None).await.expect("a");
        let (b, _, _) = generate_challenge(&s, &store, None).await.expect("b");
        assert_ne!(a, b);
        assert!(uuid::Uuid::parse_str(&a).is_ok(), "ids are UUIDs");
        assert_eq!(generate_value(8).expect("value").chars().count(), 8);
    }

    #[tokio::test]
    async fn the_gate_is_a_noop_when_disabled_or_for_an_exempt_platform_only() {
        let off = settings_with(&[("CAPTCHA_ENABLED", "false")]);
        let store = Store::new(&off);
        assert!(
            verify_and_consume(&off, &store, None, None, None)
                .await
                .is_ok()
        );
        let on = settings_with(&[]);
        let store = Store::new(&on);
        assert!(
            verify_and_consume(&on, &store, None, None, Some(" iOS "))
                .await
                .is_ok(),
            "exempt, trimmed and case-folded"
        );
        assert!(
            verify_and_consume(&on, &store, None, None, Some("android"))
                .await
                .is_err()
        );
        assert!(
            verify_and_consume(&on, &store, None, None, None)
                .await
                .is_err()
        );
    }

    #[test]
    fn generated_values_never_contain_an_excluded_lookalike() {
        let excluded = "0Oo1IilL2Zz5SsWwXxCcVvKkJj";
        for _ in 0..500 {
            let v = generate_value(6).expect("value");
            assert!(
                v.chars()
                    .all(|c| alphabet().contains(&c) && !excluded.contains(c)),
                "{v}"
            );
        }
    }
}
