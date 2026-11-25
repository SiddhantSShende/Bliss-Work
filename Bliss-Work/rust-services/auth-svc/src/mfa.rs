//! Single-use account tokens (`routes/account_service.mint_token / consume_token / peek_token`) and the login-time MFA
//! gate (`routes/mfa_service.mfa_gate`, `mint_mfa_pending`, `pending_for_new_membership`, `is_already_enrolled`).
//!
//! `user_tokens` rows hold only `SHA-256(raw)`; minting invalidates the user's outstanding tokens of the same purpose (the
//! latest link is the only live one). The MFA-pending token is a THIRD purpose (`mfa_pending`), never emailed: it ferries the
//! caller from `/auth/login` to the challenge endpoint, is peeked any number of times and consumed exactly once.
//!
//! Also here: backup codes, replay-safe TOTP verification, enrollment-confirm check and the step-up helpers
//! (`verify_step_up`, `require_identity_step_up`), whose failures are [`StepErr::Failed`] (legacy `service.FailedAttempt`): the
//! caller must DROP its transaction (rollback) and then call `service::record_failed_attempt`, so the lockout counter commits.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;

use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::password;
use crate::state::AppState;
use crate::tokens;
use crate::totp;

pub const PURPOSE_RESET: &str = "password_reset";
pub const PURPOSE_VERIFY: &str = "email_verify";
pub const PURPOSE_MFA_PENDING: &str = "mfa_pending";

/// `MfaPendingDTO`.
#[derive(Clone, Debug, Serialize)]
pub struct MfaPending {
    /// `MfaPendingDTO.mfaRequired` (always true), first in the JSON.
    #[serde(rename = "mfaRequired")]
    pub mfa_required: bool,
    #[serde(rename = "pendingToken")]
    pub pending_token: String,
    pub methods: Vec<String>,
    #[serde(rename = "enrollmentRequired")]
    pub enrollment_required: bool,
}

/// `mint_token`: invalidate outstanding tokens of this purpose, mint a fresh one, return the raw secret.
pub async fn mint_token(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    purpose: &str,
    ttl_seconds: f64,
) -> ApiResult<String> {
    Ok(
        mint_token_expiring(tx, org_id, user_id, purpose, ttl_seconds)
            .await?
            .0,
    )
}

/// As [`mint_token`], also returning the expiry rendered like `iso_z(expires_at)` (the emailed events carry `expiresAt`).
pub async fn mint_token_expiring(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    purpose: &str,
    ttl_seconds: f64,
) -> ApiResult<(String, String)> {
    sqlx::query("UPDATE user_tokens SET status = 'used', used_at = now() WHERE user_id = $1::uuid AND purpose = $2 AND status = 'pending'")
        .bind(user_id)
        .bind(purpose)
        .execute(tx.conn())
        .await?;
    let raw = tokens::new_secret()?;
    let sql = format!(
        "WITH ins AS (INSERT INTO user_tokens (id, org_id, user_id, purpose, token_hash, expires_at) \
         VALUES ($1, $2::uuid, $3::uuid, $4, $5, now() + make_interval(secs => $6::float8)) RETURNING expires_at) \
         SELECT {} FROM ins",
        dbx::iso_z("ins.expires_at")
    );
    let expires: String = sqlx::query_scalar(&sql)
        .bind(dbx::new_uuid())
        .bind(org_id)
        .bind(user_id)
        .bind(purpose)
        .bind(tokens::sha256_bytes(&raw).to_vec())
        .bind(ttl_seconds)
        .fetch_one(tx.conn())
        .await?;
    Ok((raw, expires))
}

/// `peek_token_valid`: read-only validity (does NOT consume); the caller holds the bypass scope.
pub async fn peek_token_valid(tx: &mut Tx, purpose: &str, raw_token: &str) -> ApiResult<bool> {
    Ok(peek_token(tx, purpose, raw_token).await?.is_some())
}

