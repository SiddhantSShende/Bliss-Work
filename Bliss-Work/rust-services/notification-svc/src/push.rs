//! Mobile push through Firebase Cloud Messaging (HTTP v1), ported from `internal/push/*.go`.
//!
//! * [`build`] maps a notification kind to what the phone shows (channel ids must match the mobile app).
//! * [`Sender`] is the FCM boundary (a trait so the dispatcher is testable); [`Fcm`] is the real client: the
//!   service-account key signs an RS256 JWT (ring), Google's token endpoint turns it into an OAuth access
//!   token (cached, refreshed a minute early) and that token authorises each send. reqwest is the HTTP client.
//! * [`spawn_dispatcher`] runs 4 workers over a 2048-slot queue. Delivery is best-effort: a full queue drops
//!   the push (logged), a transient failure is retried once after 1 s, a token FCM reports unregistered is
//!   deleted, the token itself is never logged.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::access::Access;
use crate::repo::{RepoError, Repository};

pub const CHANNEL_MESSAGES: &str = "messages";
pub const CHANNEL_TASKS: &str = "tasks-v2";
pub const CHANNEL_MEETINGS: &str = "meetings";
pub const CHANNEL_GENERAL: &str = "general-v2";

const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const DEFAULT_FCM_BASE: &str = "https://fcm.googleapis.com";
/// Go `url.PathEscape`: everything but unreserved characters is escaped.
const PATH_SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
const QUEUE_SIZE: usize = 2048;
const WORKERS: usize = 4;

/// The part of a freshly created notification a push needs.
#[derive(Clone, Debug, Default)]
pub struct PushNotification {
    pub id: String,
    pub recipient_id: String,
    pub org_id: String,
    pub kind: String,
    pub text: String,
    pub task_id: String,
    pub channel_id: String,
    pub conversation_id: String,
    pub message_id: String,
    pub call_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub channel_name: String,
    pub preview: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub title: String,
    pub body: String,
    pub channel_id: String,
    pub tag: String,
    pub data: Vec<(String, String)>,
}

impl Message {
    /// The FCM HTTP v1 message body: a `notification` block (not data-only) so Android shows it while the
    /// app is dead, priority HIGH to wake the device out of Doze.
    pub fn wire(&self, token: &str) -> Value {
        let data: Map<String, Value> = self
            .data
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        json!({
            "token": token,
            "notification": {"title": self.title, "body": self.body},
            "data": Value::Object(data),
            "android": {
                "priority": "HIGH",
                "ttl": "86400s",
                "notification": {
                    "channel_id": self.channel_id,
                    "tag": self.tag,
                    "sound": "default",
                    "notification_priority": "PRIORITY_HIGH",
                }
            }
        })
    }
}

