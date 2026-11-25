//! Public OAuth2 authorization-code callback (`app/routes/oauth.py`) - NO JWT.
//!
//! Mounted at `/ext/{provider}/oauth/callback`. The provider redirects the user's browser here
//! with `code` + `state`. The state is validated and single-use consumed (CSRF/TTL/browser
//! binding), the code exchanged (PKCE), the identity resolved, the connection stored with
//! encrypted tokens, and the browser sent back to the app.
//!
//! Isolation: only the state lookup (which is what reveals the org) runs in the system scope.
//! Everything after it - connection upsert, identity upsert, DEK access - runs in a transaction
//! scoped to the org named by the state row, which is stricter than the legacy (it stayed in
//! bypass-RLS for the whole request).

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use bliss_db::system::SystemPurpose;
use bliss_db::{OrgId, Tenant};
use bliss_error::ApiError;
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

use crate::app::{AppState, internal};
use crate::finish::finish;
use crate::provider::oauth::{
    self, ConfigCreds, browser_session_cookie_name, browser_session_matches,
};

fn db_err(e: impl std::fmt::Display) -> ApiError {
    internal("database", e)
}

/// Starlette `QueryParams.get`: the LAST occurrence of a key wins.
fn query_params(uri: &Uri) -> HashMap<String, String> {
    form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for header in headers.get_all("cookie") {
        let Ok(text) = header.to_str() else { continue };
        for part in text.split(';') {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            if key.trim() == name {
                return Some(value.trim().trim_matches('"').to_owned());
            }
        }
    }
    None
}

fn truthy(value: Option<&String>) -> Option<&str> {
    value.map(String::as_str).filter(|s| !s.is_empty())
}

