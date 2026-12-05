//! Core identity operations (`app/service.py`): user DTOs, roles, session building, refresh-token rotation and
//! revocation, cross-org identities, login lockout, org-deletion / subscription gates, slugs.
//!
//! Every function takes the caller's `bliss_db::Tx`; the caller chose its scope ([`crate::dbx`]).
//!
//! SECURITY CONTRACT ported exactly (see the comments at the legacy sites):
//! * `authz_version_of` is read BEFORE the roles stamped next to it, so a change committing in between yields
//!   old-version/new-roles (rejected as stale), never old-roles/new-version.
//! * Refresh rotation: reuse of a rotated or revoked token revokes the WHOLE family unless the successor was issued within
//!   the 30 s replay grace AND nothing newer exists in the family (first replay only); the membership, org-deletion and
//!   subscription backstops revoke the family; the successor is minted before the old row is pointed at it, and the
//!   `rotated_to` write is once-only (`rotated_to IS NULL`). Rejections are RETURNED (not raised) so the caller commits the
//!   revocation before answering.
//! * `revoke_family_by_id` / `revoke_other_sessions` / `revoke_all_user_tokens` bump the authorization version so the
//!   access tokens of an ended session die too.
//! * Login lockout lives on the IDENTITY; the counter is incremented atomically (`SET n = n + 1 ... RETURNING`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::billing::{self, Policy};
use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::keys::MintRequest;
use crate::password;
use crate::state::AppState;
use crate::tokens;

/// `REFRESH_REPLAY_GRACE`.
pub const REFRESH_REPLAY_GRACE_SECONDS: i64 = 30;

// ── DTOs ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ThemePrefs {
    pub theme: String,
    #[serde(rename = "customColors")]
    pub custom_colors: Option<Vec<String>>,
    #[serde(rename = "customActive")]
    pub custom_active: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CustomThemeDefinition {
    pub colors: Vec<String>,
}

/// `UserDTO` (field order is the JSON order).
#[derive(Clone, Debug, Serialize)]
pub struct UserDto {
    pub id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "orgName")]
    pub org_name: String,
    pub username: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
    pub email: String,
    pub roles: Vec<String>,
    #[serde(rename = "emailVerified")]
    pub email_verified: bool,
    pub status: String,
    pub plan: String,
    #[serde(rename = "avatarUrl")]
    pub avatar_url: Option<String>,
    #[serde(rename = "mfaEnrolled")]
    pub mfa_enrolled: bool,
    #[serde(rename = "orgRequireMfaForAdmins")]
    pub org_require_mfa_for_admins: bool,
    #[serde(rename = "orgMfaGracePeriodEndsAt")]
    pub org_mfa_grace_period_ends_at: Option<String>,
    #[serde(rename = "themePrefs")]
    pub theme_prefs: Option<ThemePrefs>,
    #[serde(rename = "customTheme")]
    pub custom_theme: Option<CustomThemeDefinition>,
    #[serde(rename = "customThemeRevision")]
    pub custom_theme_revision: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionDto {
    #[serde(rename = "accessToken")]
    pub access_token: String,
    pub user: UserDto,
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

fn valid_theme_id(s: &str) -> bool {
    let base = s.strip_suffix("-dark").unwrap_or(s);
    (1..=24).contains(&base.chars().count())
        && base.chars().all(|c| c.is_ascii_alphabetic())
        && s.chars().count() <= 29
}

fn valid_hex_colors(v: &Value) -> Option<Vec<String>> {
    let list = v.as_array()?;
    if !(1..=3).contains(&list.len()) {
        return None;
    }
    list.iter()
        .map(|c| {
            let s = c.as_str()?;
            (s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|d| d.is_ascii_hexdigit()))
                .then(|| s.to_owned())
        })
        .collect()
}

/// `_theme_prefs_from_row`: strict parse, else the forgiving fallback.
pub fn theme_prefs_from_document(value: &Value) -> Option<ThemePrefs> {
    let object = value.as_object()?;
    let theme = object
        .get("theme")
        .and_then(Value::as_str)
        .filter(|t| valid_theme_id(t));
    let colors_value = object.get("customColors").unwrap_or(&Value::Null);
    let colors = if colors_value.is_null() {
        Some(None)
    } else {
        valid_hex_colors(colors_value).map(Some)
    };
    let active = match object.get("customActive") {
        None => Some(false),
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    };
    if let (Some(theme), Some(colors), Some(active)) = (theme, colors.clone(), active) {
        return Some(ThemePrefs {
            theme: theme.to_owned(),
            custom_colors: colors,
            custom_active: active,
        });
    }
    let theme = theme.unwrap_or("bluePurple").to_owned();
    let colors = valid_hex_colors(colors_value);
    let custom_active = object.get("customActive") == Some(&Value::Bool(true)) && colors.is_some();
    Some(ThemePrefs {
        theme,
        custom_colors: colors,
        custom_active,
    })
}

pub fn custom_theme_revision(document: &Value) -> Option<i64> {
    let raw = document.as_object()?.get("customThemeRevision")?;
    match raw {
        Value::Number(n) if n.is_i64() || n.is_u64() => {
            n.as_i64().filter(|v| *v >= 0).map(|v| v.min(2_147_483_647))
        }
        Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => Some(
            s.parse::<i128>()
                .map_or(2_147_483_647, |v| v.min(2_147_483_647) as i64),
        ),
        _ => None,
    }
}

pub const USER_DTO_COLUMNS: &str = "u.id::text AS id, u.org_id::text AS org_id, u.username, u.display_name_enc, u.email_enc, u.avatar_enc, \
    u.email_verified, u.mfa_enrolled, u.status, o.plan, o.name AS org_name, o.require_mfa_for_admins";

fn grace_column() -> String {
    format!(
        "{} AS mfa_grace_period_ends_at",
        dbx::isoformat("o.mfa_grace_period_ends_at")
    )
}

