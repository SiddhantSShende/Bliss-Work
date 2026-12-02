//! Flow helpers shared by the auth / RBAC modules (built on the HTTP surface, like a real client).

use serde_json::{Value, json};

use crate::common::{Account, Env, PASSWORD, Resp};

/// The (unverified) payload of a JWT.
pub fn claims(token: &str) -> Value {
    use base64::Engine as _;
    let payload = token.split('.').nth(1).expect("a JWT has three segments");
    serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap(),
    )
    .unwrap()
}

fn account_from(r: &Resp, email: &str) -> Account {
    let body = r.json();
    Account {
        access: body["accessToken"]
            .as_str()
            .unwrap_or_else(|| panic!("no accessToken in {body}"))
            .to_owned(),
        refresh: r.refresh_cookie().expect("refresh cookie"),
        user_id: body["user"]["id"].as_str().unwrap().to_owned(),
        org_id: body["user"]["orgId"].as_str().unwrap().to_owned(),
        email: email.to_owned(),
    }
}

impl Env {
    /// Invite `email` into the caller's org through the real endpoint, read the invite token the way the mail worker would (from the
    /// outbox event), and accept it: returns the new member's session.
    pub async fn invite_and_accept(
        &self,
        admin_token: &str,
        email: &str,
        role: &str,
        username: &str,
    ) -> Account {
        let r = self
            .post(
                "/auth/invites",
                Some(admin_token),
                json!({"email": email, "role": role}),
            )
            .await;
        assert_eq!(r.status, 201, "invite failed: {}", r.text());
        let url = self
            .scalar_str(&format!(
                "SELECT payload->>'inviteUrl' FROM outbox WHERE payload->>'type' = 'invite.created' AND payload->>'email' = '{email}' ORDER BY created_at DESC LIMIT 1"
            ))
            .await
            .expect("invite.created event in the outbox");
        let token = url.split("token=").nth(1).unwrap().to_owned();
        let r = self
            .post(
                "/auth/invites/accept",
                None,
                json!({"token": token, "password": PASSWORD, "displayName": "Member", "username": username}),
            )
            .await;
        assert!(
            r.status == 201 || r.status == 200,
            "accept failed: {} {}",
            r.status,
            r.text()
        );
        account_from(&r, email)
    }

    pub async fn refresh_with(&self, raw: &str) -> Resp {
        self.post("/auth/refresh", None, json!({"token": raw}))
            .await
    }

    pub async fn login_account(&self, email: &str) -> Account {
        let r = self.login(email, PASSWORD).await;
        assert_eq!(r.status, 200, "login failed: {}", r.text());
        account_from(&r, email)
    }
}
