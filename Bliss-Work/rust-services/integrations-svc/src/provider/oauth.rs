//! Shared OAuth2 authorization-code flow (PKCE) for Gmail and Microsoft Graph, ported from
//! `app/providers/oauth.py` and `oauth_tokens.py`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Method;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::http::{
    Endpoints, HttpFailure, ProviderError, ProviderHttp, Timeout, json_body, raise_for_status,
};

#[derive(Clone, Debug)]
pub struct OAuthConfig {
    pub name: String,
    pub authorize_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: String,
    pub scopes: Vec<String>,
    pub client_id: String,
    pub client_secret: String,
    pub extra_authorize: Vec<(String, String)>,
    pub identity_field: String,
    pub identity_name_field: String,
    pub identity_handle_fields: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub account_id: String,
    pub label: String,
    pub handles: Vec<(String, String)>,
}

pub struct ConfigCreds<'a> {
    pub client_id: &'a str,
    pub client_secret: &'a str,
    pub tenant: Option<&'a str>,
}

/// Build the OAuth config for a provider from resolved app credentials. Pure: no settings
/// lookup and no I/O. `None` when credentials are missing/empty or the provider is not OAuth.
pub fn config_for(
    provider: &str,
    creds: Option<&ConfigCreds<'_>>,
    endpoints: &Endpoints,
) -> Option<OAuthConfig> {
    let creds = creds.filter(|c| !c.client_id.is_empty() && !c.client_secret.is_empty())?;
    match provider {
        "gmail" => Some(OAuthConfig {
            name: "gmail".into(),
            authorize_endpoint: endpoints.google_authorize.clone(),
            token_endpoint: endpoints.google_token.clone(),
            userinfo_endpoint: endpoints.google_userinfo.clone(),
            scopes: [
                "openid",
                "email",
                "https://www.googleapis.com/auth/gmail.send",
                "https://www.googleapis.com/auth/gmail.readonly",
            ]
            .map(String::from)
            .to_vec(),
            client_id: creds.client_id.to_owned(),
            client_secret: creds.client_secret.to_owned(),
            extra_authorize: vec![
                ("access_type".into(), "offline".into()),
                ("prompt".into(), "consent".into()),
            ],
            identity_field: "email".into(),
            identity_name_field: "email".into(),
            identity_handle_fields: vec![("email".into(), "email".into())],
        }),
        "teams" => {
            // `creds.tenant or "common"`
            let tenant = creds.tenant.filter(|t| !t.is_empty()).unwrap_or("common");
            let base = endpoints.ms_login_base.trim_end_matches('/');
            Some(OAuthConfig {
                name: "teams".into(),
                authorize_endpoint: format!("{base}/{tenant}/oauth2/v2.0/authorize"),
                token_endpoint: format!("{base}/{tenant}/oauth2/v2.0/token"),
                userinfo_endpoint: endpoints.ms_userinfo.clone(),
                scopes: [
                    "openid",
                    "email",
                    "offline_access",
                    "User.Read",
                    "Chat.ReadWrite",
                ]
                .map(String::from)
                .to_vec(),
                client_id: creds.client_id.to_owned(),
                client_secret: creds.client_secret.to_owned(),
                extra_authorize: Vec::new(),
                identity_field: "mail".into(),
                identity_name_field: "userPrincipalName".into(),
                identity_handle_fields: vec![
                    ("account".into(), "id".into()),
                    ("email".into(), "mail".into()),
                    ("email".into(), "userPrincipalName".into()),
                ],
            })
        }
        _ => None,
    }
}

// ── PKCE and browser session ────────────────────────────────────────────────────────────────

/// `secrets.token_urlsafe(bytes)`. A failing system RNG is an error, never a predictable value.
pub fn random_token(bytes: usize) -> Result<String, getrandom::Error> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer)?;
    Ok(URL_SAFE_NO_PAD.encode(buffer))
}

pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// `(verifier, challenge)`: verifier is 64 random bytes, base64url without padding.
pub fn new_pkce() -> Result<(String, String), getrandom::Error> {
    let verifier = random_token(64)?;
    let challenge = pkce_challenge(&verifier);
    Ok((verifier, challenge))
}