async fn dto_from_row(
    state: &AppState,
    tx: &mut Tx,
    row: &sqlx::postgres::PgRow,
    roles: Vec<String>,
    theme_document: Option<Value>,
    with_theme_prefs: bool,
) -> ApiResult<UserDto> {
    let org_id: String = row.try_get("org_id")?;
    let c = &state.cryptor;
    let email_enc: Option<Vec<u8>> = row.try_get("email_enc")?;
    let display_enc: Option<Vec<u8>> = row.try_get("display_name_enc")?;
    let avatar_enc: Option<Vec<u8>> = row.try_get("avatar_enc")?;
    let email = c.decrypt(tx, &org_id, email_enc.as_deref()).await?;
    let display_name = c.decrypt(tx, &org_id, display_enc.as_deref()).await?;
    let avatar = c.decrypt(tx, &org_id, avatar_enc.as_deref()).await?;
    let document = theme_document.unwrap_or(Value::Null);
    let theme_prefs = if with_theme_prefs {
        theme_prefs_from_document(&document)
    } else {
        None
    };
    let custom_theme = theme_prefs
        .as_ref()
        .and_then(|t| t.custom_colors.clone())
        .filter(|c| !c.is_empty())
        .map(|colors| CustomThemeDefinition { colors });
    Ok(UserDto {
        id: row.try_get("id")?,
        org_id,
        org_name: row
            .try_get::<Option<String>, _>("org_name")?
            .unwrap_or_default(),
        username: row.try_get("username")?,
        display_name: display_name.unwrap_or_default(),
        email: email.unwrap_or_default(),
        roles,
        email_verified: row
            .try_get::<Option<bool>, _>("email_verified")?
            .unwrap_or(false),
        status: row
            .try_get::<Option<String>, _>("status")?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "active".to_owned()),
        plan: row
            .try_get::<Option<String>, _>("plan")?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "free".to_owned()),
        avatar_url: avatar.filter(|a| !a.is_empty()),
        mfa_enrolled: row
            .try_get::<Option<bool>, _>("mfa_enrolled")?
            .unwrap_or(false),
        org_require_mfa_for_admins: row
            .try_get::<Option<bool>, _>("require_mfa_for_admins")?
            .unwrap_or(false),
        org_mfa_grace_period_ends_at: row.try_get("mfa_grace_period_ends_at")?,
        theme_prefs,
        custom_theme,
        custom_theme_revision: custom_theme_revision(&document),
    })
}

fn parse_json_column(text: Option<String>) -> Option<Value> {
    text.and_then(|t| serde_json::from_str(&t).ok())
}

/// `user_dto`. `with_theme_prefs` is only for the caller's OWN record (`GET/PATCH /auth/me`).
pub async fn user_dto(
    state: &AppState,
    tx: &mut Tx,
    user_id: &str,
    with_theme_prefs: bool,
) -> ApiResult<Option<UserDto>> {
    let sql = format!(
        "SELECT {USER_DTO_COLUMNS}, u.theme_prefs::text AS theme_prefs, {} FROM users u JOIN orgs o ON o.id = u.org_id WHERE u.id = $1::uuid",
        grace_column()
    );
    let Some(row) = sqlx::query(&sql)
        .bind(user_id)
        .fetch_optional(tx.conn())
        .await?
    else {
        return Ok(None);
    };
    let roles = roles_for_user(tx, user_id).await?;
    let document = parse_json_column(row.try_get("theme_prefs")?);
    Ok(Some(
        dto_from_row(state, tx, &row, roles, document, with_theme_prefs).await?,
    ))
}

/// `roles_for_user`: `super_admin` is never read from the database.
pub async fn roles_for_user(tx: &mut Tx, user_id: &str) -> ApiResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid AND r.name <> 'super_admin' ORDER BY r.name",
    )
    .bind(user_id)
    .fetch_all(tx.conn())
    .await?)
}

/// `roles_by_user_id`: one query for many users.
pub async fn roles_by_user_id(
    tx: &mut Tx,
    user_ids: &[String],
) -> ApiResult<std::collections::HashMap<String, Vec<String>>> {
    let mut out: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    if user_ids.is_empty() {
        return Ok(out);
    }
    let rows = sqlx::query(
        "SELECT ur.user_id::text AS user_id, r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = ANY($1::text[]::uuid[]) ORDER BY ur.user_id, r.name",
    )
    .bind(user_ids)
    .fetch_all(tx.conn())
    .await?;
    for row in rows {
        out.entry(row.try_get("user_id")?)
            .or_default()
            .push(row.try_get("name")?);
    }
    Ok(out)
}

async fn dtos_from_rows(
    state: &AppState,
    tx: &mut Tx,
    rows: Vec<sqlx::postgres::PgRow>,
) -> ApiResult<Vec<UserDto>> {
    let ids: Vec<String> = rows
        .iter()
        .map(|r| r.try_get::<String, _>("id"))
        .collect::<Result<_, _>>()?;
    let mut roles = roles_by_user_id(tx, &ids).await?;
    let mut out = Vec::with_capacity(rows.len());
    for (row, id) in rows.iter().zip(ids) {
        out.push(
            dto_from_row(
                state,
                tx,
                row,
                roles.remove(&id).unwrap_or_default(),
                None,
                false,
            )
            .await?,
        );
    }
    Ok(out)
}

async fn directory_page(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    include_inactive: bool,
    limit: i64,
    offset: i64,
) -> ApiResult<Vec<UserDto>> {
    let sql = format!(
        "SELECT {USER_DTO_COLUMNS}, {} FROM users u JOIN orgs o ON o.id = u.org_id \
         WHERE u.org_id = $1::uuid AND ($2::boolean OR u.status = 'active') ORDER BY u.username, u.id LIMIT $3 OFFSET $4",
        grace_column()
    );
    let rows = sqlx::query(&sql)
        .bind(org_id)
        .bind(include_inactive)
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await?;
    dtos_from_rows(state, tx, rows).await
}