pub async fn oauth_callback(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, ApiError> {
    let query = query_params(&uri);
    let web_origin = state.web_origin.as_ref();

    if let Some(error) = truthy(query.get("error")) {
        // The state (and so the return mode) is unknown this early. URL-encoded because the value
        // is attacker-controlled and lands in a Location header the SPA reads back.
        let error_param = oauth::quote(error);
        let mut error_state = truthy(query.get("state")).map(str::to_owned);
        let mut redirect_after: Option<String> = None;
        if let Some(candidate) = error_state.clone() {
            // A routine decline on the consent screen is the common case. The row carries an
            // ENCRYPTED snapshot of the org's client secret and the PKCE verifier, so consume it
            // now rather than leave it for the retention sweep. Unknown state: silent no-op.
            let mut tx = state
                .db
                .begin_system(SystemPurpose::AuthPreContext)
                .await
                .map_err(db_err)?;
            let row = sqlx::query(
                "SELECT provider, redirect_after, browser_session_hash FROM oauth_states WHERE state = $1",
            )
            .bind(&candidate)
            .fetch_optional(tx.conn())
            .await
            .map_err(db_err)?;
            let cookie = cookie_value(&headers, &browser_session_cookie_name(&candidate));
            let matched = match &row {
                Some(row) => {
                    let stored_provider: String = row.try_get(0).map_err(db_err)?;
                    let hash: Option<String> = row.try_get(2).map_err(db_err)?;
                    stored_provider == provider
                        && browser_session_matches(hash.as_deref(), cookie.as_deref())
                }
                None => false,
            };
            if matched {
                if let Some(row) = &row {
                    redirect_after = row.try_get(1).map_err(db_err)?;
                }
                sqlx::query("DELETE FROM oauth_states WHERE state = $1")
                    .bind(&candidate)
                    .execute(tx.conn())
                    .await
                    .map_err(db_err)?;
                tx.commit().await.map_err(db_err)?;
            } else {
                tx.rollback().await.map_err(db_err)?;
                error_state = None;
            }
        }
        return Ok(finish(
            web_origin,
            redirect_after.as_deref(),
            &format!("?error={error_param}"),
            error_state.as_deref(),
        ));
    }

    let (Some(code), Some(oauth_state)) = (truthy(query.get("code")), truthy(query.get("state")))
    else {
        return Err(ApiError::new(400, "missing code/state"));
    };

    // ── tx1 (system scope): resolve + single-use consume the state, snapshot credentials ─────
    let mut tx = state
        .db
        .begin_system(SystemPurpose::AuthPreContext)
        .await
        .map_err(db_err)?;
    let row = sqlx::query(
        "SELECT org_id, owner_user_id, provider, code_verifier_enc, expires_at < now(), \
                redirect_after, app_credential_id, client_id_enc, client_secret_enc, tenant, \
                browser_session_hash \
         FROM oauth_states WHERE state = $1",
    )
    .bind(oauth_state)
    .fetch_optional(tx.conn())
    .await
    .map_err(db_err)?;
    let invalid = || ApiError::new(400, "invalid state");
    let Some(row) = row else {
        return Err(invalid());
    };
    let stored_provider: String = row.try_get(2).map_err(db_err)?;
    if stored_provider != provider {
        return Err(invalid());
    }
    let session_hash: Option<String> = row.try_get(10).map_err(db_err)?;
    let cookie = cookie_value(&headers, &browser_session_cookie_name(oauth_state));
    if !browser_session_matches(session_hash.as_deref(), cookie.as_deref()) {
        return Err(invalid());
    }
    // Single-use: consume the state now, whatever happens next.
    sqlx::query("DELETE FROM oauth_states WHERE state = $1")
        .bind(oauth_state)
        .execute(tx.conn())
        .await
        .map_err(db_err)?;
    let expired: bool = row.try_get(4).map_err(db_err)?;
    if expired {
        tx.commit().await.map_err(db_err)?;
        return Err(ApiError::new(400, "state expired"));
    }
    let org: Uuid = row.try_get(0).map_err(db_err)?;
    let owner: Uuid = row.try_get(1).map_err(db_err)?;
    let redirect_after: Option<String> = row.try_get(5).map_err(db_err)?;
    let app_credential_id: Option<Uuid> = row.try_get(6).map_err(db_err)?;
    let org_text = org.to_string();

    // Redeem against the EXACT credentials snapshotted when the flow started, never re-resolved
    // by (org, vendor): a secret rotated mid-consent would otherwise fail with invalid_client.
    let client_id_enc: Option<Vec<u8>> = row.try_get(7).map_err(db_err)?;
    let client_secret_enc: Option<Vec<u8>> = row.try_get(8).map_err(db_err)?;
    let verifier_enc: Option<Vec<u8>> = row.try_get(3).map_err(db_err)?;
    let tenant: Option<String> = row.try_get(9).map_err(db_err)?;
    let client_id = state
        .cryptor
        .decrypt(&mut tx, &org_text, client_id_enc.as_deref())
        .await
        .map_err(|e| internal("decrypt", e))?;
    let client_secret = state
        .cryptor
        .decrypt(&mut tx, &org_text, client_secret_enc.as_deref())
        .await
        .map_err(|e| internal("decrypt", e))?;
    let verifier = state
        .cryptor
        .decrypt(&mut tx, &org_text, verifier_enc.as_deref())
        .await
        .map_err(|e| internal("decrypt", e))?;
    let config_creds = match (&client_id, &client_secret) {
        (Some(id), Some(secret)) if !id.is_empty() && !secret.is_empty() => Some(ConfigCreds {
            client_id: id,
            client_secret: secret,
            tenant: tenant.as_deref(),
        }),
        _ => None,
    };
    let cfg = oauth::config_for(&provider, config_creds.as_ref(), &state.http.endpoints);
    tx.commit().await.map_err(db_err)?;
    let redirect = redirect_after.as_deref();
    let Some(cfg) = cfg else {
        // The credentials were deleted mid-flow. State is already consumed.
        return Ok(finish(
            web_origin,
            redirect,
            "?error=not_configured",
            Some(oauth_state),
        ));
    };

    // ── provider exchange (no database connection held) ─────────────────────────────────────
    let redirect_uri = oauth::redirect_uri_for(&state.public_base_url, &provider);
    let exchanged = async {
        let tokens = oauth::exchange_code(
            &state.http,
            &cfg,
            code,
            verifier.as_deref().unwrap_or(""),
            &redirect_uri,
        )
        .await?;
        let Value::Object(map) = &tokens else {
            return Err(crate::provider::ProviderError::Decode(
                "token response is not an object".into(),
            ));
        };
        let access = map.get("access_token").map(py_text).unwrap_or_default();
        let identity = oauth::fetch_identity(&state.http, &cfg, &access).await?;
        Ok((tokens, identity))
    }
    .await;
    let (tokens, identity) = match exchanged {
        Ok(pair) => pair,
        Err(error) => {
            tracing::warn!(provider = %provider, error = %error, "oauth_callback_failed");
            return Ok(finish(
                web_origin,
                redirect,
                "?error=oauth_failed",
                Some(oauth_state),
            ));
        }
    };

    // ── tx2 (tenant scope = the org named by the state row): store the connection ───────────
    let access_token = tokens.get("access_token").map(py_text).unwrap_or_default();
    let refresh_token = tokens
        .get("refresh_token")
        .filter(|v| !is_falsy(v))
        .map(py_text);
    let expires_in = expires_in(tokens.get("expires_in")).map_err(|e| internal("expires_in", e))?;
    let scopes = scopes_of(tokens.get("scope"), &cfg.scopes).map_err(|e| internal("scope", e))?;
    let ext_id = identity.account_id.clone();
    let mut tx = state
        .db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(db_err)?;
    let access_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&access_token))
        .await
        .map_err(|e| internal("encrypt", e))?;
    let refresh_enc = match &refresh_token {
        Some(token) => state
            .cryptor
            .encrypt(&mut tx, &org_text, Some(token))
            .await
            .map_err(|e| internal("encrypt", e))?,
        None => None,
    };
    let (ext_enc, ext_bidx) = if ext_id.is_empty() {
        (None, None)
    } else {
        (
            state
                .cryptor
                .encrypt(&mut tx, &org_text, Some(&ext_id))
                .await
                .map_err(|e| internal("encrypt", e))?,
            Some(state.cryptor.blind_index(&ext_id).to_vec()),
        )
    };
    let connection: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO integration_connections \
            (id, org_id, owner_user_id, created_by, scope_kind, provider, status, display_label, \
             access_token_enc, refresh_token_enc, oauth_app_credential_id, \
             external_account_id_enc, external_account_id_bidx, token_expires_at, scopes) \
         VALUES ($1, $2, $3, $3, 'user', $4, 'connected', $5, $6, $7, $8, $9, $10, \
                 CASE WHEN $11 > 0 THEN now() + make_interval(secs => $11::double precision) ELSE NULL END, $12) \
         ON CONFLICT (org_id, provider, external_account_id_bidx) \
             WHERE external_account_id_bidx IS NOT NULL \
         DO UPDATE SET \
            access_token_enc = EXCLUDED.access_token_enc, \
            refresh_token_enc = COALESCE(EXCLUDED.refresh_token_enc, integration_connections.refresh_token_enc), \
            oauth_app_credential_id = EXCLUDED.oauth_app_credential_id, \
            display_label = EXCLUDED.display_label, \
            token_expires_at = EXCLUDED.token_expires_at, \
            status = 'connected', last_error = NULL, updated_at = now() \
         WHERE integration_connections.owner_user_id = EXCLUDED.owner_user_id \
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(org)
    .bind(owner)
    .bind(&provider)
    .bind(&identity.label)
    .bind(access_enc)
    .bind(refresh_enc)
    .bind(app_credential_id)
    .bind(ext_enc)
    .bind(ext_bidx)
    .bind(expires_in)
    .bind(&scopes)
    .fetch_optional(tx.conn())
    .await
    .map_err(db_err)?;
    let Some(connection) = connection else {
        // The conflict path's WHERE blocked the update: this exact external account is already
        // connected under a DIFFERENT owner. Their tokens are left untouched.
        tx.commit().await.map_err(db_err)?;
        return Ok(finish(
            web_origin,
            redirect,
            "?error=already_connected_by_teammate",
            Some(oauth_state),
        ));
    };

    // Auto-derive this account's mention handles in the SAME transaction as the connection.
    for (kind, handle) in &identity.handles {
        let handle_enc = state
            .cryptor
            .encrypt(&mut tx, &org_text, Some(handle))
            .await
            .map_err(|e| internal("encrypt", e))?;
        sqlx::query(
            "INSERT INTO provider_identities \
                (id, org_id, user_id, provider, handle_kind, external_handle_enc, \
                 external_handle_bidx, source, connection_id, verified_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'oauth', $8, now()) \
             ON CONFLICT (org_id, provider, external_handle_bidx) DO UPDATE SET \
                user_id = EXCLUDED.user_id, handle_kind = EXCLUDED.handle_kind, source = 'oauth', \
                connection_id = EXCLUDED.connection_id, verified_at = now(), updated_at = now()",
        )
        .bind(Uuid::now_v7())
        .bind(org)
        .bind(owner)
        .bind(&provider)
        .bind(kind)
        .bind(handle_enc)
        .bind(state.cryptor.blind_index(handle).to_vec())
        .bind(connection)
        .execute(tx.conn())
        .await
        .map_err(db_err)?;
    }
    tx.commit().await.map_err(db_err)?;
    Ok(finish(
        web_origin,
        redirect,
        &format!("?connected={provider}"),
        Some(oauth_state),
    ))
}

