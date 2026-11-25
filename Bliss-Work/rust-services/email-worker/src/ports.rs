//! The seams: every external dependency of the two consumers is a trait here, so the decision logic is testable
//! with in-memory fakes and the D-02-dependent database access is ONE replaceable implementation
//! ([`crate::pg_store::PgStore`]).
//!
//! Traits return boxed futures (not `async fn`) so they stay dyn-compatible: the consumers hold `Arc<dyn ...>`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use crate::attachments::Attachment;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

// ---- database repository (D-02 boundary) ---------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct StoreError(pub String);

/// Outcome of `EmailWorker._claim`. Three states, not a bool: "already sent" (skip, commit) and "could not tell
/// because the DB failed" (retry, do NOT commit) must never share a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    Claimed,
    Duplicate,
    Error,
}

/// One `mail_transport` row: `covered` is `None` for a row written before migration 0003 (treated as "assume
/// covered"), else the lowercased envelope addresses the provider send reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportRecord {
    pub transport: String,
    pub covered: Option<Vec<String>>,
}

/// The data access of `emaildb` (`email_consumed`, `mail_transport`). Ported query for query from the legacy
/// worker with NO tenant scope, NO RLS policy and NO schema change (owner decision D-02 is open). Single-shot
/// methods only: retry loops live in the callers, as in the legacy code.
pub trait EmailStore: Send + Sync {
    /// `EmailWorker._claim`: upsert-claim `(event_id, recipient_id)` with `owner='email_worker'`; a 'pending' or
    /// 'failed' row is re-claimed, a 'sent' row is a duplicate. Never errors: a DB failure is `Error`.
    fn worker_claim(&self, event_id: String, recipient_id: String) -> BoxFuture<'_, ClaimOutcome>;
    /// `EmailWorker._mark_sent` (one attempt): upsert the row to 'sent'.
    fn worker_mark_sent(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>>;
    /// `EmailWorker._record_notice_outcome`: count the attempt, remember the scrubbed error class, 'failed' once
    /// dead-lettered. `error` is already scrubbed and truncated by the caller.
    fn record_notice_outcome(
        &self,
        event_id: String,
        recipient_id: String,
        failed: bool,
        error: Option<String>,
    ) -> BoxFuture<'_, Result<(), StoreError>>;

    /// `RelayConsumer._claim`: insert a 'pending' relay row; `true` iff a fresh row was inserted. A DB error is
    /// logged by the implementation and reported as `false`, exactly like the legacy code.
    fn relay_claim(&self, event_id: String, recipient_id: String) -> BoxFuture<'_, bool>;
    /// `RelayConsumer._is_sent`: a 'sent' row exists. A DB error is `false`.
    fn is_sent(&self, event_id: String, recipient_id: String) -> BoxFuture<'_, bool>;
    /// `RelayConsumer._mark_sent` (one attempt): UPDATE to 'sent'.
    fn relay_mark_sent(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>>;
    /// `_release_claim`: delete this attempt's own 'pending' relay row.
    fn release_claim(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>>;
    /// `_touch_claim`: reset the reaper's abandonment clock on this attempt's 'pending' relay row.
    fn touch_claim(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>>;
    /// `_reap_once` step 1: 'pending' relay rows older than `window_seconds`.
    fn reap_candidates(
        &self,
        window_seconds: f64,
    ) -> BoxFuture<'_, Result<Vec<(String, String)>, StoreError>>;
    /// `_reap_once` step 2: delete those still 'pending' relay rows.
    fn reap_delete(&self, pairs: Vec<(String, String)>) -> BoxFuture<'_, Result<(), StoreError>>;

    /// `_read_transport` (one attempt).
    fn read_transport(
        &self,
        mail_id: String,
    ) -> BoxFuture<'_, Result<Option<TransportRecord>, StoreError>>;
    /// `_record_transport`: first decision wins (`ON CONFLICT DO NOTHING`).
    fn record_transport(
        &self,
        mail_id: String,
        transport: String,
        covered: Vec<String>,
    ) -> BoxFuture<'_, Result<(), StoreError>>;
}

/// Timestamp arithmetic delegated to PostgreSQL (the workspace deliberately has no date-time crate, D-C1).
/// `Ok(None)` means "not a parseable timestamp" (Python's `ValueError` branch); `Err` is a database failure.
pub trait TimeOps: Send + Sync {
    /// Seconds between `now()` and the ISO timestamp (positive = in the past). A string with no UTC offset is
    /// taken as UTC.
    fn age_seconds(&self, iso: String) -> BoxFuture<'_, Result<Option<f64>, StoreError>>;
    /// `_format_when`: `'12 November 2026 at 05:00 UTC'`.
    fn format_when(&self, iso: String) -> BoxFuture<'_, Result<Option<String>, StoreError>>;
    /// `_assignment_timestamp`: `'2026-11-12 05:00 UTC'`; `None` for a naive or malformed value.
    fn format_assigned_at(&self, iso: String) -> BoxFuture<'_, Result<Option<String>, StoreError>>;
}

// ---- SMTP -----------------------------------------------------------------------------------------------------

/// The keyword arguments of the legacy `Mailer.send`.
#[derive(Clone, Debug, Default)]
pub struct MailRequest {
    pub to: String,
    pub subject: String,
    pub text_body: String,
    pub html_body: String,
    pub from_name: String,
    pub from_address: String,
    pub reply_to: String,
    pub display_to: Vec<String>,
    pub display_cc: Vec<String>,
    /// `(filename, mime, data)`
    pub attachments: Vec<(String, String, Vec<u8>)>,
    pub list_unsubscribe: String,
}

/// A send that failed for good (`permanent`: the legacy `PermanentSMTPError`) or after its bounded retries.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct MailError {
    pub message: String,
    pub permanent: bool,
}

pub trait Mailer: Send + Sync {
    fn send(&self, request: MailRequest) -> BoxFuture<'_, Result<(), MailError>>;
}

// ---- other services -----------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityError {
    /// The auth-svc breaker is open (`CircuitOpenError`).
    CircuitOpen(String),
    Failed(String),
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CircuitOpen(m) | Self::Failed(m) => f.write_str(m),
        }
    }
}