const DIRECTORY_SCAN_BATCH: i64 = 500;

/// `user_dtos_for_org`: paged directory; `query` walks the org in username order, decrypting batches, and pages the MATCHES.
pub async fn user_dtos_for_org(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    include_inactive: bool,
    limit: i64,
    offset: i64,
    query: &str,
) -> ApiResult<Vec<UserDto>> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return directory_page(state, tx, org_id, include_inactive, limit, offset).await;
    }
    let mut matched: Vec<UserDto> = Vec::new();
    let mut to_skip = offset;
    let mut scanned = 0i64;
    while (matched.len() as i64) < limit {
        let batch = directory_page(
            state,
            tx,
            org_id,
            include_inactive,
            DIRECTORY_SCAN_BATCH,
            scanned,
        )
        .await?;
        let batch_len = batch.len() as i64;
        for user in batch {
            let hit = user.display_name.to_lowercase().contains(&needle)
                || user.username.to_lowercase().contains(&needle)
                || user.email.to_lowercase().contains(&needle);
            if !hit {
                continue;
            }
            if to_skip > 0 {
                to_skip -= 1;
            } else {
                matched.push(user);
                if matched.len() as i64 == limit {
                    break;
                }
            }
        }
        if batch_len < DIRECTORY_SCAN_BATCH {
            break;
        }
        scanned += DIRECTORY_SCAN_BATCH;
    }
    Ok(matched)
}

/// `user_dtos_by_ids`: any member of the caller's org regardless of status.
pub async fn user_dtos_by_ids(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_ids: &[String],
) -> ApiResult<Vec<UserDto>> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {USER_DTO_COLUMNS}, {} FROM users u JOIN orgs o ON o.id = u.org_id \
         WHERE u.org_id = $1::uuid AND u.id = ANY($2::text[]::uuid[]) ORDER BY u.username",
        grace_column()
    );
    let rows = sqlx::query(&sql)
        .bind(org_id)
        .bind(user_ids)
        .fetch_all(tx.conn())
        .await?;
    dtos_from_rows(state, tx, rows).await
}

// ── authorization version ────────────────────────────────────────────────────

pub async fn authz_version_of(tx: &mut Tx, user_id: &str) -> ApiResult<i64> {
    let v: Option<i64> = sqlx::query_scalar("SELECT authz_version FROM users WHERE id = $1::uuid")
        .bind(user_id)
        .fetch_optional(tx.conn())
        .await?;
    v.ok_or_else(|| ApiErr::internal_logged("authz_version_of", "user not found"))
}

/// `bump_authz`: invalidate every outstanding access token of these users.
pub async fn bump_authz(tx: &mut Tx, user_ids: &[String]) -> ApiResult<()> {
    if user_ids.is_empty() {
        return Ok(());
    }
    sqlx::query("SELECT authz_bump($1::text[]::uuid[])")
        .bind(user_ids)
        .execute(tx.conn())
        .await?;
    Ok(())
}

// ── sessions ─────────────────────────────────────────────────────────────────

/// `presence_memberships`: every ACTIVE membership of the identity (cross-org read under bypass, previous value restored).
/// Fails SOFT: any problem answers `[]` and the claim is omitted.
pub async fn presence_memberships(tx: &mut Tx, user_id: &str) -> Vec<(String, String)> {
    if dbx::savepoint(tx, "presence").await.is_err() {
        return Vec::new();
    }
    let result = dbx::with_bypass_restored(tx, async |tx| {
        let Some(identity) = identity_id_for_user(tx, user_id).await? else {
            return Ok(Vec::new());
        };
        let rows = sqlx::query(
            "SELECT id::text AS id, org_id::text AS org_id FROM users WHERE identity_id = $1::uuid AND status = 'active' ORDER BY created_at ASC",
        )
        .bind(identity)
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::new();
        for row in rows {
            out.push((row.try_get::<String, _>("org_id")?, row.try_get::<String, _>("id")?));
        }
        Ok::<_, ApiErr>(out)
    })
    .await;
    match result {
        Ok(list) => {
            let _ = dbx::release_savepoint(tx, "presence").await;
            list
        }
        Err(_) => {
            tracing::warn!(user_id = user_id, "presence_memberships_failed");
            let _ = dbx::rollback_to_savepoint(tx, "presence").await;
            Vec::new()
        }
    }
}

/// `issue_refresh_token`: (raw opaque secret, row id).
pub async fn issue_refresh_token(
    state: &AppState,
    tx: &mut Tx,
    user_id: &str,
    family_id: &str,
) -> ApiResult<(String, Uuid)> {
    let raw = tokens::new_secret()?;
    let id = dbx::new_uuid();
    sqlx::query(
        "INSERT INTO refresh_tokens (id, user_id, token_hash, family_id, expires_at) \
         VALUES ($1, $2::uuid, $3, $4::uuid, now() + make_interval(secs => $5::float8))",
    )
    .bind(id)
    .bind(user_id)
    .bind(tokens::sha256_bytes(&raw).to_vec())
    .bind(family_id)
    .bind(state.settings.jwt_refresh_ttl_seconds as f64)
    .execute(tx.conn())
    .await?;
    Ok((raw, id))
}

pub async fn org_pending_deletion(tx: &mut Tx, user_id: &str) -> ApiResult<bool> {
    let row = sqlx::query(
        "SELECT (o.delete_requested_at IS NOT NULL OR o.purge_after IS NOT NULL) AS pending, (o.deleted_at IS NOT NULL) AS deleted, \
                COALESCE(o.owner_user_id = u.id, false) AS is_owner \
           FROM users u JOIN orgs o ON o.id = u.org_id WHERE u.id = $1::uuid",
    )
    .bind(user_id)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else { return Ok(true) };
    if row.try_get::<bool, _>("deleted")? {
        return Ok(true);
    }
    Ok(row.try_get::<bool, _>("pending")? && !row.try_get::<bool, _>("is_owner")?)
}

