//! In-memory fakes for every port, and the behavioural tests of both consumers built on them.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use bliss_config::Env;
use serde_json::{Value, json};

use crate::attachments::Attachment;
use crate::config::Settings;
use crate::health::Heartbeats;
use crate::ports::*;
use crate::relay::RelayConsumer;
use crate::stop::{Stop, StopTrigger, channel};
use crate::worker::EmailWorker;

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub state: String,
    pub owner: String,
    pub attempts: i32,
    pub last_error: Option<String>,
}

#[derive(Default)]
pub struct FakeStore {
    pub rows: Mutex<HashMap<(String, String), Row>>,
    pub transport: Mutex<HashMap<String, TransportRecord>>,
    pub fail_claims: Mutex<bool>,
}

impl FakeStore {
    pub fn row(&self, e: &str, r: &str) -> Option<Row> {
        self.rows
            .lock()
            .ok()?
            .get(&(e.to_owned(), r.to_owned()))
            .cloned()
    }
}

impl EmailStore for FakeStore {
    fn worker_claim(&self, e: String, r: String) -> BoxFuture<'_, ClaimOutcome> {
        Box::pin(async move {
            if self.fail_claims.lock().map(|g| *g).unwrap_or(false) {
                return ClaimOutcome::Error;
            }
            let Ok(mut rows) = self.rows.lock() else {
                return ClaimOutcome::Error;
            };
            match rows.get_mut(&(e.clone(), r.clone())) {
                Some(row) if row.state == "sent" => ClaimOutcome::Duplicate,
                Some(row) => {
                    row.state = "pending".into();
                    ClaimOutcome::Claimed
                }
                None => {
                    rows.insert(
                        (e, r),
                        Row {
                            state: "pending".into(),
                            owner: "email_worker".into(),
                            ..Row::default()
                        },
                    );
                    ClaimOutcome::Claimed
                }
            }
        })
    }
    fn worker_mark_sent(&self, e: String, r: String) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            if let Ok(mut rows) = self.rows.lock() {
                rows.entry((e, r))
                    .or_insert_with(|| Row {
                        owner: "relay".into(),
                        ..Row::default()
                    })
                    .state = "sent".into();
            }
            Ok(())
        })
    }
    fn record_notice_outcome(
        &self,
        e: String,
        r: String,
        failed: bool,
        error: Option<String>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            if let Ok(mut rows) = self.rows.lock() {
                let row = rows.entry((e, r)).or_insert_with(|| Row {
                    owner: "email_worker".into(),
                    ..Row::default()
                });
                if row.state != "sent" {
                    row.attempts += 1;
                    row.last_error = error;
                    if failed {
                        row.state = "failed".into();
                    }
                }
            }
            Ok(())
        })
    }
    fn relay_claim(&self, e: String, r: String) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let Ok(mut rows) = self.rows.lock() else {
                return false;
            };
            if rows.contains_key(&(e.clone(), r.clone())) {
                return false;
            }
            rows.insert(
                (e, r),
                Row {
                    state: "pending".into(),
                    owner: "relay".into(),
                    ..Row::default()
                },
            );
            true
        })
    }
    fn is_sent(&self, e: String, r: String) -> BoxFuture<'_, bool> {
        Box::pin(async move { self.row(&e, &r).is_some_and(|row| row.state == "sent") })
    }
    fn relay_mark_sent(&self, e: String, r: String) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            if let Ok(mut rows) = self.rows.lock()
                && let Some(row) = rows.get_mut(&(e, r))
            {
                row.state = "sent".into();
            }
            Ok(())
        })
    }
    fn release_claim(&self, e: String, r: String) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            if let Ok(mut rows) = self.rows.lock() {
                let k = (e, r);
                if rows
                    .get(&k)
                    .is_some_and(|row| row.state == "pending" && row.owner == "relay")
                {
                    rows.remove(&k);
                }
            }
            Ok(())
        })
    }
    fn touch_claim(&self, _e: String, _r: String) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async { Ok(()) })
    }
    fn reap_candidates(&self, _w: f64) -> BoxFuture<'_, Result<Vec<(String, String)>, StoreError>> {
        Box::pin(async move {
            Ok(self
                .rows
                .lock()
                .map(|rows| {
                    rows.iter()
                        .filter(|(_, v)| v.state == "pending" && v.owner == "relay")
                        .map(|(k, _)| k.clone())
                        .collect()
                })
                .unwrap_or_default())
        })
    }
    fn reap_delete(&self, pairs: Vec<(String, String)>) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            if let Ok(mut rows) = self.rows.lock() {
                for p in pairs {
                    rows.remove(&p);
                }
            }
            Ok(())
        })
    }
    fn read_transport(
        &self,
        m: String,
    ) -> BoxFuture<'_, Result<Option<TransportRecord>, StoreError>> {
        Box::pin(async move { Ok(self.transport.lock().ok().and_then(|t| t.get(&m).cloned())) })
    }
    fn record_transport(
        &self,
        m: String,
        t: String,
        c: Vec<String>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            if let Ok(mut map) = self.transport.lock() {
                map.entry(m).or_insert(TransportRecord {
                    transport: t,
                    covered: Some(c),
                });
            }
            Ok(())
        })
    }
}

