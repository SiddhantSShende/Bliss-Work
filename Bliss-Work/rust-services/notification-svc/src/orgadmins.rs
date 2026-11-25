//! "The current active org_admin ids of an org", resolved from auth-svc's internal endpoint
//! (`GET {AUTH_INTERNAL_BASE}/internal/v1/orgs/{orgId}/admins`, header `X-Internal-Token`), ported from
//! `internal/orgadmins/client.go`. auth-svc is the single owner of membership data, so this is a lookup,
//! never a local projection.
//!
//! Every failure (network, non-200, unparseable body) is an `Err`, never an empty list: the consumer treats
//! it as TRANSIENT (batch not committed, redelivered). Zero admins is not an error. With no
//! `AUTH_INTERNAL_TOKEN` configured the lookup is [`OrgAdmins::Disabled`] and answers "no admins"
//! (the legacy nil lookup).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use serde_json::Value;

pub enum OrgAdmins {
    Disabled,
    Http(HttpOrgAdmins),
}

pub struct HttpOrgAdmins {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl HttpOrgAdmins {
    pub fn new(base: &str, token: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| format!("org admins http client: {e}"))?;
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            http,
        })
    }

    async fn admin_user_ids(&self, org_id: &str) -> Result<Vec<String>, String> {
        let url = format!("{}/internal/v1/orgs/{org_id}/admins", self.base);
        let response = self
            .http
            .get(url)
            .header("X-Internal-Token", &self.token)
            .send()
            .await
            .map_err(|e| format!("orgadmins: request org {org_id} admins: {e}"))?;
        let status = response.status().as_u16();
        let body = response
            .bytes()
            .await
            .map_err(|e| format!("orgadmins: read org {org_id} admins response: {e}"))?;
        if status != 200 {
            let shown = String::from_utf8_lossy(&body[..body.len().min(2048)]).into_owned();
            return Err(format!(
                "orgadmins: org {org_id} admins lookup: status {status}: {shown}"
            ));
        }
        parse_admins(&body)
            .map_err(|e| format!("orgadmins: decode org {org_id} admins response: {e}"))
    }
}

/// `{"adminUserIds": [...]}`; a missing or null list is empty.
pub fn parse_admins(body: &[u8]) -> Result<Vec<String>, String> {
    let value: Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let object = match value {
        Value::Object(o) => o,
        Value::Null => return Ok(Vec::new()),
        _ => return Err("not an object".to_owned()),
    };
    match object.get("adminUserIds") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|i| match i {
                Value::String(s) => Ok(s.clone()),
                Value::Null => Ok(String::new()),
                _ => Err("adminUserIds element is not a string".to_owned()),
            })
            .collect(),
        Some(_) => Err("adminUserIds is not an array".to_owned()),
    }
}

impl OrgAdmins {
    pub fn from_config(base: &str, token: &str) -> Result<Self, String> {
        if token.is_empty() {
            Ok(Self::Disabled)
        } else {
            Ok(Self::Http(HttpOrgAdmins::new(base, token)?))
        }
    }

    pub async fn admin_user_ids(&self, org_id: &str) -> Result<Vec<String>, String> {
        match self {
            Self::Disabled => Ok(Vec::new()),
            Self::Http(client) => client.admin_user_ids(org_id).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_admins_body_parses_and_garbage_is_an_error() {
        assert_eq!(
            parse_admins(br#"{"adminUserIds":["a","b"]}"#).unwrap(),
            ["a", "b"]
        );
        assert!(parse_admins(br#"{"adminUserIds":[]}"#).unwrap().is_empty());
        assert!(parse_admins(b"{}").unwrap().is_empty());
        assert!(parse_admins(b"nope").is_err());
        assert!(parse_admins(br#"{"adminUserIds":[1]}"#).is_err());
    }

    #[tokio::test]
    async fn a_disabled_lookup_means_no_admins() {
        assert!(
            OrgAdmins::from_config("http://x", "")
                .unwrap()
                .admin_user_ids("o")
                .await
                .unwrap()
                .is_empty()
        );
    }
}