fn policy(state: &AppState) -> Policy {
    Policy::from_settings(&state.settings)
}

pub async fn org_subscription_blocks(
    state: &AppState,
    tx: &mut Tx,
    user_id: &str,
) -> ApiResult<bool> {
    billing::org_subscription_blocks(tx, user_id, &policy(state)).await
}

async fn mint_session(
    state: &AppState,
    tx: &mut Tx,
    user_id: &str,
    family_id: &str,
    av: i64,
    dto: UserDto,
) -> ApiResult<SessionDto> {
    let memberships = presence_memberships(tx, user_id).await;
    let mut request = MintRequest::new(&dto.id, &dto.org_id, &dto.roles, &dto.username);
    request.plan = &dto.plan;
    request.memberships = &memberships;
    request.session_id = Some(family_id);
    request.authz_version = Some(av);
    let (token, ttl) = state
        .keys
        .mint(&request)
        .map_err(|e| ApiErr::internal_logged("mint", e))?;
    Ok(SessionDto {
        access_token: token,
        user: dto,
        expires_in: ttl,
    })
}

/// `build_session`: mint an access token + a new refresh family. Returns (SessionDTO, raw refresh, family_id).
pub async fn build_session(
    state: &AppState,
    tx: &mut Tx,
    user_id: &str,
) -> ApiResult<(SessionDto, String, String)> {
    let av = authz_version_of(tx, user_id).await?;
    let dto = user_dto(state, tx, user_id, false).await?.ok_or_else(|| {
        ApiErr::internal_logged("build_session", "user not found while building session")
    })?;
    if org_pending_deletion(tx, user_id).await? {
        return Err(ApiErr::forbidden("organization is pending deletion"));
    }
    if org_subscription_blocks(state, tx, user_id).await? {
        return Err(ApiErr::forbidden(
            "organization subscription is suspended; ask an owner or administrator to renew",
        ));
    }
    let family_id = dbx::s(dbx::new_uuid());
    let session = mint_session(state, tx, user_id, &family_id, av, dto).await?;
    let (raw, _) = issue_refresh_token(state, tx, user_id, &family_id).await?;
    Ok((session, raw, family_id))
}

/// Why a refresh was rejected (`RefreshError`): `code` decides what the client does (`reused`, `expired`, `deactivated` are
/// terminal; `unknown` is not logged as a family event).
#[derive(Clone, Debug)]
pub struct RefreshError {
    pub code: &'static str,
    pub message: &'static str,
    pub user_id: Option<String>,
    pub family_id: Option<String>,
    /// Finer than `code`, additive and informational (parity with Python `RefreshError.reason`). The wire `code` stays
    /// `reused` for a revoked family so deployed clients keep treating it as terminal; `reason` separates a REPLAYED token
    /// (possible theft) from one whose family a logout / role change / admin revocation ended (routine).
    pub reason: &'static str,
}

impl RefreshError {
    fn new(
        code: &'static str,
        message: &'static str,
        user_id: Option<&str>,
        family_id: Option<&str>,
    ) -> Self {
        Self {
            code,
            message,
            user_id: user_id.map(str::to_owned),
            family_id: family_id.map(str::to_owned),
            reason: code,
        }
    }

    fn with_reason(mut self, reason: &'static str) -> Self {
        self.reason = reason;
        self
    }
}

