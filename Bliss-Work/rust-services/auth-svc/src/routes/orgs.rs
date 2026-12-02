//! `POST /auth/orgs` (`routes/auth.py::create_org`): create an organization and its Owner.
//!
//! Order preserved: origin guard, content type (415), body validation, CAPTCHA (before any DB/Argon2 work), password POLICY (422), then ONE transaction:
//! slug probe under bypass -> bypass off + bind the NEW org -> site placement (`routing::place_org`: directory row + `routing.upserted`
//! event, 503 when no site has capacity) -> org row (unique `orgs_slug_key` -> 409) -> encrypted email/display name -> find-or-create the
//! shared identity (existing identities must prove their password and are counted against the lockout) -> user + `org_admin` role ->
//! Owner assignment -> 7-day trial -> `user.created` event -> `org.created` audit -> email-verification link for a BRAND-NEW identity ->
//! MFA pending for an existing identity that owes a second factor, else a session. 201 with the session or the MFA-pending body.
//!
//! Capacity alerts and the no-capacity page go through `routing_workers::notify_*` (fire-and-forget, after the commit).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::account;
use crate::audit::write_audit;
use crate::billing::{self, Policy};
use crate::captcha;
use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::mfa::{self, StepErr};
use crate::password::{PASSWORD_POLICY_MESSAGE, password_meets_policy};
use crate::routes::auth::{refresh_cookie_value, set_cookie};
use crate::routing;
use crate::security::{enforce_origin, require_json_content_type};
use crate::service;
use crate::state::AppState;
use crate::validate::Fields;

enum Created {
    Session(Box<service::SessionDto>, String),
    Mfa(mfa::MfaPending),
}

/// A validated `POST /auth/orgs` body (`CreateOrgRequest`). Names are already trimmed.
pub struct CreateOrgBody {
    pub org_name: String,
    pub email: String,
    pub password: String,
    pub display_name: String,
    pub captcha_id: Option<String>,
    pub captcha_value: Option<String>,
}

/// `CreateOrgRequest` validation, in declaration order with every field error collected (422), exactly what the
/// legacy pydantic model produces: `orgName`/`displayName` trimmed, non-empty and free of control characters.
pub fn parse_create_org(body: &[u8]) -> ApiResult<CreateOrgBody> {
    let mut f = Fields::parse(body)?;
    let org_name = f.str_req_name("orgName", 1, 100);
    let email = f.email_req("email");
    let password = f.str_req("password", 8, 256);
    let display_name = f.str_req_name("displayName", 1, 80);
    let captcha_id = f.str_opt("captchaId", 0, 64);
    let captcha_value = f.str_opt("captchaValue", 0, 64);
    f.finish()?;
    let (Some(org_name), Some(email), Some(password), Some(display_name)) =
        (org_name, email, password, display_name)
    else {
        return Err(ApiErr::internal());
    };
    Ok(CreateOrgBody {
        org_name,
        email,
        password,
        display_name,
        captcha_id,
        captcha_value,
    })
}

