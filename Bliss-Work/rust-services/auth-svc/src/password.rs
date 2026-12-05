//! Argon2id password hashing and the password policy (`app/security/passwords.py`).
//!
//! * Hashes are PHC strings (`$argon2id$v=19$m=65536,t=3,p=4$<salt>$<hash>`), byte-compatible with
//!   argon2-cffi's `PasswordHasher` defaults (time 3, memory 64 MiB, parallelism 4, 16-byte salt,
//!   32-byte tag). `ARGON2_TIME_COST` / `ARGON2_MEMORY_KIB` / `ARGON2_PARALLELISM` override the defaults
//!   when > 0; verification always uses the parameters stored in the hash.
//! * Every CPU-bound call runs on `spawn_blocking` (the legacy `asyncio.to_thread`), so a login burst
//!   never stalls the runtime's workers.
//! * [`dummy_verify`] spends equivalent CPU on an unknown identity (enumeration defence).
//! * [`password_meets_policy`]: >= 10 characters, a letter, a digit and a special character, not on the
//!   embedded blocklist (exact, lower-cased).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::{Arc, OnceLock};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::error::{ApiErr, ApiResult};

pub const MIN_PASSWORD_LENGTH: usize = 10;
pub const PASSWORD_POLICY_MESSAGE: &str = "Password must be at least 10 characters and include a letter, a number, and a special character.";

const COMMON_PASSWORDS: &[&str] = &[
    "password1!",
    "password1@",
    "password12!",
    "password123!",
    "password!1",
    "passw0rd!",
    "p@ssw0rd1",
    "p@ssword1!",
    "qwerty123!",
    "qwerty1234!",
    "welcome123!",
    "welcome1234",
    "admin12345!",
    "letmein123!",
    "iloveyou1!",
    "abc123456!",
    "changeme12!",
    "blisswork1!",
    "blisswork123",
    "trustno1!",
];

/// argon2-cffi 23.1 defaults.
const DEFAULT_TIME: u32 = 3;
const DEFAULT_MEMORY_KIB: u32 = 65_536;
const DEFAULT_PARALLELISM: u32 = 4;
const ARGON2_CONCURRENCY: usize = 4;

static ARGON2_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();

async fn acquire_argon2_slot() -> Option<OwnedSemaphorePermit> {
    ARGON2_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(ARGON2_CONCURRENCY)))
        .clone()
        .acquire_owned()
        .await
        .ok()
}

#[derive(Clone, Copy, Debug)]
pub struct HashParams {
    pub time: u32,
    pub memory_kib: u32,
    pub parallelism: u32,
}

impl HashParams {
    /// `0` (or negative) = library default, as `_build_hasher`.
    pub fn from_settings(time: i64, memory_kib: i64, parallelism: i64) -> Self {
        let pick = |v: i64, d: u32| u32::try_from(v).ok().filter(|n| *n > 0).unwrap_or(d);
        Self {
            time: pick(time, DEFAULT_TIME),
            memory_kib: pick(memory_kib, DEFAULT_MEMORY_KIB),
            parallelism: pick(parallelism, DEFAULT_PARALLELISM),
        }
    }
}

impl Default for HashParams {
    fn default() -> Self {
        Self {
            time: DEFAULT_TIME,
            memory_kib: DEFAULT_MEMORY_KIB,
            parallelism: DEFAULT_PARALLELISM,
        }
    }
}

fn hasher(params: HashParams) -> Result<Argon2<'static>, String> {
    let p = Params::new(params.memory_kib, params.time, params.parallelism, Some(32))
        .map_err(|e| e.to_string())?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, p))
}

/// Synchronous hash (call from a blocking context only).
pub fn hash_password_sync(params: HashParams, password: &str) -> Result<String, String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    let salt = SaltString::encode_b64(&salt).map_err(|e| e.to_string())?;
    hasher(params)?
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// `verify_password`: any malformed hash or mismatch is `false`.
pub fn verify_password_sync(stored_hash: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    // The algorithm and parameters come from the stored hash.
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub async fn hash_password(params: HashParams, password: &str) -> ApiResult<String> {
    let Some(_slot) = acquire_argon2_slot().await else {
        return Err(ApiErr::internal());
    };
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || hash_password_sync(params, &password))
        .await
        .map_err(|e| ApiErr::internal_logged("argon2 join", e))?
        .map_err(|e| ApiErr::internal_logged("argon2 hash", e))
}

pub async fn verify_password(stored_hash: &str, password: &str) -> bool {
    let Some(_slot) = acquire_argon2_slot().await else {
        return false;
    };
    let (stored, password) = (stored_hash.to_owned(), password.to_owned());
    tokio::task::spawn_blocking(move || verify_password_sync(&stored, &password))
        .await
        .unwrap_or(false)
}

static DUMMY_HASH: OnceLock<String> = OnceLock::new();

/// Burn the CPU a real verification would (the hash is computed once, lazily, with the configured params).
pub async fn dummy_verify(params: HashParams) {
    let Some(_slot) = acquire_argon2_slot().await else {
        return;
    };
    let _ = tokio::task::spawn_blocking(move || {
        let hash = DUMMY_HASH
            .get_or_init(|| {
                hash_password_sync(params, "dummy-password-for-constant-time-verify")
                    .unwrap_or_default()
            })
            .clone();
        let _ = verify_password_sync(&hash, "wrong-password");
    })
    .await;
}

fn is_special(c: char) -> bool {
    "!@#$%^&*()_+-=[]{};':\"\\|,.<>/?`~".contains(c)
}

/// `password_meets_policy`. Length is counted in characters (Python `len`).
pub fn password_meets_policy(password: &str) -> bool {
    if password.chars().count() < MIN_PASSWORD_LENGTH {
        return false;
    }
    let letter = password.chars().any(|c| c.is_ascii_alphabetic());
    let digit = password.chars().any(|c| c.is_ascii_digit());
    let special = password.chars().any(is_special);
    if !(letter && digit && special) {
        return false;
    }
    !COMMON_PASSWORDS.contains(&password.to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_rules() {
        assert!(!password_meets_policy("short1!"));
        assert!(!password_meets_policy("longenoughpassword"));
        assert!(!password_meets_policy("longenough123456"));
        assert!(!password_meets_policy("blisswork123"));
        assert!(password_meets_policy("correct-horse-9-battery"));
        assert!(!password_meets_policy("PASSWORD123!"));
    }

    #[test]
    fn hash_round_trip_and_garbage_hash() {
        let params = HashParams {
            time: 1,
            memory_kib: 64,
            parallelism: 1,
        };
        let h = hash_password_sync(params, "s3cret-pass!").expect("hash");
        assert!(h.starts_with("$argon2id$v=19$m=64,t=1,p=1$"));
        assert!(verify_password_sync(&h, "s3cret-pass!"));
        assert!(!verify_password_sync(&h, "other"));
        assert!(!verify_password_sync("not a hash", "x"));
    }

    #[test]
    fn params_zero_means_default() {
        let p = HashParams::from_settings(0, 0, 0);
        assert_eq!((p.time, p.memory_kib, p.parallelism), (3, 65_536, 4));
        assert_eq!(HashParams::from_settings(5, 0, 2).time, 5);
    }
}