async fn revoke_family(tx: &mut Tx, family_id: &str) -> ApiResult<()> {
    sqlx::query("UPDATE refresh_tokens SET revoked = true WHERE family_id = $1::uuid")
        .bind(family_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// `rotate_refresh_token`. The OUTER error is an internal failure; the INNER is a rejection the caller answers AFTER
/// committing (the revocation that preceded it must persist).
pub async fn rotate_refresh_token(
    state: &AppState,
    tx: &mut Tx,
    raw_token: &str,
) -> ApiResult<Result<(SessionDto, String), RefreshError>> {
    let hash = tokens::sha256_bytes(raw_token).to_vec();
    let row = sqlx::query(
        "SELECT id, user_id::text AS user_id, family_id::text AS family_id, rotated_to, revoked, replay_granted_at IS NULL AS replay_unclaimed, (expires_at <= now()) AS expired \
           FROM refresh_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(hash)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Ok(Err(RefreshError::new(
            "unknown",
            "invalid refresh token",
            None,
            None,
        )));
    };
    let id: Uuid = row.try_get("id")?;
    let user_id: String = row.try_get("user_id")?;
    let family_id: String = row.try_get("family_id")?;
    let rotated_to: Option<Uuid> = row.try_get("rotated_to")?;
    let revoked: bool = row.try_get("revoked")?;
    let replay_unclaimed: bool = row.try_get("replay_unclaimed")?;
    let expired: bool = row.try_get("expired")?;

    if revoked || rotated_to.is_some() {
        let mut fresh_replay = false;
        if let Some(successor_id) = rotated_to {
            let successor = sqlx::query(
                "SELECT (now() - issued_at) <= make_interval(secs => $3::float8) AS within_grace, \
                        NOT EXISTS (SELECT 1 FROM refresh_tokens later WHERE later.family_id = $2::uuid AND later.issued_at > refresh_tokens.issued_at) AS is_latest \
                   FROM refresh_tokens WHERE id = $1 AND NOT revoked",
            )
            .bind(successor_id)
            .bind(&family_id)
            .bind(REFRESH_REPLAY_GRACE_SECONDS as f64)
            .fetch_optional(tx.conn())
            .await?;
            if replay_unclaimed && let Some(s) = successor {
                fresh_replay =
                    s.try_get::<bool, _>("is_latest")? && s.try_get::<bool, _>("within_grace")?;
            }
            if fresh_replay {
                sqlx::query("UPDATE refresh_tokens SET replay_granted_at = now() WHERE id = $1 AND replay_granted_at IS NULL")
                    .bind(id)
                    .execute(tx.conn())
                    .await?;
            }
        }
        if !fresh_replay {
            revoke_family(tx, &family_id).await?;
            return Ok(Err(RefreshError::new(
                "reused",
                "refresh token reuse detected",
                Some(&user_id),
                Some(&family_id),
            )
            // No successor was ever issued from this row = revoked, not rotated; a rotated token coming back is the replay.
            .with_reason(if rotated_to.is_some() {
                "replayed"
            } else {
                "revoked"
            })));
        }
    }
    if expired {
        return Ok(Err(RefreshError::new(
            "expired",
            "refresh token expired",
            Some(&user_id),
            Some(&family_id),
        )));
    }

    let status: Option<String> = sqlx::query_scalar("SELECT status FROM users WHERE id = $1::uuid")
        .bind(&user_id)
        .fetch_optional(tx.conn())
        .await?;
    if status.as_deref() != Some("active") {
        revoke_family(tx, &family_id).await?;
        return Ok(Err(RefreshError::new(
            "deactivated",
            "membership is no longer active",
            Some(&user_id),
            Some(&family_id),
        )));
    }
    if org_pending_deletion(tx, &user_id).await? {
        revoke_family(tx, &family_id).await?;
        return Ok(Err(RefreshError::new(
            "deactivated",
            "organization is pending deletion",
            Some(&user_id),
            Some(&family_id),
        )));
    }
    if org_subscription_blocks(state, tx, &user_id).await? {
        revoke_family(tx, &family_id).await?;
        return Ok(Err(RefreshError::new(
            "deactivated",
            "organization subscription is suspended",
            Some(&user_id),
            Some(&family_id),
        )));
    }

    let (new_raw, new_id) = issue_refresh_token(state, tx, &user_id, &family_id).await?;
    sqlx::query("UPDATE refresh_tokens SET rotated_to = $1, revoked = true WHERE id = $2 AND rotated_to IS NULL")
        .bind(new_id)
        .bind(id)
        .execute(tx.conn())
        .await?;
    let av = authz_version_of(tx, &user_id).await?;
    let dto = user_dto(state, tx, &user_id, false)
        .await?
        .ok_or_else(|| ApiErr::internal_logged("rotate_refresh_token", "user not found"))?;
    let session = mint_session(state, tx, &user_id, &family_id, av, dto).await?;
    Ok(Ok((session, new_raw)))
}

pub async fn revoke_family_by_token(tx: &mut Tx, raw_token: &str) -> ApiResult<()> {
    let family: Option<String> =
        sqlx::query_scalar("SELECT family_id::text FROM refresh_tokens WHERE token_hash = $1")
            .bind(tokens::sha256_bytes(raw_token).to_vec())
            .fetch_optional(tx.conn())
            .await?;
    if let Some(family) = family {
        revoke_family(tx, &family).await?;
    }
    Ok(())
}

/// One active session (refresh-token family); timestamps already `iso_z`.
#[derive(Clone, Debug)]
pub struct ActiveFamily {
    pub family_id: String,
    pub created_at: String,
    pub last_seen_at: String,
}

pub async fn list_active_sessions(tx: &mut Tx, user_id: &str) -> ApiResult<Vec<ActiveFamily>> {
    let sql = format!(
        "SELECT family_id::text AS family_id, {} AS created_at, {} AS last_seen_at FROM ( \
            SELECT family_id, MIN(issued_at) AS c, MAX(issued_at) AS l FROM refresh_tokens WHERE user_id = $1::uuid \
            GROUP BY family_id HAVING bool_or(NOT revoked AND expires_at > now())) f ORDER BY l DESC",
        dbx::iso_z("f.c"),
        dbx::iso_z("f.l")
    );
    let rows = sqlx::query(&sql).bind(user_id).fetch_all(tx.conn()).await?;
    rows.iter()
        .map(|r| {
            Ok(ActiveFamily {
                family_id: r.try_get("family_id")?,
                created_at: r.try_get("created_at")?,
                last_seen_at: r.try_get("last_seen_at")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(ApiErr::from)
}

/// `revoke_family_by_id`: scoped to the owner; false (no row) when absent or someone else's (IDOR-safe 404 upstream).
pub async fn revoke_family_by_id(tx: &mut Tx, user_id: &str, family_id: &str) -> ApiResult<bool> {
    let result = sqlx::query("UPDATE refresh_tokens SET revoked = true WHERE family_id = $1::uuid AND user_id = $2::uuid")
        .bind(family_id)
        .bind(user_id)
        .execute(tx.conn())
        .await?;
    let touched = result.rows_affected() > 0;
    if touched {
        bump_authz(tx, &[user_id.to_owned()]).await?;
    }
    Ok(touched)
}

/// `revoke_other_sessions`: every ACTIVE session of one user, optionally keeping one; returns the revoked family ids.
pub async fn revoke_other_sessions(
    tx: &mut Tx,
    user_id: &str,
    keep_family_id: Option<&str>,
) -> ApiResult<Vec<String>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "UPDATE refresh_tokens SET revoked = true WHERE user_id = $1::uuid AND NOT revoked \
         AND ($2::uuid IS NULL OR family_id != $2::uuid) RETURNING family_id::text",
    )
    .bind(user_id)
    .bind(keep_family_id)
    .fetch_all(tx.conn())
    .await?;
    if !rows.is_empty() {
        bump_authz(tx, &[user_id.to_owned()]).await?;
    }
    Ok(rows)
}

pub async fn revoke_all_user_tokens(tx: &mut Tx, user_id: &str) -> ApiResult<()> {
    sqlx::query("UPDATE refresh_tokens SET revoked = true WHERE user_id = $1::uuid")
        .bind(user_id)
        .execute(tx.conn())
        .await?;
    bump_authz(tx, &[user_id.to_owned()]).await
}

// ── identities ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct Identity {
    pub id: String,
    pub password_hash: String,
    pub email_verified: bool,
    pub failed_login_count: i32,
    /// Seconds until the lock ends when `locked_until > now()`, else `None`.
    pub lock_remaining_seconds: Option<f64>,
    pub has_lock_row: bool,
    pub last_user_id: Option<String>,
}

fn identity_from_row(row: &sqlx::postgres::PgRow) -> Result<Identity, sqlx::Error> {
    Ok(Identity {
        id: row.try_get("id")?,
        password_hash: row.try_get("password_hash")?,
        email_verified: row
            .try_get::<Option<bool>, _>("email_verified")?
            .unwrap_or(false),
        failed_login_count: row
            .try_get::<Option<i32>, _>("failed_login_count")?
            .unwrap_or(0),
        lock_remaining_seconds: row.try_get("lock_remaining")?,
        has_lock_row: row.try_get("has_lock")?,
        last_user_id: row.try_get("last_user_id")?,
    })
}

const IDENTITY_SELECT: &str = "SELECT id::text AS id, password_hash, email_verified, failed_login_count, \
    CASE WHEN locked_until > now() THEN extract(epoch FROM locked_until - now())::float8 END AS lock_remaining, \
    (locked_until IS NOT NULL) AS has_lock, last_user_id::text AS last_user_id FROM identities";

pub async fn identity_by_bidx(tx: &mut Tx, email_bidx: &[u8]) -> ApiResult<Option<Identity>> {
    let row = sqlx::query(&format!("{IDENTITY_SELECT} WHERE email_bidx = $1"))
        .bind(email_bidx.to_vec())
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.as_ref().map(identity_from_row).transpose()?)
}