pub struct FakeTime {
    pub age: Mutex<Option<f64>>,
}

impl TimeOps for FakeTime {
    fn age_seconds(&self, _i: String) -> BoxFuture<'_, Result<Option<f64>, StoreError>> {
        Box::pin(async move { Ok(self.age.lock().map(|g| *g).unwrap_or(None)) })
    }
    fn format_when(&self, iso: String) -> BoxFuture<'_, Result<Option<String>, StoreError>> {
        Box::pin(async move { Ok(Some(format!("WHEN({iso})"))) })
    }
    fn format_assigned_at(&self, iso: String) -> BoxFuture<'_, Result<Option<String>, StoreError>> {
        Box::pin(async move { Ok(Some(format!("AT({iso})"))) })
    }
}

#[derive(Default)]
pub struct FakeMailer {
    pub sent: Mutex<Vec<MailRequest>>,
    pub fail: Mutex<Option<MailError>>,
}

impl Mailer for FakeMailer {
    fn send(&self, request: MailRequest) -> BoxFuture<'_, Result<(), MailError>> {
        Box::pin(async move {
            if let Some(e) = self.fail.lock().ok().and_then(|g| g.clone()) {
                return Err(e);
            }
            if let Ok(mut s) = self.sent.lock() {
                s.push(request);
            }
            Ok(())
        })
    }
}

#[derive(Default)]
pub struct FakeIdentity {
    pub users: Mutex<HashMap<String, Value>>,
    pub outbox: Mutex<Option<Result<Option<Value>, String>>>,
    pub circuit_open: Mutex<bool>,
}

impl Identity for FakeIdentity {
    fn lookup_user(
        &self,
        user_id: String,
        _r: Option<String>,
        _t: bool,
    ) -> BoxFuture<'_, Result<Option<Value>, IdentityError>> {
        Box::pin(async move {
            if self.circuit_open.lock().map(|g| *g).unwrap_or(false) {
                return Err(IdentityError::CircuitOpen("auth-svc circuit open".into()));
            }
            Ok(self
                .users
                .lock()
                .ok()
                .and_then(|u| u.get(&user_id).cloned()))
        })
    }
    fn fetch_outbox_event(&self, _o: String) -> BoxFuture<'_, Result<Option<Value>, String>> {
        Box::pin(async move {
            self.outbox
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or(Ok(None))
        })
    }
}

pub struct FakeProvider {
    pub result: Mutex<Result<bool, ProviderMailUnavailable>>,
    pub calls: AtomicUsize,
}

impl ProviderMail for FakeProvider {
    fn send(
        &self,
        _r: ProviderSendRequest,
    ) -> BoxFuture<'_, Result<bool, ProviderMailUnavailable>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result.lock().map(|g| g.clone()).unwrap_or(Ok(false))
        })
    }
}

pub struct FakeAttachments;

impl AttachmentSource for FakeAttachments {
    fn fetch(
        &self,
        _o: String,
        _m: String,
        a: Attachment,
        _b: i64,
    ) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            Some(vec![
                7u8;
                usize::try_from(a.size_bytes.unwrap_or(1)).unwrap_or(1)
            ])
        })
    }
}