pub fn build(n: &PushNotification) -> Message {
    let (mut title, mut channel, mut body) =
        ("BlissWork".to_owned(), CHANNEL_GENERAL, n.text.clone());
    match n.kind.as_str() {
        "DM_MESSAGE" => {
            title = "New message".to_owned();
            channel = CHANNEL_MESSAGES;
            if !n.sender_name.is_empty() && !n.preview.is_empty() {
                title = n.sender_name.clone();
                body = n.preview.clone();
            }
        }
        "CHANNEL_MESSAGE" => {
            title = "New channel message".to_owned();
            channel = CHANNEL_MESSAGES;
            if !n.channel_name.is_empty() {
                title = format!("#{}", n.channel_name);
            }
            if !n.sender_name.is_empty() && !n.preview.is_empty() {
                body = format!("{}: {}", n.sender_name, n.preview);
            }
        }
        "TASK_ASSIGNED" => {
            title = "New task assigned".to_owned();
            channel = CHANNEL_TASKS;
        }
        "TASK_ACKNOWLEDGED" | "TASK_COMPLETED" | "TASK_IGNORED" | "TASK_LEFT"
        | "TASK_WITHDRAWN" => {
            title = "Task update".to_owned();
            channel = CHANNEL_TASKS;
        }
        "MEETING_INVITATION" => {
            title = "Meeting invitation".to_owned();
            channel = CHANNEL_MEETINGS;
        }
        "MEETING_SCHEDULED" => {
            title = "Meeting scheduled".to_owned();
            channel = CHANNEL_MEETINGS;
        }
        "CHANNEL_RENAMED" => {
            title = "Channel name updated".to_owned();
            channel = CHANNEL_GENERAL;
        }
        "CHANNEL_ADDED" | "CHANNEL_CREATED" => {
            title = "Channels".to_owned();
            channel = CHANNEL_GENERAL;
        }
        _ => {}
    }
    // `push` (not `message`/`task`) so the app's foreground handler does not show it twice.
    let mut data: Vec<(String, String)> = vec![
        ("type".to_owned(), "push".to_owned()),
        ("kind".to_owned(), n.kind.clone()),
        ("notificationId".to_owned(), n.id.clone()),
    ];
    for (key, value) in [
        ("orgId", &n.org_id),
        ("taskId", &n.task_id),
        ("channelId", &n.channel_id),
        ("conversationId", &n.conversation_id),
        ("messageId", &n.message_id),
        ("callId", &n.call_id),
        ("senderId", &n.sender_id),
        ("senderName", &n.sender_name),
        ("channelName", &n.channel_name),
    ] {
        let v = value.trim();
        if !v.is_empty() {
            data.push((key.to_owned(), v.to_owned()));
        }
    }
    Message {
        title,
        body,
        channel_id: channel.to_owned(),
        tag: n.id.clone(),
        data,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PushError {
    /// FCM says this registration token will never work again: delete it, do not retry.
    #[error("fcm: token unregistered")]
    Unregistered,
    /// 5xx, 429, a network error or a rejected access token: worth one retry.
    #[error("fcm: transient failure: {0}")]
    Transient(String),
    #[error("{0}")]
    Other(String),
}

/// What the dispatcher needs from FCM.
pub trait Sender: Send + Sync + 'static {
    fn send(
        &self,
        token: &str,
        message: &Message,
    ) -> impl Future<Output = Result<(), PushError>> + Send;
}

/// What the dispatcher needs from the device store.
pub trait Tokens: Send + Sync + 'static {
    fn tokens_for(
        &self,
        user_id: &str,
    ) -> impl Future<Output = Result<Vec<String>, RepoError>> + Send;
    fn delete_token(&self, token: &str) -> impl Future<Output = Result<(), RepoError>> + Send;
}

/// The device store as the dispatcher sees it: cross-org system scope (legacy reads `user_id` only).
pub struct DeviceTokens {
    pub repo: Repository,
}

impl Tokens for DeviceTokens {
    async fn tokens_for(&self, user_id: &str) -> Result<Vec<String>, RepoError> {
        let user = Uuid::parse_str(user_id).map_err(|e| RepoError::invalid_input(e.to_string()))?;
        let mut tx = Access::System.begin(self.repo.db()).await?;
        let tokens = self.repo.tokens_for(&mut tx, user).await?;
        tx.commit().await?;
        Ok(tokens)
    }

    async fn delete_token(&self, token: &str) -> Result<(), RepoError> {
        let mut tx = Access::System.begin(self.repo.db()).await?;
        self.repo.delete_token(&mut tx, token).await?;
        tx.commit().await?;
        Ok(())
    }
}

// ---- the FCM client -----------------------------------------------------------------------------

struct ServiceAccount {
    project_id: String,
    client_email: String,
    token_uri: String,
}

struct AccessToken {
    value: String,
    expires: Instant,
}

pub struct Fcm {
    account: ServiceAccount,
    key: RsaKeyPair,
    http: reqwest::Client,
    fcm_base: String,
    token: Mutex<Option<AccessToken>>,
}

fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_owned();
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// PKCS#8 PEM -> DER (any block label, like Go's `pem.Decode`).
fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let mut lines = pem.lines().map(str::trim);
    lines.find(|l| l.starts_with("-----BEGIN "))?;
    let mut body = String::new();
    let mut closed = false;
    for line in lines {
        if line.starts_with("-----END ") {
            closed = true;
            break;
        }
        body.push_str(line);
    }
    if !closed {
        return None;
    }
    STANDARD.decode(body.as_bytes()).ok()
}