pub async fn identity_id_for_user(tx: &mut Tx, user_id: &str) -> ApiResult<Option<String>> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT identity_id::text FROM users WHERE id = $1::uuid",
    )
    .bind(user_id)
    .fetch_optional(tx.conn())
    .await?
    .flatten())
}

/// `default_membership`: last-used if still an active membership, else the oldest ACTIVE one.
pub async fn default_membership(tx: &mut Tx, identity: &Identity) -> ApiResult<Option<String>> {
    if let Some(last) = &identity.last_user_id {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT id::text FROM users WHERE id = $1::uuid AND identity_id = $2::uuid AND status = 'active'",
        )
        .bind(last)
        .bind(&identity.id)
        .fetch_optional(tx.conn())
        .await?;
        if row.is_some() {
            return Ok(row);
        }
    }
    Ok(sqlx::query_scalar("SELECT id::text FROM users WHERE identity_id = $1::uuid AND status = 'active' ORDER BY created_at ASC LIMIT 1")
        .bind(&identity.id)
        .fetch_optional(tx.conn())
        .await?)
}

pub async fn has_any_membership(tx: &mut Tx, identity_id: &str) -> ApiResult<bool> {
    Ok(
        sqlx::query_scalar::<_, i32>("SELECT 1 FROM users WHERE identity_id = $1::uuid LIMIT 1")
            .bind(identity_id)
            .fetch_optional(tx.conn())
            .await?
            .is_some(),
    )
}

pub async fn membership_in_org(
    tx: &mut Tx,
    identity_id: &str,
    org_id: &str,
) -> ApiResult<Option<String>> {
    Ok(sqlx::query_scalar("SELECT id::text FROM users WHERE identity_id = $1::uuid AND org_id = $2::uuid AND status = 'active' LIMIT 1")
        .bind(identity_id)
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?)
}

#[derive(Clone, Debug, Serialize)]
pub struct MembershipRow {
    pub user_id: String,
    pub org_id: String,
    pub org_name: String,
    pub roles: Vec<String>,
}

pub async fn memberships_for_identity(
    tx: &mut Tx,
    identity_id: &str,
) -> ApiResult<Vec<MembershipRow>> {
    let rows = sqlx::query(
        "SELECT u.id::text AS user_id, u.org_id::text AS org_id, o.name AS org_name FROM users u JOIN orgs o ON o.id = u.org_id \
         WHERE u.identity_id = $1::uuid AND u.status = 'active' ORDER BY o.name",
    )
    .bind(identity_id)
    .fetch_all(tx.conn())
    .await?;
    let mut out = Vec::new();
    for row in rows {
        let user_id: String = row.try_get("user_id")?;
        let roles = roles_for_user(tx, &user_id).await?;
        out.push(MembershipRow {
            user_id,
            org_id: row.try_get("org_id")?,
            org_name: row.try_get("org_name")?,
            roles,
        });
    }
    Ok(out)
}

pub async fn membership_page_for_identity(
    tx: &mut Tx,
    identity_id: &str,
    search: &str,
    limit: i64,
    offset: i64,
) -> ApiResult<(Vec<MembershipRow>, bool)> {
    let rows = sqlx::query(
        "SELECT u.id::text AS user_id, u.org_id::text AS org_id, o.name AS org_name FROM users u JOIN orgs o ON o.id = u.org_id \
         WHERE u.identity_id = $1::uuid AND u.status = 'active' AND ($2 = '' OR strpos(lower(o.name), lower($2)) > 0) \
         ORDER BY lower(o.name), o.id LIMIT $3 OFFSET $4",
    )
    .bind(identity_id)
    .bind(search.trim())
    .bind(limit + 1)
    .bind(offset)
    .fetch_all(tx.conn())
    .await?;
    let has_more = rows.len() as i64 > limit;
    let mut items = Vec::new();
    for row in rows.iter().take(limit as usize) {
        let user_id: String = row.try_get("user_id")?;
        let roles = roles_for_user(tx, &user_id).await?;
        items.push(MembershipRow {
            user_id,
            org_id: row.try_get("org_id")?,
            org_name: row.try_get("org_name")?,
            roles,
        });
    }
    Ok((items, has_more))
}