pub struct FakePresence {
    pub online: Mutex<bool>,
    pub calls: AtomicUsize,
}

impl Presence for FakePresence {
    fn is_online(&self, _u: String) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.online.lock().map(|g| *g).unwrap_or(true)
        })
    }
}

#[derive(Default)]
pub struct FakeDlq {
    pub published: Mutex<Vec<(String, Vec<u8>)>>,
}

impl DlqSink for FakeDlq {
    fn publish(&self, key: String, value: Vec<u8>) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut p) = self.published.lock() {
                p.push((key, value));
            }
            Ok(())
        })
    }
}

pub struct Rig {
    pub store: Arc<FakeStore>,
    pub time: Arc<FakeTime>,
    pub mailer: Arc<FakeMailer>,
    pub identity: Arc<FakeIdentity>,
    pub provider: Arc<FakeProvider>,
    pub presence: Arc<FakePresence>,
    pub dlq: Arc<FakeDlq>,
    pub worker: EmailWorker,
    pub relay: RelayConsumer,
    pub trigger: StopTrigger,
    pub stop: Stop,
}

pub const ORG: &str = "11111111-1111-1111-1111-111111111111";
pub const USER: &str = "22222222-2222-2222-2222-222222222222";
pub const SENDER: &str = "33333333-3333-3333-3333-333333333333";
pub const EVENT: &str = "44444444-4444-4444-4444-444444444444";
pub const MAIL: &str = "55555555-5555-5555-5555-555555555555";

pub fn rig() -> Rig {
    let settings = Arc::new(
        Settings::from_env(&Env::from_pairs(Vec::<(String, String)>::new()))
            .unwrap_or_else(|_| unreachable!()),
    );
    let store = Arc::new(FakeStore::default());
    let time = Arc::new(FakeTime {
        age: Mutex::new(None),
    });
    let mailer = Arc::new(FakeMailer::default());
    let identity = Arc::new(FakeIdentity::default());
    let provider = Arc::new(FakeProvider {
        result: Mutex::new(Ok(false)),
        calls: AtomicUsize::new(0),
    });
    let presence = Arc::new(FakePresence {
        online: Mutex::new(false),
        calls: AtomicUsize::new(0),
    });
    let dlq = Arc::new(FakeDlq::default());
    let (trigger, stop) = channel();
    let hb =
        Heartbeats::in_dir(std::env::temp_dir().join(format!("ew-testkit-{}", std::process::id())));
    let worker = EmailWorker::new(
        settings.clone(),
        store.clone(),
        time.clone(),
        mailer.clone(),
        identity.clone(),
        dlq.clone(),
        hb.clone(),
    );
    let relay = RelayConsumer::new(
        settings,
        store.clone(),
        time.clone(),
        mailer.clone(),
        identity.clone(),
        provider.clone(),
        Arc::new(FakeAttachments),
        presence.clone(),
        dlq.clone(),
        hb,
        stop.clone(),
    );
    Rig {
        store,
        time,
        mailer,
        identity,
        provider,
        presence,
        dlq,
        worker,
        relay,
        trigger,
        stop,
    }
}

impl Rig {
    pub fn sent(&self) -> Vec<MailRequest> {
        self.mailer
            .sent
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
    pub fn dlq_count(&self) -> usize {
        self.dlq.published.lock().map(|g| g.len()).unwrap_or(0)
    }
    pub fn add_user(&self, id: &str, v: Value) {
        if let Ok(mut u) = self.identity.users.lock() {
            u.insert(id.to_owned(), v);
        }
    }
}

fn bytes(v: Value) -> Vec<u8> {
    v.to_string().into_bytes()
}

fn good_user(org: &str) -> Value {
    json!({"email": "ann@example.com", "orgId": org, "emailVerified": true, "status": "active", "username": "ann"})
}

// =============================== EmailWorker ===============================

#[tokio::test]
async fn password_reset_is_sent_once_and_a_redelivery_is_a_duplicate() {
    let r = rig();
    let ev = bytes(
        json!({"type": "password.reset.requested", "eventId": EVENT, "userId": USER, "email": "a@b.test",
        "resetUrl": "https://app/reset?t=1", "expiresAt": "soon"}),
    );
    assert!(r.worker.handle_message(&ev).await);
    assert!(r.worker.handle_message(&ev).await);
    let sent = r.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].subject, "Reset your BlissWork password");
    assert_eq!(sent[0].reply_to, "support@blissworknetwork.com");
    assert!(sent[0].text_body.contains("https://app/reset?t=1"));
    assert_eq!(
        r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
        Some("sent")
    );
}