fn is_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Number(n) => n.as_f64() == Some(0.0),
    }
}

fn py_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

/// `int(tokens.get("expires_in") or 0)`: numbers truncate toward zero, numeric strings parse,
/// anything else is the ValueError/TypeError the legacy let escape as a 500.
fn expires_in(value: Option<&Value>) -> Result<i64, String> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(v) if is_falsy(v) => Ok(0),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .ok_or_else(|| "expires_in out of range".to_owned()),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| "expires_in is not an integer".to_owned()),
        Some(Value::Bool(true)) => Ok(1),
        Some(_) => Err("expires_in has an unsupported type".to_owned()),
    }
}

/// `(tokens.get("scope") or "").split() or list(cfg.scopes)`
fn scopes_of(value: Option<&Value>, default: &[String]) -> Result<Vec<String>, String> {
    let text = match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) if is_falsy(v) => String::new(),
        Some(_) => return Err("scope has an unsupported type".to_owned()),
    };
    let parts: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    Ok(if parts.is_empty() {
        default.to_vec()
    } else {
        parts
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn expires_in_follows_python_int_of_or_zero() {
        assert_eq!(expires_in(None), Ok(0));
        assert_eq!(expires_in(Some(&json!(3599))), Ok(3599));
        assert_eq!(expires_in(Some(&json!(3599.9))), Ok(3599));
        assert_eq!(expires_in(Some(&json!("3600"))), Ok(3600));
        assert_eq!(expires_in(Some(&json!(null))), Ok(0));
        assert_eq!(expires_in(Some(&json!(""))), Ok(0));
        assert!(expires_in(Some(&json!("soon"))).is_err());
        assert!(expires_in(Some(&json!([1]))).is_err());
    }

    #[test]
    fn scopes_fall_back_to_the_configured_scopes() {
        let default = vec!["a".to_owned()];
        assert_eq!(scopes_of(None, &default), Ok(default.clone()));
        assert_eq!(
            scopes_of(Some(&json!("x  y\tz")), &default).unwrap(),
            ["x", "y", "z"]
        );
        assert_eq!(
            scopes_of(Some(&json!("   ")), &default),
            Ok(default.clone())
        );
        assert!(scopes_of(Some(&json!(["x"])), &default).is_err());
    }

    #[test]
    fn query_params_last_value_wins_and_cookies_parse() {
        let uri: Uri = "/x?state=a&state=b&error=&code=%20c".parse().unwrap();
        let q = query_params(&uri);
        assert_eq!(q["state"], "b");
        assert_eq!(q["code"], " c");
        assert!(truthy(q.get("error")).is_none());
        let mut headers = HeaderMap::new();
        headers.insert("cookie", "a=1; bw_oauth_x=tok; b=2".parse().unwrap());
        assert_eq!(cookie_value(&headers, "bw_oauth_x").as_deref(), Some("tok"));
        assert_eq!(cookie_value(&headers, "missing"), None);
    }
}