impl Fcm {
    /// `ParseServiceAccount`: raw JSON, or base64 of it (a multi-line blob is awkward in an env var).
    pub fn parse_service_account(raw: &[u8]) -> Result<Self, String> {
        let text = String::from_utf8_lossy(raw);
        let text = text.trim();
        let json_text = if text.starts_with('{') || text.is_empty() {
            text.to_owned()
        } else {
            let decoded = STANDARD
                .decode(text.as_bytes())
                .map_err(|e| format!("fcm service account is neither JSON nor base64 JSON: {e}"))?;
            String::from_utf8_lossy(&decoded).into_owned()
        };
        let value: Value = serde_json::from_str(&json_text)
            .map_err(|e| format!("parse fcm service account: {e}"))?;
        let field = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let (project_id, client_email, private_key) = (
            field("project_id"),
            field("client_email"),
            field("private_key"),
        );
        if project_id.is_empty() || client_email.is_empty() || private_key.is_empty() {
            return Err(
                "fcm service account is missing project_id, client_email or private_key".to_owned(),
            );
        }
        let mut token_uri = field("token_uri");
        if token_uri.is_empty() {
            token_uri = DEFAULT_TOKEN_URI.to_owned();
        }
        let der = pem_to_der(&private_key)
            .ok_or_else(|| "fcm service account private_key is not PEM".to_owned())?;
        let key = RsaKeyPair::from_pkcs8(&der)
            .map_err(|e| format!("parse fcm private key (PKCS#8 RSA required): {e}"))?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("fcm http client: {e}"))?;
        Ok(Self {
            account: ServiceAccount {
                project_id,
                client_email,
                token_uri,
            },
            key,
            http,
            fcm_base: DEFAULT_FCM_BASE.to_owned(),
            token: Mutex::new(None),
        })
    }

    pub fn project_id(&self) -> &str {
        &self.account.project_id
    }

    fn signed_jwt(&self, iat: u64) -> Result<String, PushError> {
        let header = json!({"alg": "RS256", "typ": "JWT"}).to_string();
        let claims = json!({
            "iss": self.account.client_email,
            "scope": FCM_SCOPE,
            "aud": self.account.token_uri,
            "iat": iat,
            "exp": iat + 3600,
        })
        .to_string();
        let signing = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header),
            URL_SAFE_NO_PAD.encode(claims)
        );
        let mut signature = vec![0u8; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signing.as_bytes(),
                &mut signature,
            )
            .map_err(|_| PushError::Other("sign fcm jwt failed".to_owned()))?;
        Ok(format!("{signing}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }

    async fn access_token(&self) -> Result<String, PushError> {
        let mut cached = self.token.lock().await;
        if let Some(t) = cached.as_ref()
            && Instant::now() + Duration::from_secs(60) < t.expires
        {
            return Ok(t.value.clone());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let assertion = self.signed_jwt(now)?;
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer")
            .append_pair("assertion", &assertion)
            .finish();
        let response = self
            .http
            .post(&self.account.token_uri)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await
            .map_err(|e| PushError::Transient(format!("oauth: {e}")))?;
        let status = response.status().as_u16();
        let body = response
            .bytes()
            .await
            .map(|b| b.to_vec())
            .unwrap_or_default();
        let body = &body[..body.len().min(1 << 20)];
        if status != 200 {
            let message = format!(
                "oauth token endpoint returned {status}: {}",
                truncate(&String::from_utf8_lossy(body), 300)
            );
            return Err(if status >= 500 || status == 429 {
                PushError::Transient(message)
            } else {
                PushError::Other(message)
            });
        }
        let parsed: Value = serde_json::from_slice(body)
            .map_err(|e| PushError::Other(format!("oauth token response unreadable: {e}")))?;
        let value = parsed
            .get("access_token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if value.is_empty() {
            return Err(PushError::Other(
                "oauth token response unreadable: no access_token".to_owned(),
            ));
        }
        let expires_in = parsed
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        *cached = Some(AccessToken {
            value: value.clone(),
            expires: Instant::now() + Duration::from_secs(expires_in),
        });
        Ok(value)
    }
}

/// An FCM error body that means the token is dead. INVALID_ARGUMENT is deliberately NOT included: it is also
/// what a malformed payload produces, and treating our own bug as "token dead" would delete every
/// registration.
pub fn is_unregistered(status: u16, body: &[u8]) -> bool {
    let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let error = parsed.get("error");
    let details = error
        .and_then(|e| e.get("details"))
        .and_then(Value::as_array);
    if details.is_some_and(|ds| {
        ds.iter().any(|d| {
            matches!(
                d.get("errorCode").and_then(Value::as_str),
                Some("UNREGISTERED" | "SENDER_ID_MISMATCH")
            )
        })
    }) {
        return true;
    }
    status == 404
        || error.and_then(|e| e.get("status")).and_then(Value::as_str) == Some("NOT_FOUND")
}

impl Sender for Fcm {
    async fn send(&self, token: &str, message: &Message) -> Result<(), PushError> {
        let access = self.access_token().await?;
        let payload = json!({"message": message.wire(token)}).to_string();
        let endpoint = format!(
            "{}/v1/projects/{}/messages:send",
            self.fcm_base,
            percent_encoding::utf8_percent_encode(&self.account.project_id, PATH_SEGMENT)
        );
        let response = self
            .http
            .post(endpoint)
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {access}"))
            .body(payload)
            .send()
            .await
            .map_err(|e| PushError::Transient(e.to_string()))?;
        let status = response.status().as_u16();
        let body = response
            .bytes()
            .await
            .map(|b| b.to_vec())
            .unwrap_or_default();
        let body = &body[..body.len().min(1 << 20)];
        if status == 200 {
            return Ok(());
        }
        if status == 401 {
            // The cached OAuth token was rejected (revoked / clock skew): drop it so the retry mints a new one.
            *self.token.lock().await = None;
            return Err(PushError::Transient(
                "fcm rejected the access token".to_owned(),
            ));
        }
        if is_unregistered(status, body) {
            return Err(PushError::Unregistered);
        }
        let message = format!(
            "fcm returned {status}: {}",
            truncate(&String::from_utf8_lossy(body), 300)
        );
        Err(if status >= 500 || status == 429 {
            PushError::Transient(message)
        } else {
            PushError::Other(message)
        })
    }
}

// ---- the dispatcher -----------------------------------------------------------------------------

/// The consumer's handle on the dispatcher. `notify` never blocks.
#[derive(Clone)]
pub struct PushHandle {
    tx: mpsc::Sender<PushNotification>,
}

impl PushHandle {
    pub fn notify(&self, notifications: Vec<PushNotification>) {
        for n in notifications {
            if let Err(error) = self.tx.try_send(n) {
                let n = match error {
                    mpsc::error::TrySendError::Full(n) | mpsc::error::TrySendError::Closed(n) => n,
                };
                tracing::warn!(notification_id = %n.id, recipient_id = %n.recipient_id, "push queue full; dropping push");
            }
        }
    }
}

/// Start the workers. They stop when `shutdown` flips (the queue is not drained, as in the legacy).
pub fn spawn_dispatcher<S: Sender, T: Tokens>(
    sender: S,
    tokens: T,
    retry_delay: Duration,
    shutdown: watch::Receiver<bool>,
) -> (PushHandle, Vec<JoinHandle<()>>) {
    let (tx, rx) = mpsc::channel(QUEUE_SIZE);
    let rx = Arc::new(Mutex::new(rx));
    let sender = Arc::new(sender);
    let tokens = Arc::new(tokens);
    let handles = (0..WORKERS)
        .map(|_| {
            let (rx, sender, tokens, mut shutdown) = (
                Arc::clone(&rx),
                Arc::clone(&sender),
                Arc::clone(&tokens),
                shutdown.clone(),
            );
            tokio::spawn(async move {
                loop {
                    let next = tokio::select! {
                        _ = shutdown.changed() => return,
                        n = async { rx.lock().await.recv().await } => n,
                    };
                    match next {
                        Some(n) => {
                            deliver(&*sender, &*tokens, &n, retry_delay, &mut shutdown).await
                        }
                        None => return,
                    }
                }
            })
        })
        .collect();
    (PushHandle { tx }, handles)
}

async fn deliver<S: Sender, T: Tokens>(
    sender: &S,
    tokens: &T,
    n: &PushNotification,
    retry_delay: Duration,
    shutdown: &mut watch::Receiver<bool>,
) {
    let found =
        tokio::time::timeout(Duration::from_secs(5), tokens.tokens_for(&n.recipient_id)).await;
    let list = match found {
        Ok(Ok(list)) => list,
        Ok(Err(error)) => {
            tracing::error!(error = %error, notification_id = %n.id, "push: token lookup failed");
            return;
        }
        Err(_) => {
            tracing::error!(notification_id = %n.id, "push: token lookup timed out");
            return;
        }
    };
    if list.is_empty() {
        return; // recipient has no registered phone
    }
    let message = build(n);
    for token in &list {
        send_one(sender, tokens, n, token, &message, retry_delay, shutdown).await;
    }
}

/// Send to one token, retrying a transient failure once, deleting a token FCM reports dead. The token is
/// never logged: it is a credential for pushing to that phone.
async fn send_one<S: Sender, T: Tokens>(
    sender: &S,
    tokens: &T,
    n: &PushNotification,
    token: &str,
    message: &Message,
    retry_delay: Duration,
    shutdown: &mut watch::Receiver<bool>,
) {
    let mut result = Ok(());
    for attempt in 0..2 {
        result = match tokio::time::timeout(Duration::from_secs(15), sender.send(token, message))
            .await
        {
            Ok(r) => r,
            Err(_) => Err(PushError::Transient("send timed out".to_owned())),
        };
        if !matches!(result, Err(PushError::Transient(_))) || attempt == 1 {
            break;
        }
        tokio::select! {
            _ = shutdown.changed() => return,
            () = tokio::time::sleep(retry_delay) => {}
        }
    }
    match result {
        Ok(()) => {
            tracing::info!(notification_id = %n.id, recipient_id = %n.recipient_id, kind = %n.kind, "push sent")
        }
        Err(PushError::Unregistered) => match tokens.delete_token(token).await {
            Ok(()) => {
                tracing::info!(recipient_id = %n.recipient_id, "push: removed unregistered device token")
            }
            Err(error) => tracing::error!(error = %error, "push: removing dead token failed"),
        },
        Err(error) => {
            tracing::error!(error = %error, notification_id = %n.id, recipient_id = %n.recipient_id, "push send failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    fn n(kind: &str) -> PushNotification {
        PushNotification {
            id: "n1".into(),
            recipient_id: "r".into(),
            org_id: "o".into(),
            kind: kind.into(),
            text: "t".into(),
            ..Default::default()
        }
    }

    #[test]
    fn chat_kinds_read_like_a_chat_app() {
        let mut dm = n("DM_MESSAGE");
        dm.sender_name = "Ann".into();
        dm.preview = "hi".into();
        let m = build(&dm);
        assert_eq!(
            (m.title.as_str(), m.body.as_str(), m.channel_id.as_str()),
            ("Ann", "hi", CHANNEL_MESSAGES)
        );
        let mut ch = n("CHANNEL_MESSAGE");
        ch.channel_name = "ops".into();
        ch.sender_name = "Bo".into();
        ch.preview = "yo".into();
        let m = build(&ch);
        assert_eq!((m.title.as_str(), m.body.as_str()), ("#ops", "Bo: yo"));
        assert_eq!(build(&n("TASK_LEFT")).channel_id, CHANNEL_TASKS);
        assert_eq!(build(&n("MEETING_STARTED")).title, "BlissWork");
        assert_eq!(build(&n("CHANNEL_RENAMED")).title, "Channel name updated");
    }

    #[test]
    fn data_carries_only_non_blank_ids_and_tags_the_notification() {
        let mut x = n("TASK_ASSIGNED");
        x.task_id = " t1 ".into();
        x.call_id = "  ".into();
        let m = build(&x);
        assert_eq!(m.tag, "n1");
        let keys: Vec<&str> = m.data.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["type", "kind", "notificationId", "orgId", "taskId"]);
        assert!(m.data.contains(&("taskId".to_owned(), "t1".to_owned())));
        let wire = m.wire("tok");
        assert_eq!(wire["android"]["priority"], "HIGH");
        assert_eq!(wire["android"]["notification"]["channel_id"], CHANNEL_TASKS);
        assert_eq!(wire["token"], "tok");
    }

    #[test]
    fn only_unregistered_signals_mark_a_token_dead() {
        assert!(is_unregistered(404, b""));
        assert!(is_unregistered(
            400,
            br#"{"error":{"details":[{"errorCode":"UNREGISTERED"}]}}"#
        ));
        assert!(is_unregistered(
            400,
            br#"{"error":{"details":[{"errorCode":"SENDER_ID_MISMATCH"}]}}"#
        ));
        assert!(is_unregistered(400, br#"{"error":{"status":"NOT_FOUND"}}"#));
        assert!(!is_unregistered(
            400,
            br#"{"error":{"status":"INVALID_ARGUMENT"}}"#
        ));
        assert!(!is_unregistered(500, b"oops"));
    }

    #[test]
    fn a_service_account_must_be_complete_and_pem() {
        assert!(Fcm::parse_service_account(br#"{"project_id":"p"}"#).is_err());
        assert!(
            Fcm::parse_service_account(
                br#"{"project_id":"p","client_email":"e","private_key":"nope"}"#
            )
            .is_err()
        );
        assert!(Fcm::parse_service_account(b"!!!not base64!!!").is_err());
        assert_eq!(
            pem_to_der("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----").unwrap(),
            vec![0, 0, 0]
        );
    }

    struct Recorder {
        outcomes: StdMutex<Vec<Result<(), PushError>>>,
        sent: StdMutex<u32>,
    }
    impl Sender for Recorder {
        async fn send(&self, _token: &str, _m: &Message) -> Result<(), PushError> {
            *self.sent.lock().unwrap() += 1;
            self.outcomes.lock().unwrap().remove(0)
        }
    }
    struct Store {
        deleted: StdMutex<Vec<String>>,
    }
    impl Tokens for Store {
        async fn tokens_for(&self, _u: &str) -> Result<Vec<String>, RepoError> {
            Ok(vec!["tok".to_owned()])
        }
        async fn delete_token(&self, token: &str) -> Result<(), RepoError> {
            self.deleted.lock().unwrap().push(token.to_owned());
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_transient_failure_is_retried_once_and_a_dead_token_is_deleted() {
        let (_tx, mut shutdown) = watch::channel(false);
        let sender = Recorder {
            outcomes: StdMutex::new(vec![Err(PushError::Transient("x".into())), Ok(())]),
            sent: StdMutex::new(0),
        };
        let store = Store {
            deleted: StdMutex::new(vec![]),
        };
        deliver(
            &sender,
            &store,
            &n("TASK_ASSIGNED"),
            Duration::ZERO,
            &mut shutdown,
        )
        .await;
        assert_eq!(*sender.sent.lock().unwrap(), 2);
        let sender = Recorder {
            outcomes: StdMutex::new(vec![Err(PushError::Unregistered)]),
            sent: StdMutex::new(0),
        };
        deliver(
            &sender,
            &store,
            &n("TASK_ASSIGNED"),
            Duration::ZERO,
            &mut shutdown,
        )
        .await;
        assert_eq!(*store.deleted.lock().unwrap(), ["tok"]);
        let sender = Recorder {
            outcomes: StdMutex::new(vec![
                Err(PushError::Transient("a".into())),
                Err(PushError::Transient("b".into())),
            ]),
            sent: StdMutex::new(0),
        };
        deliver(
            &sender,
            &store,
            &n("TASK_ASSIGNED"),
            Duration::ZERO,
            &mut shutdown,
        )
        .await;
        assert_eq!(*sender.sent.lock().unwrap(), 2, "one retry only");
    }
}