pub fn hex_sha256(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn browser_session_cookie_name(state: &str) -> String {
    format!("bw_oauth_{}", &hex_sha256(state)[..32])
}

pub fn browser_session_hash(value: &str) -> String {
    hex_sha256(value)
}

/// `secrets.compare_digest` over the stored hash and the hash of the presented cookie.
pub fn browser_session_matches(expected_hash: Option<&str>, value: Option<&str>) -> bool {
    match (expected_hash, value) {
        (Some(expected), Some(value)) if !expected.is_empty() && !value.is_empty() => {
            constant_time_eq(expected.as_bytes(), browser_session_hash(value).as_bytes())
        }
        _ => false,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Python's `urllib.parse.quote_plus`: unreserved = ASCII alphanumerics and `_.-~`; space is `+`.
pub fn quote_plus(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Python's `urllib.parse.quote(value, safe="")`.
pub fn quote(value: &str) -> String {
    quote_plus(value).replace('+', "%20")
}

pub fn redirect_uri_for(public_base_url: &str, provider: &str) -> String {
    format!(
        "{}/ext/{provider}/oauth/callback",
        public_base_url.trim_end_matches('/')
    )
}

pub fn authorize_url(
    cfg: &OAuthConfig,
    state: &str,
    challenge: &str,
    redirect_uri: &str,
) -> String {
    let scope = cfg.scopes.join(" ");
    let mut params: Vec<(&str, &str)> = vec![
        ("client_id", &cfg.client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", &scope),
        ("state", state),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
    ];
    for (key, value) in &cfg.extra_authorize {
        params.push((key, value));
    }
    let query = params
        .iter()
        .map(|(k, v)| format!("{}={}", quote_plus(k), quote_plus(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{query}", cfg.authorize_endpoint)
}

// ── token operations ────────────────────────────────────────────────────────────────────────

/// Classify a non-200 token-endpoint response (`_raise_for_token_status`).
///
/// 5xx and 429 mean the endpoint is throttling or unhealthy, not rejecting this specific
/// grant: they stay a plain HTTP-status failure (retryable, and treated as transient by the
/// refresh worker). Everything else is a real verdict and becomes an `Oauth` error.
pub fn token_status_error(status: u16, body: &[u8]) -> ProviderError {
    if status >= 500 || status == 429 {
        return ProviderError::Http(HttpFailure::Status(status));
    }
    let text = String::from_utf8_lossy(body);
    let message = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => {
            let pick = |key: &str| {
                map.get(key).filter(|v| !is_falsy(v)).map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
            };
            pick("error_description")
                .or_else(|| pick("error"))
                .unwrap_or_else(|| text.to_string())
        }
        _ => text.to_string(),
    };
    ProviderError::Oauth(format!("{status}: {message}"))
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

async fn token_request(
    http: &ProviderHttp,
    cfg: &OAuthConfig,
    form: &[(&str, &str)],
) -> Result<Value, ProviderError> {
    let builder = http
        .request(Timeout::Short, Method::POST, &cfg.token_endpoint)
        .header("Accept", "application/json")
        .form(form);
    let (status, _, body) = http.send(builder).await?;
    if status == 200 {
        return json_body(&body);
    }
    Err(token_status_error(status, &body))
}

/// Swap an authorization code for tokens. `idempotent = false`: authorization codes are
/// single-use, so only a failure that PROVES nothing was sent is retried.
pub async fn exchange_code(
    http: &ProviderHttp,
    cfg: &OAuthConfig,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<Value, ProviderError> {
    http.retry(&http.breakers.oauth, false, || async {
        token_request(
            http,
            cfg,
            &[
                ("client_id", &cfg.client_id),
                ("client_secret", &cfg.client_secret),
                ("code", code),
                ("redirect_uri", redirect_uri),
                ("grant_type", "authorization_code"),
                ("code_verifier", verifier),
            ],
        )
        .await
    })
    .await
}

/// Exchange a refresh token. Microsoft rotates it on every use, so this is not idempotent.
pub async fn refresh_access_token(
    http: &ProviderHttp,
    cfg: &OAuthConfig,
    refresh_token: &str,
) -> Result<Value, ProviderError> {
    let scope = cfg.scopes.join(" ");
    http.retry(&http.breakers.oauth, false, || async {
        token_request(
            http,
            cfg,
            &[
                ("client_id", &cfg.client_id),
                ("client_secret", &cfg.client_secret),
                ("refresh_token", refresh_token),
                ("grant_type", "refresh_token"),
                // Microsoft wants scope on refresh; Google ignores it.
                ("scope", &scope),
            ],
        )
        .await
    })
    .await
}

/// Revoke a Google OAuth grant (not retried, not behind a breaker - as in the legacy).
pub async fn revoke_google_token(http: &ProviderHttp, token: &str) -> Result<(), ProviderError> {
    let builder = http
        .request(Timeout::Short, Method::POST, &http.endpoints.google_revoke)
        .form(&[("token", token)]);
    let (status, _, _) = http.send(builder).await?;
    raise_for_status(status)
}

/// Resolve the connected account's identity from the userinfo/Graph endpoint.
pub async fn fetch_identity(
    http: &ProviderHttp,
    cfg: &OAuthConfig,
    access_token: &str,
) -> Result<Identity, ProviderError> {
    let info = http
        .retry(&http.breakers.oauth, true, || async {
            let builder = http
                .request(Timeout::Short, Method::GET, &cfg.userinfo_endpoint)
                .header("Authorization", format!("Bearer {access_token}"));
            let (status, _, body) = http.send(builder).await?;
            raise_for_status(status)?;
            json_body(&body)
        })
        .await?;
    identity_from_info(cfg, &info)
}

/// `str(value)` for a JSON value the legacy would stringify (`info.get(field)`).
fn py_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

pub fn identity_from_info(cfg: &OAuthConfig, info: &Value) -> Result<Identity, ProviderError> {
    let Value::Object(map) = info else {
        return Err(ProviderError::Decode(
            "identity response is not a JSON object".into(),
        ));
    };
    let truthy_field = |name: &str| map.get(name).filter(|v| !is_falsy(v));
    let account_id = truthy_field(&cfg.identity_field)
        .or_else(|| truthy_field(&cfg.identity_name_field))
        .map(py_text)
        .unwrap_or_default();
    let label = truthy_field(&cfg.identity_name_field)
        .map(py_text)
        .filter(|s| !s.is_empty())
        .or_else(|| (!account_id.is_empty()).then(|| account_id.clone()))
        .unwrap_or_else(|| cfg.name.clone());

    // Order-preserving, case-insensitive dedupe: Graph returns the same string in `mail` and
    // `userPrincipalName`, and two rows would fight over one unique index.
    let mut handles: Vec<(String, String)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (kind, field) in &cfg.identity_handle_fields {
        let value = map
            .get(field)
            .filter(|v| !is_falsy(v))
            .map(py_text)
            .unwrap_or_default();
        let value = value.trim().to_owned();
        if !value.is_empty() && !seen.contains(&value.to_lowercase()) {
            seen.push(value.to_lowercase());
            handles.push((kind.clone(), value));
        }
    }
    Ok(Identity {
        account_id,
        label,
        handles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn creds() -> ConfigCreds<'static> {
        ConfigCreds {
            client_id: "cid",
            client_secret: "sec",
            tenant: None,
        }
    }

    #[test]
    fn pkce_challenge_is_the_rfc7636_s256_of_the_verifier() {
        // RFC 7636 appendix B.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let (verifier, challenge) = new_pkce().unwrap();
        assert_eq!(verifier.len(), 86);
        assert_eq!(pkce_challenge(&verifier), challenge);
    }

    #[test]
    fn browser_session_binding_is_exact_and_empty_never_matches() {
        let hash = browser_session_hash("cookie-value");
        assert!(browser_session_matches(Some(&hash), Some("cookie-value")));
        assert!(!browser_session_matches(Some(&hash), Some("other")));
        assert!(!browser_session_matches(Some(&hash), None));
        assert!(!browser_session_matches(Some(""), Some("")));
        assert!(!browser_session_matches(None, Some("cookie-value")));
        assert_eq!(
            browser_session_cookie_name("s").len(),
            "bw_oauth_".len() + 32
        );
    }

    #[test]
    fn authorize_url_matches_the_legacy_parameter_order_and_encoding() {
        let endpoints = Endpoints::default();
        let cfg = config_for("gmail", Some(&creds()), &endpoints).unwrap();
        let url = authorize_url(
            &cfg,
            "ST",
            "CH",
            "https://app.example/ext/gmail/oauth/callback",
        );
        assert_eq!(
            url,
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=cid\
             &redirect_uri=https%3A%2F%2Fapp.example%2Fext%2Fgmail%2Foauth%2Fcallback\
             &response_type=code\
             &scope=openid+email+https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fgmail.send\
             +https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fgmail.readonly\
             &state=ST&code_challenge=CH&code_challenge_method=S256\
             &access_type=offline&prompt=consent"
        );
    }

    #[test]
    fn teams_uses_the_tenant_and_common_by_default() {
        let endpoints = Endpoints::default();
        let cfg = config_for("teams", Some(&creds()), &endpoints).unwrap();
        assert!(
            cfg.authorize_endpoint
                .contains("/common/oauth2/v2.0/authorize")
        );
        let tenant = ConfigCreds {
            tenant: Some("contoso"),
            ..creds()
        };
        let cfg = config_for("teams", Some(&tenant), &endpoints).unwrap();
        assert_eq!(
            cfg.token_endpoint,
            "https://login.microsoftonline.com/contoso/oauth2/v2.0/token"
        );
        assert!(config_for("slack", Some(&creds()), &endpoints).is_none());
        let empty = ConfigCreds {
            client_secret: "",
            ..creds()
        };
        assert!(config_for("gmail", Some(&empty), &endpoints).is_none());
        assert!(config_for("gmail", None, &endpoints).is_none());
    }

    #[test]
    fn quoting_matches_python_urllib() {
        assert_eq!(quote_plus("a b/c~d*e"), "a+b%2Fc~d%2Ae");
        assert_eq!(quote("a b"), "a%20b");
        assert_eq!(quote("é"), "%C3%A9");
        assert_eq!(quote("x&y=z"), "x%26y%3Dz");
    }

    #[test]
    fn token_status_classification_keeps_throttling_transient() {
        assert!(matches!(
            token_status_error(503, b"{}"),
            ProviderError::Http(HttpFailure::Status(503))
        ));
        assert!(matches!(
            token_status_error(429, b"{}"),
            ProviderError::Http(HttpFailure::Status(429))
        ));
        let invalid = token_status_error(
            400,
            br#"{"error":"invalid_grant","error_description":"Bad Request"}"#,
        );
        assert_eq!(invalid, ProviderError::Oauth("400: Bad Request".into()));
        let only_error = token_status_error(400, br#"{"error":"invalid_grant"}"#);
        assert_eq!(
            only_error,
            ProviderError::Oauth("400: invalid_grant".into())
        );
        let plain = token_status_error(401, b"nope");
        assert_eq!(plain, ProviderError::Oauth("401: nope".into()));
        let list = token_status_error(400, b"[1]");
        assert_eq!(list, ProviderError::Oauth("400: [1]".into()));
    }

    #[test]
    fn identity_dedupes_handles_and_falls_back_like_the_legacy() {
        let endpoints = Endpoints::default();
        let cfg = config_for("teams", Some(&creds()), &endpoints).unwrap();
        let info = json!({"id": "oid-1", "mail": "A@x.io", "userPrincipalName": "a@x.io"});
        let identity = identity_from_info(&cfg, &info).unwrap();
        assert_eq!(identity.account_id, "A@x.io");
        assert_eq!(identity.label, "a@x.io");
        assert_eq!(
            identity.handles,
            vec![
                ("account".to_owned(), "oid-1".to_owned()),
                ("email".to_owned(), "A@x.io".to_owned())
            ]
        );
        // `mail` absent: the UPN is both account id and label.
        let info = json!({"id": "oid-1", "mail": null, "userPrincipalName": "u@x.io"});
        let identity = identity_from_info(&cfg, &info).unwrap();
        assert_eq!(
            (identity.account_id.as_str(), identity.label.as_str()),
            ("u@x.io", "u@x.io")
        );
        // nothing at all: label falls back to the provider name, account id is empty.
        let identity = identity_from_info(&cfg, &json!({})).unwrap();
        assert_eq!(
            (identity.account_id.as_str(), identity.label.as_str()),
            ("", "teams")
        );
        assert!(identity_from_info(&cfg, &json!([1])).is_err());
    }
}