/// auth-svc's internal API (the identity owner).
pub trait Identity: Send + Sync {
    /// `GET /internal/users/{id}`: `Ok(None)` on 404 / non-transient miss. `retry_transient` makes an exhausted
    /// transient failure an error instead of "no such user".
    fn lookup_user(
        &self,
        user_id: String,
        request_id: Option<String>,
        retry_transient: bool,
    ) -> BoxFuture<'_, Result<Option<Value>, IdentityError>>;
    /// `GET /internal/outbox-events/{id}`: `Ok(None)` is the permanent 404; `Err` is transient.
    fn fetch_outbox_event(&self, outbox_id: String)
    -> BoxFuture<'_, Result<Option<Value>, String>>;
}

#[derive(Clone, Debug, Default)]
pub struct ProviderSendRequest {
    pub org_id: String,
    pub author_id: String,
    pub mail_id: String,
    pub subject: String,
    pub text_body: String,
    pub html_body: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub attachments: Vec<(String, String, Vec<u8>)>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ProviderMailUnavailable {
    pub message: String,
    /// integrations-svc answered 409 (its claim for this mail is still 'sending').
    pub conflict: bool,
}

/// integrations-svc `POST /internal/mail/send`: a member's mail through their own connected mailbox.
pub trait ProviderMail: Send + Sync {
    /// `Ok(true)` sent, `Ok(false)` no mailbox / refused / breaker open (relay instead).
    fn send(
        &self,
        request: ProviderSendRequest,
    ) -> BoxFuture<'_, Result<bool, ProviderMailUnavailable>>;
}

/// messaging-svc attachment bytes.
pub trait AttachmentSource: Send + Sync {
    /// The bytes, or `None` when they cannot be had (never an error: the mail still goes out).
    fn fetch(
        &self,
        org_id: String,
        mail_id: String,
        attachment: Attachment,
        budget_bytes: i64,
    ) -> BoxFuture<'_, Option<Vec<u8>>>;
}

/// Redis presence (`presence:u:<id>` sorted set owned by ws-gateway).
pub trait Presence: Send + Sync {
    /// Fails OPEN: an error is reported as `true` (online), so no email is sent when it cannot be told.
    fn is_online(&self, user_id: String) -> BoxFuture<'_, bool>;
}

/// The dead-letter topic.
pub trait DlqSink: Send + Sync {
    fn publish(&self, key: String, value: Vec<u8>) -> BoxFuture<'_, Result<(), String>>;
}