pub async fn touch_last_user(tx: &mut Tx, identity_id: &str, user_id: &str) -> ApiResult<()> {
    sqlx::query("UPDATE identities SET last_user_id = $1::uuid WHERE id = $2::uuid")
        .bind(user_id)
        .bind(identity_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// `register_failed_login`: atomic increment; locks at `login_max_failed_attempts`. Returns the lock seconds (0 if not locked).
pub async fn register_failed_login(
    state: &AppState,
    tx: &mut Tx,
    identity_id: &str,
) -> ApiResult<i64> {
    let count: i32 = sqlx::query_scalar("UPDATE identities SET failed_login_count = failed_login_count + 1 WHERE id = $1::uuid RETURNING failed_login_count")
        .bind(identity_id)
        .fetch_one(tx.conn())
        .await?;
    if i64::from(count) >= state.settings.login_max_failed_attempts {
        sqlx::query("UPDATE identities SET failed_login_count = 0, locked_until = now() + make_interval(mins => $1::int) WHERE id = $2::uuid")
            .bind(state.settings.lockout_minutes as i32)
            .bind(identity_id)
            .execute(tx.conn())
            .await?;
        return Ok(state.settings.lockout_minutes * 60);
    }
    Ok(0)
}

/// `FailedAttempt` + `record_failed_attempts`: the caller's transaction must be ROLLED BACK (dropped) first, then this
/// opens a short new transaction to count the attempt, and returns the error to answer (429 with `Retry-After` when that
/// attempt locked the identity, else `http_exc`). Never call it while the caller's connection is still held.
pub async fn record_failed_attempt(
    state: &AppState,
    identity_id: &str,
    http_exc: ApiErr,
    locked_detail: &str,
) -> ApiErr {
    let counted = async {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let secs = register_failed_login(state, &mut tx, identity_id).await?;
        tx.commit().await.map_err(ApiErr::from)?;
        Ok::<i64, ApiErr>(secs)
    }
    .await;
    match counted {
        Ok(secs) if secs > 0 => ApiErr::rate_limited(locked_detail, secs),
        Ok(_) => http_exc,
        Err(e) => e,
    }
}

pub const LOCKED_DETAIL: &str = "account temporarily locked due to failed logins; try again later";

pub async fn reset_identity_lockout(tx: &mut Tx, identity_id: &str) -> ApiResult<()> {
    sqlx::query(
        "UPDATE identities SET failed_login_count = 0, locked_until = NULL WHERE id = $1::uuid",
    )
    .bind(identity_id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

pub async fn set_identity_password(
    tx: &mut Tx,
    identity_id: &str,
    new_hash: &str,
) -> ApiResult<()> {
    sqlx::query("UPDATE identities SET password_hash = $1 WHERE id = $2::uuid")
        .bind(new_hash)
        .bind(identity_id)
        .execute(tx.conn())
        .await?;
    sqlx::query("UPDATE users SET password_hash = $1 WHERE identity_id = $2::uuid")
        .bind(new_hash)
        .bind(identity_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn set_identity_verified(tx: &mut Tx, identity_id: &str) -> ApiResult<()> {
    sqlx::query("UPDATE identities SET email_verified = true WHERE id = $1::uuid")
        .bind(identity_id)
        .execute(tx.conn())
        .await?;
    sqlx::query("UPDATE users SET email_verified = true WHERE identity_id = $1::uuid")
        .bind(identity_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn revoke_all_identity_tokens(tx: &mut Tx, identity_id: &str) -> ApiResult<()> {
    sqlx::query("UPDATE refresh_tokens SET revoked = true WHERE user_id IN (SELECT id FROM users WHERE identity_id = $1::uuid)")
        .bind(identity_id)
        .execute(tx.conn())
        .await?;
    sqlx::query("SELECT authz_bump(ARRAY(SELECT id FROM users WHERE identity_id = $1::uuid))")
        .bind(identity_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn role_id(tx: &mut Tx, name: &str) -> ApiResult<i32> {
    let id: Option<i32> = sqlx::query_scalar("SELECT id FROM roles WHERE name = $1")
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
    id.ok_or_else(|| ApiErr::internal_logged("role_id", format!("role {name:?} not seeded")))
}

pub async fn update_display_name(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    display_name: &str,
) -> ApiResult<()> {
    let enc = state
        .cryptor
        .encrypt(tx, org_id, Some(display_name))
        .await?;
    sqlx::query("UPDATE users SET display_name_enc = $1 WHERE id = $2::uuid")
        .bind(enc)
        .bind(user_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn update_avatar(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    avatar_url: &str,
) -> ApiResult<()> {
    let enc = state.cryptor.encrypt(tx, org_id, Some(avatar_url)).await?;
    sqlx::query("UPDATE users SET avatar_enc = $1 WHERE id = $2::uuid")
        .bind(enc)
        .bind(user_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// A uniform password-hash helper for callers that create credentials.
pub async fn hash_new_password(state: &AppState, pw: &str) -> ApiResult<String> {
    password::hash_password(state.hash_params, pw).await
}

// ── slugs ────────────────────────────────────────────────────────────────────

/// python-slugify for ASCII input: lower-case, quotes dropped, runs of non-alphanumerics become one `-`, trimmed.
/// NON-ASCII letters are treated as separators (legacy transliterates them with text-unidecode; see the migration doc).
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in name.chars() {
        if c == '\'' || c == '\u{2019}' {
            continue;
        }
        if c.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    out
}

/// `unique_slug`: `base`, then `base-2`, `base-3`, ... (probes `orgs` across orgs, so the caller is under bypass).
pub async fn unique_slug(tx: &mut Tx, org_name: &str) -> ApiResult<String> {
    let base = Some(slugify(org_name))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "org".to_owned());
    let mut candidate = base.clone();
    let mut i = 1;
    loop {
        let exists = sqlx::query_scalar::<_, i32>("SELECT 1 FROM orgs WHERE slug = $1")
            .bind(&candidate)
            .fetch_optional(tx.conn())
            .await?;
        if exists.is_none() {
            return Ok(candidate);
        }
        i += 1;
        candidate = format!("{base}-{i}");
    }
}

/// JSON value helper used by routes.
pub fn to_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or_else(|_| json!(null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_matches_python_slugify_for_ascii() {
        assert_eq!(slugify("Acme Corp"), "acme-corp");
        assert_eq!(slugify("  It's  a--Test! "), "its-a-test");
        assert_eq!(slugify("***"), "");
    }

    #[test]
    fn theme_prefs_strict_and_fallback() {
        let ok = theme_prefs_from_document(
            &json!({"theme": "rose-dark", "customColors": ["#aabbcc"], "customActive": true}),
        );
        assert_eq!(ok.map(|t| t.theme), Some("rose-dark".to_owned()));
        let bad = theme_prefs_from_document(
            &json!({"theme": "x!", "customColors": ["#aabbcc"], "customActive": true}),
        )
        .expect("fallback");
        assert_eq!(bad.theme, "bluePurple");
        assert!(bad.custom_active && bad.custom_colors.is_some());
        let none = theme_prefs_from_document(
            &json!({"theme": "x!", "customColors": ["zz"], "customActive": true}),
        )
        .expect("fallback");
        assert!(!none.custom_active && none.custom_colors.is_none());
        assert!(theme_prefs_from_document(&json!([1])).is_none());
    }

    #[test]
    fn revision_parsing() {
        assert_eq!(
            custom_theme_revision(&json!({"customThemeRevision": 5})),
            Some(5)
        );
        assert_eq!(
            custom_theme_revision(&json!({"customThemeRevision": "7"})),
            Some(7)
        );
        assert_eq!(
            custom_theme_revision(&json!({"customThemeRevision": 99999999999i64})),
            Some(2_147_483_647)
        );
        assert_eq!(
            custom_theme_revision(&json!({"customThemeRevision": -1})),
            None
        );
        assert_eq!(custom_theme_revision(&json!({})), None);
    }
}

// ── find-or-create identity (shared by create-org and invite accept) ─────────

/// Result of [`resolve_or_create_identity`].
#[derive(Clone, Debug)]
pub struct ResolvedIdentity {
    pub id: String,
    pub password_hash: String,
    pub is_new: bool,
    /// The IDENTITY's own `email_verified` when one already existed (always false when `is_new`).
    pub existing_email_verified: bool,
}

/// `resolve_or_create_identity`: reuse an existing identity's shared credential once its password verifies, else mint a fresh one.
/// A wrong password is a guessing surface gated by the SAME lockout as login: it returns [`crate::mfa::StepErr::Failed`] carrying
/// `already_registered_error`, to be counted by the caller AFTER its transaction rolled back (legacy `FailedAttempt`).
pub async fn resolve_or_create_identity(
    state: &AppState,
    tx: &mut Tx,
    email_bidx: &[u8],
    password_value: &str,
    new_identity_email_verified: bool,
    already_registered_error: ApiErr,
) -> Result<ResolvedIdentity, crate::mfa::StepErr> {
    let select = "SELECT id::text AS id, password_hash, email_verified, failed_login_count, \
        CASE WHEN locked_until > now() THEN extract(epoch FROM locked_until - now())::float8 END AS lock_remaining, \
        (locked_until IS NOT NULL) AS has_lock, last_user_id::text AS last_user_id FROM identities WHERE email_bidx = $1";
    let mut existing = sqlx::query(select)
        .bind(email_bidx.to_vec())
        .fetch_optional(tx.conn())
        .await?;
    if existing.is_none() {
        let identity_id = dbx::new_uuid();
        let hash = password::hash_password(state.hash_params, password_value).await?;
        dbx::savepoint(tx, "new_identity").await?;
        let inserted = sqlx::query("INSERT INTO identities (id, email_bidx, password_hash, email_verified) VALUES ($1, $2, $3, $4)")
            .bind(identity_id)
            .bind(email_bidx.to_vec())
            .bind(&hash)
            .bind(new_identity_email_verified)
            .execute(tx.conn())
            .await;
        match inserted {
            Ok(_) => {
                dbx::release_savepoint(tx, "new_identity").await?;
                return Ok(ResolvedIdentity {
                    id: dbx::s(identity_id),
                    password_hash: hash,
                    is_new: true,
                    existing_email_verified: false,
                });
            }
            Err(e) if dbx::is_unique_violation(&e) => {
                // A concurrent caller created it first (email_bidx is UNIQUE): fall through to the existing-identity path.
                dbx::rollback_to_savepoint(tx, "new_identity").await?;
                existing = sqlx::query(select)
                    .bind(email_bidx.to_vec())
                    .fetch_optional(tx.conn())
                    .await?;
            }
            Err(e) => {
                dbx::rollback_to_savepoint(tx, "new_identity").await?;
                return Err(ApiErr::from(e).into());
            }
        }
    }
    let Some(row) = existing else {
        return Err(ApiErr::internal_logged(
            "resolve_or_create_identity",
            "unique violation without a row",
        )
        .into());
    };
    let ident = identity_from_row(&row).map_err(ApiErr::from)?;
    if let Some(remaining) = ident.lock_remaining_seconds {
        return Err(ApiErr::rate_limited(LOCKED_DETAIL, (remaining as i64).max(1)).into());
    }
    if !password::verify_password(&ident.password_hash, password_value).await {
        return Err(crate::mfa::StepErr::Failed {
            identity_id: ident.id,
            exc: already_registered_error,
            locked_detail: LOCKED_DETAIL,
        });
    }
    Ok(ResolvedIdentity {
        id: ident.id,
        password_hash: ident.password_hash,
        is_new: false,
        existing_email_verified: ident.email_verified,
    })
}