/// `consume_token`: validate and single-use consume under FOR UPDATE; 400 `invalid or expired token` on any failure.
/// Returns `(user_id, org_id)`.
pub async fn consume_token(
    tx: &mut Tx,
    purpose: &str,
    raw_token: &str,
) -> ApiResult<(String, String)> {
    let row = sqlx::query(
        "SELECT id, org_id::text AS org_id, user_id::text AS user_id, status, (expires_at <= now()) AS expired \
           FROM user_tokens WHERE token_hash = $1 AND purpose = $2 FOR UPDATE",
    )
    .bind(tokens::sha256_bytes(raw_token).to_vec())
    .bind(purpose)
    .fetch_optional(tx.conn())
    .await?;
    let invalid = || ApiErr::bad_request("invalid or expired token");
    let Some(row) = row else {
        return Err(invalid());
    };
    if row.try_get::<String, _>("status")? != "pending" || row.try_get::<bool, _>("expired")? {
        return Err(invalid());
    }
    let id: uuid::Uuid = row.try_get("id")?;
    sqlx::query("UPDATE user_tokens SET status = 'used', used_at = now() WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok((row.try_get("user_id")?, row.try_get("org_id")?))
}

/// `peek_token`: `(user_id, org_id)` if the token is pending and unexpired, else `None`. Does not consume.
/// The caller must be under the bypass scope (the token is found before the org is known).
pub async fn peek_token(
    tx: &mut Tx,
    purpose: &str,
    raw_token: &str,
) -> ApiResult<Option<(String, String)>> {
    let row = sqlx::query(
        "SELECT user_id::text AS user_id, org_id::text AS org_id, status, (expires_at <= now()) AS expired \
           FROM user_tokens WHERE token_hash = $1 AND purpose = $2",
    )
    .bind(tokens::sha256_bytes(raw_token).to_vec())
    .bind(purpose)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else { return Ok(None) };
    if row.try_get::<String, _>("status")? != "pending" || row.try_get::<bool, _>("expired")? {
        return Ok(None);
    }
    Ok(Some((row.try_get("user_id")?, row.try_get("org_id")?)))
}

pub async fn mint_mfa_pending(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
) -> ApiResult<String> {
    mint_token(
        tx,
        org_id,
        user_id,
        PURPOSE_MFA_PENDING,
        (state.settings.mfa_pending_ttl_minutes * 60) as f64,
    )
    .await
}

pub async fn peek_mfa_pending(tx: &mut Tx, raw_token: &str) -> ApiResult<Option<(String, String)>> {
    peek_token(tx, PURPOSE_MFA_PENDING, raw_token).await
}

pub async fn consume_mfa_pending(tx: &mut Tx, raw_token: &str) -> ApiResult<(String, String)> {
    consume_token(tx, PURPOSE_MFA_PENDING, raw_token).await
}

pub async fn is_already_enrolled(tx: &mut Tx, user_id: &str) -> ApiResult<bool> {
    let enrolled: Option<Option<bool>> =
        sqlx::query_scalar("SELECT mfa_enrolled FROM users WHERE id = $1::uuid")
            .bind(user_id)
            .fetch_optional(tx.conn())
            .await?;
    Ok(enrolled.flatten().unwrap_or(false))
}

/// `mfa_gate`: `(mfa_required_now, must_enroll_first)` for exactly THIS membership.
pub async fn mfa_gate(
    tx: &mut Tx,
    user_id: &str,
    org_id: &str,
    roles: &[String],
) -> ApiResult<(bool, bool)> {
    if is_already_enrolled(tx, user_id).await? {
        return Ok((true, false));
    }
    if !roles.iter().any(|r| r == "org_admin") {
        return Ok((false, false));
    }
    let row = sqlx::query(
        "SELECT require_mfa_for_admins, (mfa_grace_period_ends_at IS NOT NULL AND mfa_grace_period_ends_at > now()) AS in_grace \
           FROM orgs WHERE id = $1::uuid",
    )
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Ok((false, false));
    };
    if !row
        .try_get::<Option<bool>, _>("require_mfa_for_admins")?
        .unwrap_or(false)
    {
        return Ok((false, false));
    }
    if row.try_get::<bool, _>("in_grace")? {
        return Ok((false, false));
    }
    Ok((true, true))
}

/// The pending DTO for a gate outcome (`methods` is `[]` when enrollment is required first).
pub fn pending_dto(raw: String, must_enroll_first: bool) -> MfaPending {
    MfaPending {
        mfa_required: true,
        pending_token: raw,
        methods: if must_enroll_first {
            Vec::new()
        } else {
            vec!["totp".to_owned()]
        },
        enrollment_required: must_enroll_first,
    }
}