pub async fn create_org(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    // Dependency order of the legacy route: origin (403), content type (415), then the body (422).
    enforce_origin(&headers, &state.settings.web_origin)?;
    require_json_content_type(&headers)?;
    let CreateOrgBody {
        org_name,
        email,
        password,
        display_name,
        captcha_id,
        captcha_value,
    } = parse_create_org(&body)?;
    // Never passes a platform: registration stays challenged everywhere.
    captcha::verify_and_consume(
        &state.settings,
        &state.captcha,
        captcha_id.as_deref(),
        captcha_value.as_deref(),
        None,
    )
    .await?;
    if !password_meets_policy(&password) {
        return Err(ApiErr::new(422, PASSWORD_POLICY_MESSAGE));
    }
    let policy = Policy::from_settings(&state.settings);

    let outcome: Result<(Created, routing::Placement, String, String, String), StepErr> = async {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let slug = service::unique_slug(&mut tx, &org_name).await?;
        let org_id = dbx::new_uuid();
        let user_id = dbx::new_uuid();
        let (org_s, user_s) = (dbx::s(org_id), dbx::s(user_id));
        dbx::rescope_to_org(&mut tx, org_id).await?;

        let placed = match routing::place_org(&mut tx, &org_s, &state.settings.site_id, &state.settings.placement_candidate_list(), state.settings.site_capacity_max_age_seconds as f64).await? {
            Ok(p) => p,
            Err(exhausted) => {
                tracing::error!(reason = exhausted.reason, detail = %routing::no_capacity_message(exhausted.reason, exhausted.worst.as_ref()), "org_placement_no_capacity");
                crate::routing_workers::notify_ops_no_capacity(&state.settings, &state.http, &exhausted);
                return Err(ApiErr::new(503, "we can't create new organisations right now \u{2014} our team has been notified").into());
            }
        };

        dbx::savepoint(&mut tx, "org_insert").await?;
        let inserted = sqlx::query("INSERT INTO orgs (id, name, slug, created_by) VALUES ($1, $2, $3, $4)")
            .bind(org_id)
            .bind(&org_name)
            .bind(&slug)
            .bind(user_id)
            .execute(tx.conn())
            .await;
        match inserted {
            Ok(_) => dbx::release_savepoint(&mut tx, "org_insert").await?,
            Err(e) => {
                let constraint = dbx::unique_violation_constraint(&e);
                dbx::rollback_to_savepoint(&mut tx, "org_insert").await?;
                if constraint.as_deref() == Some("orgs_slug_key") {
                    return Err(ApiErr::conflict("organization name is unavailable; try another name").into());
                }
                return Err(ApiErr::from(e).into());
            }
        }

        let email_enc = state.cryptor.encrypt(&mut tx, &org_s, Some(&email)).await?;
        let email_bidx = state.cryptor.blind_index(&email);
        let dn_enc = state.cryptor.encrypt(&mut tx, &org_s, Some(&display_name)).await?;
        let identity = service::resolve_or_create_identity(&state, &mut tx, &email_bidx, &password, false, ApiErr::unauthorized("invalid credentials")).await?;
        let username = email.split('@').next().unwrap_or("").to_owned();
        sqlx::query(
            "INSERT INTO users (id, org_id, identity_id, email_enc, email_bidx, username, password_hash, display_name_enc, email_verified) \
             VALUES ($1, $2, $3::uuid, $4, $5, $6, $7, $8, $9)",
        )
        .bind(user_id)
        .bind(org_id)
        .bind(&identity.id)
        .bind(email_enc)
        .bind(email_bidx.to_vec())
        .bind(&username)
        .bind(&identity.password_hash)
        .bind(dn_enc)
        .bind(identity.existing_email_verified)
        .execute(tx.conn())
        .await?;
        let admin_role = service::role_id(&mut tx, "org_admin").await?;
        sqlx::query("INSERT INTO user_roles (user_id, role_id, org_id) VALUES ($1, $2, $3)").bind(user_id).bind(admin_role).bind(org_id).execute(tx.conn()).await?;
        // The founder is the Owner: assigned after the user and the admin grant exist (migration 0027 guards).
        sqlx::query("UPDATE orgs SET owner_user_id = $1 WHERE id = $2").bind(user_id).bind(org_id).execute(tx.conn()).await?;
        billing::create_trial(&mut tx, &org_s, &policy).await?;

        let dto = service::user_dto(&state, &mut tx, &user_s, false).await?.ok_or_else(|| ApiErr::internal_logged("create_org", "user vanished"))?;
        let event = build_event(
            "user.created",
            &org_s,
            vec![("userId", json!(user_s)), ("username", json!(dto.username)), ("displayName", json!(dto.display_name)), ("email", json!(dto.email))],
        );
        enqueue_event(&mut tx, TOPIC_AUTH, &user_s, &event).await?;
        write_audit(&mut tx, &org_s, Some(&user_s), "org.created", Some(&org_s), None).await?;
        if identity.is_new {
            account::create_email_verification_tx(&state, &mut tx, &user_s, &org_s, &email).await?;
        }
        let mfa_pending = if identity.is_new { None } else { mfa::pending_for_new_membership(&state, &mut tx, &identity.id, &user_s, &org_s, &dto.roles).await? };
        let created = match mfa_pending {
            Some(p) => Created::Mfa(p),
            None => {
                let (session, raw, _family) = service::build_session(&state, &mut tx, &user_s).await?;
                Created::Session(Box::new(session), raw)
            }
        };
        tx.commit().await.map_err(ApiErr::from)?;
        Ok((created, placed, slug, org_s, user_s))
    }
    .await;

    let (created, placed, slug, org_id, user_id) = match outcome {
        Ok(v) => v,
        Err(e) => return Err(e.resolve(&state).await),
    };
    // After the commit, and never delaying/failing a signup that already succeeded (legacy: out-of-band notification).
    crate::routing_workers::notify_capacity_alerts(&state.settings, &state.http, &placed.alerts);
    tracing::info!(org_id = %org_id, user_id = %user_id, slug = %slug, home_site = ?placed.site, placement_reason = placed.reason, "org_created");
    match created {
        Created::Mfa(pending) => Ok((StatusCode::CREATED, Json(pending)).into_response()),
        Created::Session(session, raw) => {
            let mut response = (StatusCode::CREATED, Json(&*session)).into_response();
            set_cookie(&mut response, &refresh_cookie_value(&state, &raw));
            Ok(response)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// The shared `CreateOrgRequest` contract, generated from the Python pydantic model
    /// (`services/auth-svc/tests/fixtures/create_org_contract.json`; `services/auth-svc/tests/test_create_org_contract.py`
    /// pins the Python side). `/services` is the read-only legacy mount `tools/dev/cargo.sh` provides; on a plain checkout the
    /// repo-relative path is used. Neither existing is a hard failure, never a silent skip.
    fn load_fixture() -> Value {
        let rel = "services/auth-svc/tests/fixtures/create_org_contract.json";
        let candidates = [
            std::path::PathBuf::from("/").join(rel),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../")
                .join(rel),
        ];
        for p in &candidates {
            if let Ok(text) = std::fs::read_to_string(p) {
                return serde_json::from_str(&text).expect("fixture is JSON");
            }
        }
        panic!("create_org_contract.json not found in {candidates:?}");
    }

    #[test]
    fn rust_validation_matches_the_python_contract_for_every_fixture_case() {
        let fixture = load_fixture();
        let cases = fixture["cases"].as_array().expect("cases");
        assert!(cases.len() >= 60, "fixture shrank: {}", cases.len());
        let mut mismatches = Vec::new();
        for case in cases {
            let name = case["name"].as_str().unwrap_or("?");
            let body = serde_json::to_vec(&case["body"]).expect("body");
            let expect = &case["expect"];
            match parse_create_org(&body) {
                Ok(parsed) => {
                    if expect["valid"] != Value::Bool(true) {
                        mismatches.push(format!(
                            "{name}: Rust accepted, Python rejected {}",
                            expect["fields"]
                        ));
                        continue;
                    }
                    for (key, got) in [
                        ("orgName", &parsed.org_name),
                        ("displayName", &parsed.display_name),
                        ("email", &parsed.email),
                    ] {
                        if expect[key].as_str() != Some(got.as_str()) {
                            mismatches.push(format!(
                                "{name}: {key} Rust {got:?} vs Python {}",
                                expect[key]
                            ));
                        }
                    }
                }
                Err(err) => {
                    assert_eq!(err.status, 422, "{name}");
                    if expect["valid"] == Value::Bool(true) {
                        mismatches.push(format!(
                            "{name}: Rust rejected ({}), Python accepted",
                            err.body("")["error"]["details"]["fields"]
                        ));
                        continue;
                    }
                    let got: Vec<(String, String)> = err.body("")["error"]["details"]["fields"]
                        .as_array()
                        .expect("fields")
                        .iter()
                        .map(|f| {
                            (
                                f["loc"]
                                    .as_array()
                                    .and_then(|l| l.last())
                                    .map(|v| v.to_string())
                                    .unwrap_or_default(),
                                f["type"].as_str().unwrap_or("").to_owned(),
                            )
                        })
                        .collect();
                    let want: Vec<(String, String)> = expect["fields"]
                        .as_array()
                        .expect("fields")
                        .iter()
                        .map(|f| {
                            (
                                f[0].as_array()
                                    .and_then(|l| l.last())
                                    .map(|v| v.to_string())
                                    .unwrap_or_default(),
                                f[1].as_str().unwrap_or("").to_owned(),
                            )
                        })
                        .collect();
                    if got != want {
                        mismatches.push(format!("{name}: Rust {got:?} vs Python {want:?}"));
                    }
                }
            }
        }
        assert!(
            mismatches.is_empty(),
            "Rust/Python create-org validation diverges:\n{}",
            mismatches.join("\n")
        );
    }

    #[test]
    fn a_non_json_content_type_is_415_with_a_machine_code() {
        use axum::http::{HeaderMap, HeaderValue};
        let with = |v: Option<&str>| {
            let mut h = HeaderMap::new();
            if let Some(v) = v {
                h.insert("content-type", HeaderValue::from_str(v).expect("header"));
            }
            require_json_content_type(&h)
        };
        for ok in [
            "application/json",
            "Application/JSON; charset=utf-8",
            "application/problem+json",
        ] {
            assert!(with(Some(ok)).is_ok(), "{ok}");
        }
        for bad in [
            None,
            Some("text/plain"),
            Some("application/x-www-form-urlencoded"),
            Some("multipart/form-data; boundary=x"),
            Some("application/jsonx"),
        ] {
            let err = with(bad).expect_err("refused");
            assert_eq!(
                (err.status, err.code().as_str()),
                (415, "UNSUPPORTED_MEDIA_TYPE"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn name_trimming_returns_the_trimmed_value() {
        let body = br#"{"orgName":"  Acme  ","email":"ada@acme.io","password":"Str0ng!Passw0rd#1","displayName":"\tAda \n"}"#;
        let parsed = parse_create_org(body).expect("valid");
        assert_eq!(
            (parsed.org_name.as_str(), parsed.display_name.as_str()),
            ("Acme", "Ada")
        );
    }
}