#[tokio::test]
async fn a_claim_error_is_not_a_duplicate_and_sends_nothing() {
    let r = rig();
    if let Ok(mut g) = r.store.fail_claims.lock() {
        *g = true;
    }
    let ev = bytes(
        json!({"type": "email.verification.requested", "eventId": EVENT, "userId": USER, "email": "a@b.test", "verifyUrl": "u"}),
    );
    assert!(!r.worker.handle_message(&ev).await);
    assert!(r.sent().is_empty());
}

#[tokio::test]
async fn unhandled_types_bad_json_and_missing_ids_are_skipped_and_committed() {
    let r = rig();
    assert!(r.worker.handle_message(b"not json").await);
    assert!(r.worker.handle_message(b"[1,2]").await);
    assert!(
        r.worker
            .handle_message(&bytes(json!({"type": "user.created", "eventId": EVENT})))
            .await
    );
    assert!(
        r.worker
            .handle_message(&bytes(json!({"type": "invite.created"})))
            .await
    );
    assert!(r.sent().is_empty());
}

#[tokio::test]
async fn invalid_or_missing_addresses_are_settled_not_retried() {
    let r = rig();
    for over in [json!({"email": "nope"}), json!({"email": null})] {
        let mut ev = json!({"type": "invite.created", "eventId": EVENT, "inviteId": USER, "inviteUrl": "https://x", "orgName": "Acme"});
        if let (Some(o), Some(a)) = (ev.as_object_mut(), over.as_object()) {
            o.extend(a.clone());
        }
        assert!(r.worker.handle_message(&bytes(ev)).await);
        assert_eq!(
            r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
            Some("sent")
        );
        if let Ok(mut rows) = r.store.rows.lock() {
            rows.clear();
        }
    }
    assert!(r.sent().is_empty());
    assert_eq!(r.dlq_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn transient_failures_retry_then_dead_letter_with_status_and_no_address_in_the_row() {
    let r = rig();
    if let Ok(mut f) = r.mailer.fail.lock() {
        *f = Some(MailError {
            message: "smtp down for owner@example.com".into(),
            permanent: false,
        });
    }
    let ev = bytes(
        json!({"type": "org.delete_requested", "eventId": EVENT, "ownerUserId": USER, "ownerEmail": "owner@example.com",
        "orgName": "Acme", "purgeAfter": "2026-12-12T05:00:00Z"}),
    );
    let results = [
        r.worker.handle_message(&ev).await,
        r.worker.handle_message(&ev).await,
        r.worker.handle_message(&ev).await,
    ];
    assert_eq!(results, [false, false, true]);
    assert_eq!(r.dlq_count(), 1);
    let row = r.store.row(EVENT, USER).unwrap_or_default();
    assert_eq!((row.state.as_str(), row.attempts), ("failed", 3));
    assert!(
        !row.last_error
            .unwrap_or_default()
            .contains("owner@example.com")
    );
    let published = r
        .dlq
        .published
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    // INTENTIONAL SECURITY DEVIATION FROM LEGACY (owner-approved 2026-11-25): neither the event's address fields nor the
    // address inside the raw SMTP failure text ride the DLQ. The legacy worker copied both.
    let envelope = String::from_utf8_lossy(&published[0].1).into_owned();
    assert!(
        !envelope.contains("owner@example.com"),
        "the owner address never rides the DLQ: {envelope}"
    );
    let parsed: Value = serde_json::from_slice(&published[0].1).unwrap_or(Value::Null);
    assert_eq!(parsed["event"]["eventId"], EVENT, "correlation id survives");
    assert_eq!(parsed["source"], "invite");
    assert_eq!(parsed["schema"], 2);
    assert!(
        parsed["reason"]
            .as_str()
            .is_some_and(|r| r.starts_with("smtp down for ")),
        "reason keeps its meaning"
    );
}

/// Captures formatted tracing output so a test can assert nothing personal was logged.
#[derive(Clone, Default)]
struct LogSink(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut g) = self.0.lock() {
            g.extend_from_slice(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogSink {
    type Writer = LogSink;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test(start_paused = true)]
async fn no_personal_address_reaches_the_logs_on_the_failure_to_dlq_path() {
    let sink = LogSink::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(sink.clone())
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let r = rig();
    if let Ok(mut f) = r.mailer.fail.lock() {
        *f = Some(MailError {
            message: "smtp down for owner@example.com".into(),
            permanent: false,
        });
    }
    let ev = bytes(
        json!({"type": "org.delete_requested", "eventId": EVENT, "ownerUserId": USER, "ownerEmail": "owner@example.com",
        "orgName": "Acme", "purgeAfter": "2026-12-12T05:00:00Z"}),
    );
    for _ in 0..3 {
        r.worker.handle_message(&ev).await;
    }
    assert_eq!(
        r.dlq_count(),
        1,
        "the path under test (failure -> DLQ) actually ran"
    );
    let logs =
        String::from_utf8_lossy(&sink.0.lock().map(|g| g.clone()).unwrap_or_default()).into_owned();
    assert!(
        logs.contains("invite_routed_to_dlq") || logs.contains("invite_email_failed"),
        "logs were captured: {logs}"
    );
    assert!(
        !logs.contains("owner@example.com"),
        "address leaked into logs: {logs}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_permanent_smtp_rejection_dead_letters_at_once() {
    let r = rig();
    if let Ok(mut f) = r.mailer.fail.lock() {
        *f = Some(MailError {
            message: "permanent SMTP response (550)".into(),
            permanent: true,
        });
    }
    let ev = bytes(
        json!({"type": "email.verification.requested", "eventId": EVENT, "userId": USER, "email": "a@b.test", "verifyUrl": "u"}),
    );
    assert!(r.worker.handle_message(&ev).await);
    assert_eq!(r.dlq_count(), 1);
}

#[tokio::test]
async fn an_outbox_event_is_fetched_and_a_gone_one_is_settled() {
    let r = rig();
    let slim = json!({"type": "password.reset.requested", "eventId": EVENT, "userId": USER, "outboxId": MAIL});
    if let Ok(mut o) = r.identity.outbox.lock() {
        *o = Some(Ok(None));
    }
    assert!(r.worker.handle_message(&bytes(slim.clone())).await);
    assert!(r.sent().is_empty());
    assert_eq!(
        r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
        Some("sent")
    );

    let r = rig();
    if let Ok(mut o) = r.identity.outbox.lock() {
        *o = Some(Ok(Some(
            json!({"type": "password.reset.requested", "eventId": EVENT, "userId": USER,
            "email": "a@b.test", "resetUrl": "https://real/secret", "expiresAt": "x"}),
        )));
    }
    assert!(r.worker.handle_message(&bytes(slim)).await);
    assert_eq!(r.sent().len(), 1);

    let r = rig();
    if let Ok(mut o) = r.identity.outbox.lock() {
        *o = Some(Err("HTTP status 503".into()));
    }
    let slim = bytes(
        json!({"type": "password.reset.requested", "eventId": EVENT, "userId": USER, "outboxId": MAIL}),
    );
    assert!(
        !r.worker.handle_message(&slim).await,
        "a transient fetch failure is retried"
    );
}

#[tokio::test]
async fn support_request_falls_back_and_drops_an_invalid_reply_to() {
    let r = rig();
    let ev = bytes(
        json!({"type": "support.requested", "eventId": EVENT, "userId": USER, "message": "help", "replyTo": "bad"}),
    );
    assert!(r.worker.handle_message(&ev).await);
    let sent = r.sent();
    assert_eq!(sent[0].to, crate::worker::SUPPORT_REQUEST_RECIPIENT);
    assert_eq!(sent[0].reply_to, "");
}

#[tokio::test]
async fn billing_notice_is_keyed_on_the_recipient_and_formats_dates() {
    let r = rig();
    let ev = bytes(
        json!({"type": "billing.notice", "eventId": EVENT, "recipientUserId": USER, "recipientEmail": "o@x.com",
        "kind": "RENEWAL_REMINDER", "orgName": "Acme", "periodEnd": "2026-12-01T00:00:00Z"}),
    );
    assert!(r.worker.handle_message(&ev).await);
    let sent = r.sent();
    assert_eq!(sent[0].subject, "Your BlissWork subscription renews soon");
    assert!(sent[0].text_body.contains("WHEN(2026-12-01T00:00:00Z)"));
    assert_eq!(
        r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
        Some("sent")
    );
}

// =============================== RelayConsumer ===============================

fn task_event(org: &str) -> Value {
    json!({"type": "task.assigned", "eventId": EVENT, "orgId": org, "assigneeId": USER, "senderId": SENDER,
        "title": "Ship it", "description": "<b>now</b>", "occurredAt": "2026-11-12T05:00:00Z"})
}

#[tokio::test]
async fn task_assignment_ignores_presence_and_replies_to_a_verified_allocator() {
    let r = rig();
    if let Ok(mut g) = r.presence.online.lock() {
        *g = true;
    }
    r.add_user(USER, good_user(ORG));
    r.add_user(SENDER, json!({"email": "boss@example.com", "orgId": ORG, "emailVerified": true, "username": "boss"}));
    assert!(r.relay.handle(&bytes(task_event(ORG))).await);
    assert_eq!(r.presence.calls.load(Ordering::SeqCst), 0);
    let sent = r.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].subject,
        "BlissWork: boss assigned you a task \u{2014} Ship it"
    );
    assert_eq!(sent[0].reply_to, "boss@example.com");
    assert!(sent[0].html_body.contains("&lt;b&gt;now&lt;/b&gt;"));
    assert!(
        sent[0]
            .text_body
            .contains("Assigned: AT(2026-11-12T05:00:00Z)")
    );
    assert!(
        sent[0]
            .list_unsubscribe
            .ends_with("/app/settings/notifications")
    );
    assert_eq!(
        r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
        Some("sent")
    );
}

#[tokio::test]
async fn recipients_from_another_org_unverified_or_suspended_are_skipped_but_settled() {
    for user in [
        good_user("99999999-9999-9999-9999-999999999999"),
        json!({"email": "a@b.co", "orgId": ORG, "emailVerified": false}),
        json!({"email": "a@b.co", "orgId": ORG, "emailVerified": true, "status": "suspended"}),
        json!({"orgId": ORG, "emailVerified": true}),
    ] {
        let r = rig();
        r.add_user(USER, user);
        assert!(r.relay.handle(&bytes(task_event(ORG))).await);
        assert!(r.sent().is_empty());
        assert_eq!(
            r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
            Some("sent")
        );
    }
}

#[tokio::test]
async fn self_assignment_is_skipped_before_any_claim() {
    let r = rig();
    let mut ev = task_event(ORG);
    ev["senderId"] = json!(USER);
    assert!(r.relay.handle(&bytes(ev)).await);
    assert!(r.store.row(EVENT, USER).is_none() && r.sent().is_empty());
}

#[tokio::test]
async fn a_message_to_an_online_recipient_sends_no_email_and_is_settled() {
    let r = rig();
    if let Ok(mut g) = r.presence.online.lock() {
        *g = true;
    }
    r.add_user(USER, good_user(ORG));
    let ev = json!({"type": "message.created", "eventId": EVENT, "orgId": ORG, "recipientId": USER, "senderId": SENDER, "body": "hi"});
    assert!(r.relay.handle(&bytes(ev)).await);
    assert!(r.sent().is_empty());
    assert_eq!(r.presence.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
        Some("sent")
    );
}

#[tokio::test(start_paused = true)]
async fn an_offline_recipient_is_checked_again_after_the_wait_and_emailed() {
    let r = rig();
    if let Ok(mut a) = r.time.age.lock() {
        *a = Some(10.0);
    }
    r.add_user(USER, good_user(ORG));
    let ev = json!({"type": "message.created", "eventId": EVENT, "orgId": ORG, "recipientId": USER, "senderId": SENDER,
        "body": "hello there", "occurredAt": "2026-11-12T05:00:00Z"});
    assert!(r.relay.handle(&bytes(ev)).await);
    assert_eq!(
        r.presence.calls.load(Ordering::SeqCst),
        2,
        "checked before and after the grace window"
    );
    let sent = r.sent();
    assert_eq!(sent[0].subject, "A teammate sent you a message");
    assert!(sent[0].text_body.contains("> hello there"));
}

#[tokio::test(start_paused = true)]
async fn shutdown_during_the_wait_releases_the_claim_and_does_not_skip() {
    let r = rig();
    if let Ok(mut a) = r.time.age.lock() {
        *a = Some(0.0);
    }
    let ev = bytes(
        json!({"type": "message.created", "eventId": EVENT, "orgId": ORG, "recipientId": USER, "body": "x",
        "occurredAt": "2026-11-12T05:00:00Z"}),
    );
    r.trigger.stop();
    assert!(!r.relay.handle(&ev).await);
    assert!(
        r.store.row(EVENT, USER).is_none(),
        "released so the redelivery can send it"
    );
}

#[tokio::test]
async fn auth_breaker_open_skips_a_message_but_retries_a_task() {
    let r = rig();
    if let Ok(mut g) = r.identity.circuit_open.lock() {
        *g = true;
    }
    assert!(
        !r.relay.handle(&bytes(task_event(ORG))).await,
        "a task is retried"
    );
    assert!(
        r.store.row(EVENT, USER).is_none(),
        "and its claim was released"
    );
    let ev = bytes(
        json!({"type": "message.created", "eventId": EVENT, "orgId": ORG, "recipientId": USER, "body": "x"}),
    );
    assert!(
        r.relay.handle(&ev).await,
        "a chat notification is skipped (the in-app copy is authoritative)"
    );
    assert_eq!(
        r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
        Some("sent")
    );
}

#[tokio::test]
async fn a_still_pending_row_is_left_for_the_reaper() {
    let r = rig();
    if let Ok(mut rows) = r.store.rows.lock() {
        rows.insert(
            (EVENT.into(), USER.into()),
            Row {
                state: "pending".into(),
                owner: "relay".into(),
                ..Row::default()
            },
        );
    }
    assert!(!r.relay.handle(&bytes(task_event(ORG))).await);
    assert!(r.sent().is_empty());
    r.relay.reap_once().await;
    assert!(
        r.store.row(EVENT, USER).is_none(),
        "the reaper released it for redelivery"
    );
}

#[tokio::test(start_paused = true)]
async fn smtp_failures_release_the_claim_then_dead_letter_into_a_terminal_row() {
    let r = rig();
    r.add_user(USER, good_user(ORG));
    if let Ok(mut f) = r.mailer.fail.lock() {
        *f = Some(MailError {
            message: "boom".into(),
            permanent: false,
        });
    }
    let ev = bytes(task_event(ORG));
    assert!(!r.relay.handle(&ev).await);
    assert!(r.store.row(EVENT, USER).is_none());
    assert!(!r.relay.handle(&ev).await);
    assert!(r.relay.handle(&ev).await);
    assert_eq!(r.dlq_count(), 1);
    assert_eq!(
        r.store.row(EVENT, USER).map(|x| x.state).as_deref(),
        Some("sent")
    );
}

fn outbound(copy_envelope: &str, provider_copy: bool) -> Vec<u8> {
    bytes(
        json!({"type": "mail.outbound", "eventId": EVENT, "mailId": MAIL, "orgId": ORG, "authorId": SENDER,
        "envelope": copy_envelope, "to": ["ext@x.com", "local@org.com"], "cc": [], "subject": "  ", "bodyText": "hi",
        "fromName": "Jane", "fromAddress": "jane@corp.com", "providerCopy": provider_copy,
        "providerTo": ["ext@x.com"], "providerCc": [], "providerBcc": []}),
    )
}

#[tokio::test]
async fn outbound_malformed_envelope_is_dropped_and_in_app_delivery_never_becomes_mail() {
    let r = rig();
    assert!(r.relay.handle(&outbound("not-an-address", false)).await);
    assert!(r.sent().is_empty() && r.store.row(EVENT, MAIL).is_none());
    assert!(
        r.relay
            .handle(&bytes(json!({"type": "mail.delivered", "eventId": EVENT})))
            .await
    );
    assert!(r.sent().is_empty());
}

#[tokio::test]
async fn outbound_without_a_mailbox_goes_over_smtp_with_the_author_in_from_and_a_default_subject() {
    let r = rig();
    assert!(r.relay.handle(&outbound("ext@x.com", true)).await);
    let sent = r.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "ext@x.com");
    assert_eq!(sent[0].subject, "(no subject)");
    assert_eq!(sent[0].from_address, "jane@corp.com");
    assert_eq!(sent[0].reply_to, "jane@corp.com");
    assert_eq!(sent[0].display_to, ["ext@x.com", "local@org.com"]);
    assert_eq!(
        r.store.row(EVENT, MAIL).map(|x| x.state).as_deref(),
        Some("sent")
    );
    assert_eq!(
        r.store
            .transport
            .lock()
            .map(|t| t.get(MAIL).map(|x| x.transport.clone()))
            .unwrap_or(None)
            .as_deref(),
        Some("relay")
    );
}

#[tokio::test]
async fn a_provider_send_covers_external_copies_but_a_local_members_copy_is_still_relayed() {
    let r = rig();
    if let Ok(mut p) = r.provider.result.lock() {
        *p = Ok(true);
    }
    // The deciding copy: sent through the mailbox, nothing over SMTP.
    assert!(r.relay.handle(&outbound("ext@x.com", true)).await);
    assert!(r.sent().is_empty());
    assert_eq!(r.provider.calls.load(Ordering::SeqCst), 1);
    // Another event for the same mail, an external envelope it covers: nothing to do.
    let mut other =
        serde_json::from_slice::<Value>(&outbound("EXT@x.com", false)).unwrap_or(Value::Null);
    other["eventId"] = json!("66666666-6666-6666-6666-666666666666");
    assert!(r.relay.handle(&bytes(other)).await);
    assert!(r.sent().is_empty());
    // The local member's copy is not in the covered set: it gets its own SMTP send.
    let mut local =
        serde_json::from_slice::<Value>(&outbound("local@org.com", false)).unwrap_or(Value::Null);
    local["eventId"] = json!("77777777-7777-7777-7777-777777777777");
    assert!(r.relay.handle(&bytes(local)).await);
    assert_eq!(r.sent().len(), 1);
    assert_eq!(
        r.provider.calls.load(Ordering::SeqCst),
        1,
        "the provider is never asked twice"
    );
}

#[tokio::test(start_paused = true)]
async fn an_undecided_copy_is_counted_and_releases_its_claim() {
    let r = rig();
    assert!(!r.relay.handle(&outbound("ext@x.com", false)).await);
    assert!(r.store.row(EVENT, MAIL).is_none());
}

#[tokio::test]
async fn a_409_conflict_is_bounded_by_the_poison_cap_and_never_relayed() {
    let r = rig();
    if let Ok(mut p) = r.provider.result.lock() {
        *p = Err(ProviderMailUnavailable {
            message: "HTTP status 409".into(),
            conflict: true,
        });
    }
    let ev = outbound("ext@x.com", true);
    assert!(!r.relay.handle(&ev).await);
    assert!(!r.relay.handle(&ev).await);
    assert!(r.relay.handle(&ev).await);
    assert!(r.sent().is_empty(), "never answered with SMTP");
    assert_eq!(r.dlq_count(), 1);
}

#[tokio::test]
async fn attachments_over_budget_are_named_not_dropped_in_silence() {
    let r = rig();
    let mut ev =
        serde_json::from_slice::<Value>(&outbound("ext@x.com", false)).unwrap_or(Value::Null);
    ev["authorId"] = json!("");
    ev["attachments"] = json!([
        {"id": "a1", "filename": "small.txt", "mime": "text/plain", "sizeBytes": 10},
        {"id": "a2", "filename": "huge.bin", "mime": "x/y", "sizeBytes": 999_999_999}
    ]);
    assert!(r.relay.handle(&bytes(ev)).await);
    let sent = r.sent();
    assert_eq!(sent[0].attachments.len(), 1);
    assert_eq!(sent[0].attachments[0].0, "small.txt");
    assert!(
        sent[0]
            .text_body
            .contains("1 file could not be attached to this email: huge.bin.")
    );
}