/// `pending_for_new_membership`: the challenge owed before a session may be minted for a membership just created by
/// `/auth/orgs` or `/auth/invites/accept`. Takes the bypass for its cross-org reads and drops it before returning
/// (the caller carries on org-scoped).
pub async fn pending_for_new_membership(
    state: &AppState,
    tx: &mut Tx,
    identity_id: &str,
    user_id: &str,
    org_id: &str,
    roles: &[String],
) -> ApiResult<Option<MfaPending>> {
    sqlx::query("SELECT set_config('app.bypass_rls', 'on', true)")
        .execute(tx.conn())
        .await?;
    let enrolled = sqlx::query(
        "SELECT id::text AS id, org_id::text AS org_id FROM users WHERE identity_id = $1::uuid AND mfa_enrolled AND status = 'active' ORDER BY mfa_enrolled_at DESC NULLS LAST, id",
    )
    .bind(identity_id)
    .fetch_all(tx.conn())
    .await?;
    let pending = if let Some(first) = enrolled.first() {
        let (target_org, target_user): (String, String) =
            (first.try_get("org_id")?, first.try_get("id")?);
        let raw = mint_mfa_pending(state, tx, &target_org, &target_user).await?;
        Some(pending_dto(raw, false))
    } else {
        let (required, must_enroll_first) = mfa_gate(tx, user_id, org_id, roles).await?;
        if required {
            let raw = mint_mfa_pending(state, tx, org_id, user_id).await?;
            Some(pending_dto(raw, must_enroll_first))
        } else {
            None
        }
    };
    dbx::bypass_off(tx).await?;
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_dto_shapes() {
        let p = pending_dto("t".into(), true);
        assert!(p.methods.is_empty() && p.enrollment_required);
        let p = pending_dto("t".into(), false);
        assert_eq!(p.methods, vec!["totp".to_owned()]);
        let json = serde_json::to_value(&p).expect("json");
        assert_eq!(json["pendingToken"], "t");
        assert_eq!(json["enrollmentRequired"], false);
    }
}

// ── step-up and second-factor primitives (`routes/mfa_service.py`) ───────────

/// Error of the step-up / second-factor helpers: either a plain API error, or a failed attempt that must be COUNTED against the
/// identity lockout AFTER the caller's transaction has rolled back (legacy `service.FailedAttempt`).
#[derive(Debug)]
pub enum StepErr {
    Api(ApiErr),
    Failed {
        identity_id: String,
        exc: ApiErr,
        locked_detail: &'static str,
    },
}

impl From<ApiErr> for StepErr {
    fn from(e: ApiErr) -> Self {
        Self::Api(e)
    }
}

impl From<sqlx::Error> for StepErr {
    fn from(e: sqlx::Error) -> Self {
        Self::Api(ApiErr::from(e))
    }
}

impl From<bliss_crypto::CryptoError> for StepErr {
    fn from(e: bliss_crypto::CryptoError) -> Self {
        Self::Api(ApiErr::from(e))
    }
}

impl StepErr {
    /// Turn a failure into the response error: a counted failure opens its own short transaction (the caller's must already be gone).
    pub async fn resolve(self, state: &AppState) -> ApiErr {
        match self {
            Self::Api(e) => e,
            Self::Failed {
                identity_id,
                exc,
                locked_detail,
            } => {
                crate::service::record_failed_attempt(state, &identity_id, exc, locked_detail).await
            }
        }
    }
}

pub const STEP_UP_LOCKED: &str =
    "account temporarily locked due to failed attempts; try again later";

pub const BACKUP_CODE_COUNT: usize = tokens::BACKUP_CODE_COUNT;

pub fn generate_backup_codes() -> Result<Vec<String>, tokens::TokenError> {
    tokens::new_backup_codes()
}

pub async fn store_backup_codes(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    codes: &[String],
) -> ApiResult<()> {
    for code in codes {
        sqlx::query("INSERT INTO mfa_backup_codes (id, user_id, org_id, code_hash) VALUES ($1, $2::uuid, $3::uuid, $4)")
            .bind(dbx::new_uuid())
            .bind(user_id)
            .bind(org_id)
            .bind(tokens::sha256_bytes(code).to_vec())
            .execute(tx.conn())
            .await?;
    }
    Ok(())
}

/// Burns every still-unused code; MUST run BEFORE inserting a fresh batch.
pub async fn invalidate_backup_codes(tx: &mut Tx, user_id: &str) -> ApiResult<()> {
    sqlx::query(
        "UPDATE mfa_backup_codes SET used_at = now() WHERE user_id = $1::uuid AND used_at IS NULL",
    )
    .bind(user_id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Single-use consume under FOR UPDATE.
pub async fn verify_and_consume_backup_code(
    tx: &mut Tx,
    user_id: &str,
    code: &str,
) -> ApiResult<bool> {
    let row = sqlx::query("SELECT id, used_at IS NOT NULL AS used FROM mfa_backup_codes WHERE user_id = $1::uuid AND code_hash = $2 FOR UPDATE")
        .bind(user_id)
        .bind(tokens::sha256_bytes(code).to_vec())
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else { return Ok(false) };
    if row.try_get::<bool, _>("used")? {
        return Ok(false);
    }
    let id: uuid::Uuid = row.try_get("id")?;
    sqlx::query("UPDATE mfa_backup_codes SET used_at = now() WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(true)
}

/// `verify_totp_replay_safe`: atomic check-then-update of `users.mfa_totp_last_counter` under `FOR UPDATE`, so two concurrent
/// requests replaying the SAME captured code serialize. With no prior counter any matching code passes and seeds the column.
pub async fn verify_totp_replay_safe(
    tx: &mut Tx,
    user_id: &str,
    secret: &str,
    code: &str,
) -> ApiResult<bool> {
    let last: Option<Option<i64>> = sqlx::query_scalar(
        "SELECT mfa_totp_last_counter FROM users WHERE id = $1::uuid FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(tx.conn())
    .await?;
    let last = last.flatten().unwrap_or(-1);
    let Some(counter) = totp::matching_counter(secret, code) else {
        return Ok(false);
    };
    let counter = counter as i64;
    if counter <= last {
        return Ok(false);
    }
    sqlx::query("UPDATE users SET mfa_totp_last_counter = $1 WHERE id = $2::uuid")
        .bind(counter)
        .bind(user_id)
        .execute(tx.conn())
        .await?;
    Ok(true)
}

/// The identity behind a membership with its lock state.
pub struct IdentityLock {
    pub id: String,
    pub failed_login_count: i32,
    pub has_lock_row: bool,
    pub lock_remaining_seconds: Option<f64>,
}

pub async fn identity_for_user(tx: &mut Tx, user_id: &str) -> ApiResult<Option<IdentityLock>> {
    let row = sqlx::query(
        "SELECT i.id::text AS id, i.failed_login_count, (i.locked_until IS NOT NULL) AS has_lock,                 CASE WHEN i.locked_until > now() THEN extract(epoch FROM i.locked_until - now())::float8 END AS lock_remaining            FROM identities i JOIN users u ON u.identity_id = i.id WHERE u.id = $1::uuid",
    )
    .bind(user_id)
    .fetch_optional(tx.conn())
    .await?;
    row.map(|r| {
        Ok(IdentityLock {
            id: r.try_get("id")?,
            failed_login_count: r
                .try_get::<Option<i32>, _>("failed_login_count")?
                .unwrap_or(0),
            has_lock_row: r.try_get("has_lock")?,
            lock_remaining_seconds: r.try_get("lock_remaining")?,
        })
    })
    .transpose()
    .map_err(|e: sqlx::Error| ApiErr::from(e))
}

fn raise_if_locked(remaining: Option<f64>) -> Result<(), ApiErr> {
    match remaining {
        Some(r) => Err(ApiErr::rate_limited(STEP_UP_LOCKED, (r as i64).max(1))),
        None => Ok(()),
    }
}

async fn second_factor_ok(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    secret_enc: Option<&[u8]>,
    totp_code: Option<&str>,
    backup_code: Option<&str>,
) -> Result<bool, StepErr> {
    if let Some(code) = totp_code.filter(|c| !c.is_empty()) {
        let Some(enc) = secret_enc else {
            return Ok(false);
        };
        let Some(secret) = state.cryptor.decrypt(tx, org_id, Some(enc)).await? else {
            return Ok(false);
        };
        return Ok(verify_totp_replay_safe(tx, user_id, &secret, code).await?);
    }
    if let Some(code) = backup_code.filter(|c| !c.is_empty()) {
        return Ok(verify_and_consume_backup_code(tx, user_id, code).await?);
    }
    Ok(false)
}

fn step_up_failed(ident: &IdentityLock) -> StepErr {
    StepErr::Failed {
        identity_id: ident.id.clone(),
        exc: ApiErr::unauthorized("re-authentication failed"),
        locked_detail: STEP_UP_LOCKED,
    }
}

/// `verify_totp_or_fail`: enrollment-confirm check, counted against the SAME identity lockout a wrong password is (the
/// `secret` travels back from the client, so a wrong `code` is a guessing surface). 400 `incorrect code`.
pub async fn verify_totp_or_fail(
    tx: &mut Tx,
    user_id: &str,
    secret: &str,
    code: &str,
) -> Result<(), StepErr> {
    let ident = identity_for_user(tx, user_id).await?;
    if let Some(i) = &ident {
        raise_if_locked(i.lock_remaining_seconds)?;
    }
    if verify_totp_replay_safe(tx, user_id, secret, code).await? {
        return Ok(());
    }
    match ident {
        Some(i) => Err(StepErr::Failed {
            identity_id: i.id,
            exc: ApiErr::bad_request("incorrect code"),
            locked_detail: STEP_UP_LOCKED,
        }),
        None => Err(StepErr::Api(ApiErr::bad_request("incorrect code"))),
    }
}

/// `verify_step_up`: password + a still-valid current second factor, gated by the identity lockout. `Ok(false)` only when there is no
/// identity to count against.
pub async fn verify_step_up(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    password_value: &str,
    totp_code: Option<&str>,
    backup_code: Option<&str>,
) -> Result<bool, StepErr> {
    let ident = identity_for_user(tx, user_id).await?;
    if let Some(i) = &ident {
        raise_if_locked(i.lock_remaining_seconds)?;
    }
    let row =
        sqlx::query("SELECT password_hash, mfa_totp_secret_enc FROM users WHERE id = $1::uuid")
            .bind(user_id)
            .fetch_optional(tx.conn())
            .await?;
    let ok = match row {
        None => false,
        Some(r) => {
            let hash: String = r.try_get("password_hash")?;
            let enc: Option<Vec<u8>> = r.try_get("mfa_totp_secret_enc")?;
            password::verify_password(&hash, password_value).await
                && second_factor_ok(
                    state,
                    tx,
                    org_id,
                    user_id,
                    enc.as_deref(),
                    totp_code,
                    backup_code,
                )
                .await?
        }
    };
    if !ok && let Some(i) = &ident {
        return Err(step_up_failed(i));
    }
    Ok(ok)
}

/// Active memberships of the identity that have a second factor enrolled (cross-org: the caller holds the bypass scope).
pub struct EnrolledMembership {
    pub id: String,
    pub org_id: String,
    pub secret_enc: Option<Vec<u8>>,
}

pub async fn enrolled_memberships(
    tx: &mut Tx,
    identity_id: &str,
) -> ApiResult<Vec<EnrolledMembership>> {
    let rows = sqlx::query(
        "SELECT id::text AS id, org_id::text AS org_id, mfa_totp_secret_enc FROM users \
         WHERE identity_id = $1::uuid AND mfa_enrolled AND status = 'active' ORDER BY mfa_enrolled_at DESC NULLS LAST, id",
    )
    .bind(identity_id)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|r| {
            Ok(EnrolledMembership {
                id: r.try_get("id")?,
                org_id: r.try_get("org_id")?,
                secret_enc: r.try_get("mfa_totp_secret_enc")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(ApiErr::from)
}

/// `MfaStepUpRequest` as parsed from a request body.
#[derive(Clone, Debug)]
pub struct StepUpRequest {
    pub password: String,
    pub totp_code: Option<String>,
    pub backup_code: Option<String>,
}

/// `require_identity_step_up`: step-up for an identity-wide action (leaving an org). A no-op unless the identity has MFA enrolled
/// somewhere; then the password plus a current second factor from ANY enrolled membership. Expects the bypass scope.
pub async fn require_identity_step_up(
    state: &AppState,
    tx: &mut Tx,
    identity_id: &str,
    step_up: Option<&StepUpRequest>,
) -> Result<(), StepErr> {
    let enrolled = enrolled_memberships(tx, identity_id).await?;
    if enrolled.is_empty() {
        return Ok(());
    }
    let Some(step_up) = step_up else {
        return Err(StepErr::Api(ApiErr::forbidden(
            "re-authentication required",
        )));
    };
    let row = sqlx::query(
        "SELECT password_hash, CASE WHEN locked_until > now() THEN extract(epoch FROM locked_until - now())::float8 END AS lock_remaining \
           FROM identities WHERE id = $1::uuid",
    )
    .bind(identity_id)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Err(StepErr::Api(ApiErr::unauthorized(
            "re-authentication failed",
        )));
    };
    let hash: String = row.try_get("password_hash")?;
    raise_if_locked(row.try_get("lock_remaining")?)?;
    let mut ok = password::verify_password(&hash, &step_up.password).await;
    if ok {
        ok = false;
        for m in &enrolled {
            if second_factor_ok(
                state,
                tx,
                &m.org_id,
                &m.id,
                m.secret_enc.as_deref(),
                step_up.totp_code.as_deref(),
                step_up.backup_code.as_deref(),
            )
            .await?
            {
                ok = true;
                break;
            }
        }
    }
    if !ok {
        return Err(StepErr::Failed {
            identity_id: identity_id.to_owned(),
            exc: ApiErr::unauthorized("re-authentication failed"),
            locked_detail: STEP_UP_LOCKED,
        });
    }
    Ok(())
}
