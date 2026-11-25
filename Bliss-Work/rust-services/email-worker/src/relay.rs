//! `RelayConsumer`: `messaging.events.v1` + `task.events.v1` -> offline-only mail, plus `mail.outbound`. The
//! Rust port of `app/relay_consumer.py`.
//!
//! Group `email-worker-relay`, `auto.offset.reset=latest` (a new group must not backfill), manual commit after
//! the whole batch; partitions of one fetch run concurrently (bounded by `RELAY_MAX_CONCURRENCY`) but ONE
//! partition stays strictly in order (every copy of one mail shares the mail id as Kafka key, and the deciding
//! copy must record its transport before the others read it).
//!
//! Per event: claim `(eventId, recipientId)` in `email_consumed` (owner `relay`); a 'sent' row is a duplicate,
//! a still-'pending' row is left for the reaper (return false: redeliver later) because another replica may be
//! mid-send. `message.created` is presence-gated (offline only, with a grace window measured from `occurredAt`);
//! `task.assigned` ALWAYS sends. Recipient/sender identity comes from auth-svc (never another service's DB);
//! the event's `orgId` must equal the recipient's (that cross-check, not the DB, is the tenant barrier: D-02).
//!
//! `mail.outbound` is a member's OWN mail for ONE external address: no presence gate, no auth lookup, no
//! notification template; dedup key `(eventId, mailId)`; optionally sent through the author's mailbox by
//! integrations-svc (one `providerCopy` decides and records, the others read `mail_transport`), else SMTP with
//! the author in From and the deployment on the envelope.
//!
//! Failure handling: every failure after the claim goes through [`RelayConsumer::retry_or_dlq`], which settles
//! the claim (release for a retry, terminal 'sent' after the DLQ) so a partition is never wedged behind its own
//! 'pending' row.
//!
//! The reaper (every 30 s) deletes 'pending' relay rows older than `max(OFFLINE_THRESHOLD_SECONDS, 180)` that
//! this process is not working on, so Kafka can redeliver them. It NEVER flips a row to 'sent' without a send.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::stuck::StuckTracker;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::attachments::{Attachment, within_budget};
use crate::config::Settings;
use crate::dlq::relay_dlq_envelope;
use crate::health::Heartbeats;
use crate::kafka_loop::{
    BatchSource, KafkaParams, RETRY_BACKOFF, by_partition, commit_batch, reconnect_delay, seek_back,
};
use crate::logsafe::{is_valid_email, recipient_ref, redact_email_addresses};
use crate::metrics::static_str;
use crate::ports::{
    AttachmentSource, DlqSink, EmailStore, Identity, IdentityError, MailRequest, Mailer, Presence,
    ProviderMail, ProviderMailUnavailable, ProviderSendRequest, TimeOps,
};
use crate::pyval::{Event, get_str_truthy_or, py_str, take_chars, truthy, truthy_opt};
use crate::stop::Stop;
use crate::templates::{render_new_message_email, render_new_task_email, render_user_mail};
use crate::worker::HandlerError;

pub const MESSAGE_CREATED: &str = "message.created";
pub const TASK_ASSIGNED: &str = "task.assigned";
pub const MAIL_OUTBOUND: &str = "mail.outbound";

/// Events on the same topics that MUST NOT trigger a notification (closing the delivered -> ack -> delivered
/// loop, and "an email to tell you that you have an email").
pub const NO_RELAY_TYPES: [&str; 9] = [
    "message.read",
    "message.delivered",
    "message.dismissed",
    "conversation.ignored",
    "task.acknowledged",
    "task.completed",
    "task.ignored",
    "task.left",
    "mail.delivered",
];

pub const PREVIEW_LEN: usize = 200;
pub const TASK_DESCRIPTION_LEN: usize = 10_000;
pub const TITLE_LEN: usize = 120;
pub const ATTACHMENT_FETCH_CONCURRENCY: usize = 6;
/// ~30 x the 2 s retry backoff: about a minute of retrying a broken provider mailbox before dead-lettering.
pub const PROVIDER_UNAVAILABLE_MAX_FAILURES: i64 = 30;
/// The reaper's floor: must exceed the longest single phase between two `touch_claim`s in ANY replica
/// (Mailer retry chain ~108 s, plus lookups).
pub const REAP_SEND_BUDGET_SECONDS: f64 = 180.0;
pub const REAPER_INTERVAL: Duration = Duration::from_secs(30);

/// How one mail left the deployment (persisted in `mail_transport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Provider,
    Relay,
    /// Not stored: the deciding copy has not been processed yet.
    Undecided,
}

type Covered = Option<HashSet<String>>;

enum RelayError {
    CircuitOpen(String),
    Failed(HandlerError),
}

impl From<HandlerError> for RelayError {
    fn from(e: HandlerError) -> Self {
        Self::Failed(e)
    }
}

/// Removes `(event_id, recipient_key)` from the in-flight set when dropped (even on an early return).
struct InflightGuard {
    set: Arc<Mutex<HashSet<(String, String)>>>,
    key: (String, String),
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if let Ok(mut s) = self.set.lock() {
            s.remove(&self.key);
        }
    }
}

/// `_grace_remaining` from an event's age: how long the user still has to see it live. 0 once the window passed;
/// capped at the window so an event stamped in the future cannot stall a partition.
pub fn grace_from_age(age_seconds: f64, threshold_seconds: f64) -> f64 {
    (threshold_seconds - age_seconds)
        .min(threshold_seconds)
        .max(0.0)
}

fn list_of_str(event: &Event, key: &str) -> Vec<String> {
    match event.get(key) {
        Some(Value::Array(a)) => a.iter().map(py_str).collect(),
        _ => Vec::new(),
    }
}

pub struct RelayConsumer {
    settings: Arc<Settings>,
    store: Arc<dyn EmailStore>,
    time: Arc<dyn TimeOps>,
    mailer: Arc<dyn Mailer>,
    identity: Arc<dyn Identity>,
    provider: Arc<dyn ProviderMail>,
    attachments: Arc<dyn AttachmentSource>,
    presence: Arc<dyn Presence>,
    dlq: Arc<dyn DlqSink>,
    heartbeats: Heartbeats,
    stop: Stop,
    failures: Mutex<HashMap<String, u32>>,
    /// Same-process fast path for the reaper only; cross-replica safety comes from the abandonment window.
    inflight: Arc<Mutex<HashSet<(String, String)>>>,
    semaphore: Semaphore,
}

impl RelayConsumer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        settings: Arc<Settings>,
        store: Arc<dyn EmailStore>,
        time: Arc<dyn TimeOps>,
        mailer: Arc<dyn Mailer>,
        identity: Arc<dyn Identity>,
        provider: Arc<dyn ProviderMail>,
        attachments: Arc<dyn AttachmentSource>,
        presence: Arc<dyn Presence>,
        dlq: Arc<dyn DlqSink>,
        heartbeats: Heartbeats,
        stop: Stop,
    ) -> Self {
        let permits = settings.relay_concurrency();
        Self {
            settings,
            store,
            time,
            mailer,
            identity,
            provider,
            attachments,
            presence,
            dlq,
            heartbeats,
            stop,
            failures: Mutex::new(HashMap::new()),
            inflight: Arc::new(Mutex::new(HashSet::new())),
            semaphore: Semaphore::new(permits),
        }
    }

    // ---- lifecycle ----------------------------------------------------------------------------------------------

    /// Run the consumer and the reaper until stop.
    pub async fn run(&self, kafka: KafkaParams) {
        tokio::join!(self.reaper_loop(), self.consume_run(kafka));
    }

    async fn consume_run(&self, kafka: KafkaParams) {
        let s = &self.settings;
        let topics = [s.messaging_topic.as_str(), s.task_topic.as_str()];
        let mut stuck = StuckTracker::new("email-worker", static_str(&s.relay_consumer_group));
        let mut attempt = 0u32;
        while !self.stop.is_stopped() {
            // auto.offset.reset=latest: a brand-new group must not replay history into emails.
            let consumer = match Consumer::with_offset_reset(
                &kafka.brokers,
                &s.relay_consumer_group,
                &topics,
                kafka.security.clone(),
                "latest",
            ) {
                Ok(c) => c,
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay = reconnect_delay(Duration::from_millis(500), attempt);
                    tracing::warn!(attempt, delay_s = delay.as_secs_f64(), error = %error, "relay_kafka_connect_retry");
                    self.stop.sleep_or_stop(delay).await;
                    continue;
                }
            };
            attempt = 0;
            tracing::info!(topics = ?topics, group = %s.relay_consumer_group, "relay_consumer_ready");
            if let Err(error) = self.consume_loop(&consumer, &mut stuck).await {
                tracing::warn!(error = %error, "relay_consume_loop_error");
            }
        }
        stuck.on_shutdown();
    }

    pub async fn consume_loop(
        &self,
        source: &dyn BatchSource,
        stuck: &mut StuckTracker,
    ) -> Result<(), String> {
        while !self.stop.is_stopped() {
            let batch = source.fetch().await?;
            stuck.on_batch_fetched(&batch);
            let handled = !batch.is_empty();
            let parts = by_partition(&batch);
            let ok = if handled {
                let results = futures_util::future::join_all(
                    parts.iter().map(|(_, msgs)| self.handle_partition(msgs)),
                )
                .await;
                results.into_iter().all(|r| r)
            } else {
                true
            };
            if handled && ok {
                let topics = commit_batch(source, &parts)?;
                stuck.on_commit(topics.iter().map(String::as_str));
            } else if handled {
                seek_back(source, &parts);
                self.stop.sleep_or_stop(RETRY_BACKOFF).await;
            }
            self.heartbeats.record("relay");
            if self.stop.is_stopped() {
                break;
            }
        }
        Ok(())
    }

    /// One partition's slice of a batch, strictly in order. A failed message does not stop the ones after it.
    async fn handle_partition(&self, messages: &[&ReceivedMessage]) -> bool {
        let mut ok = true;
        for m in messages {
            let permit = self.semaphore.acquire().await;
            let r = self.handle(m.payload.as_deref().unwrap_or(&[])).await;
            drop(permit);
            if !r {
                ok = false;
            }
        }
        ok
    }

    // ---- reaper -------------------------------------------------------------------------------------------------

    pub async fn reaper_loop(&self) {
        loop {
            self.stop.sleep_or_stop(REAPER_INTERVAL).await;
            if self.stop.is_stopped() {
                return;
            }
            self.reap_once().await;
        }
    }

    /// One sweep: delete 'pending' relay rows past the abandonment window that this process is not working on,
    /// so Kafka can redeliver them (a stale claim is never changed to 'sent' without a send).
    pub async fn reap_once(&self) {
        let window = self.settings.reap_after_seconds();
        match self.store.reap_candidates(window).await {
            Ok(candidates) => {
                let stale: Vec<(String, String)> = {
                    let inflight = self
                        .inflight
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    candidates
                        .into_iter()
                        .filter(|p| !inflight.contains(p))
                        .collect()
                };
                if stale.is_empty() {
                    return;
                }
                let count = stale.len();
                match self.store.reap_delete(stale).await {
                    Ok(()) => tracing::info!(count, "relay_released_pending"),
                    Err(error) => tracing::warn!(error = %error, "relay_reaper_failed"),
                }
            }
            Err(error) => tracing::warn!(error = %error, "relay_reaper_failed"),
        }
    }

    fn mark_inflight(&self, event_id: &str, key: &str) -> InflightGuard {
        let k = (event_id.to_owned(), key.to_owned());
        if let Ok(mut s) = self.inflight.lock() {
            s.insert(k.clone());
        }
        InflightGuard {
            set: Arc::clone(&self.inflight),
            key: k,
        }
    }

    // ---- one event ----------------------------------------------------------------------------------------------

    /// `true` = the offset may advance; `false` = transient failure, the batch must not be committed.
    pub async fn handle(&self, raw: &[u8]) -> bool {
        let Ok(Value::Object(event)) = serde_json::from_slice::<Value>(raw) else {
            tracing::warn!("relay_bad_json");
            return true;
        };
        let etype = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if NO_RELAY_TYPES.contains(&etype.as_str()) {
            return true;
        }
        if ![MESSAGE_CREATED, TASK_ASSIGNED, MAIL_OUTBOUND].contains(&etype.as_str()) {
            return true;
        }
        let Some(event_id) = event.get("eventId").filter(|v| truthy(v)).map(py_str) else {
            return true;
        };
        if etype == MAIL_OUTBOUND {
            return self.handle_outbound_mail(&event, &event_id).await;
        }

        let recipient_field = if etype == MESSAGE_CREATED {
            "recipientId"
        } else {
            "assigneeId"
        };
        let Some(recipient_v) = event.get(recipient_field).filter(|v| truthy(v)) else {
            return true;
        };
        // Self-send guard: the sender's own bubble needs no email; a self-assigned task is skipped too.
        if Some(recipient_v) == event.get("senderId") {
            return true;
        }
        let recipient_id = py_str(recipient_v);

        if !self
            .store
            .relay_claim(event_id.clone(), recipient_id.clone())
            .await
        {
            // A 'sent' row is a true duplicate. A still-'pending' row is NOT proof our earlier attempt failed:
            // another replica may be mid-send after a rebalance. Leave it for the reaper (false = redeliver).
            return self.store.is_sent(event_id, recipient_id).await;
        }

        let _guard = self.mark_inflight(&event_id, &recipient_id);

        // Presence gate: MESSAGE_CREATED only. A task assignment always sends.
        if etype == MESSAGE_CREATED {
            // Checked FIRST: an online recipient needs neither an email nor the wait.
            if !self.should_relay(&recipient_id).await {
                self.mark_sent(&event_id, &recipient_id).await;
                self.forget_failures(&event_id);
                return true;
            }
            let wait = match self.grace_remaining(&event).await {
                Ok(w) => w,
                Err(e) => {
                    return self
                        .retry_or_dlq(&event_id, &recipient_id, &event, &e.message, None)
                        .await;
                }
            };
            if wait > 0.0 {
                self.stop.sleep_or_stop(Duration::from_secs_f64(wait)).await;
                if self.stop.is_stopped() {
                    // Shutting down mid-wait is NOT a skip: release the claim so the redelivery can send it.
                    self.release_claim(&event_id, &recipient_id).await;
                    return false;
                }
                // Refresh the claim so the reaper measures the send phase from here, not the original claim.
                self.touch_claim(&event_id, &recipient_id).await;
            }
            // Final check: they may have reconnected during the wait.
            if !self.should_relay(&recipient_id).await {
                self.mark_sent(&event_id, &recipient_id).await;
                self.forget_failures(&event_id);
                return true;
            }
        }

        match self.send_for_event(&event, &recipient_id, &etype).await {
            Ok(()) => {
                self.mark_sent(&event_id, &recipient_id).await;
                self.forget_failures(&event_id);
                true
            }
            Err(RelayError::CircuitOpen(message)) => {
                if etype == TASK_ASSIGNED {
                    return self
                        .retry_or_dlq(&event_id, &recipient_id, &event, &message, None)
                        .await;
                }
                // auth-svc is known-bad: SKIP this email rather than block the consumer; the in-app inbox stays
                // authoritative, so a dropped notification during an auth-svc outage is acceptable.
                tracing::warn!(event_id = %event_id, recipient = %recipient_id, error = %message, "relay_skipped_auth_breaker_open");
                self.mark_sent(&event_id, &recipient_id).await;
                self.forget_failures(&event_id);
                true
            }
            Err(RelayError::Failed(e)) => {
                let max = if e.permanent { Some(1) } else { None };
                self.retry_or_dlq(&event_id, &recipient_id, &event, &e.message, max)
                    .await
            }
        }
    }

    async fn should_relay(&self, recipient_id: &str) -> bool {
        !self.presence.is_online(recipient_id.to_owned()).await
    }

    async fn grace_remaining(&self, event: &Event) -> Result<f64, HandlerError> {
        let Some(Value::String(iso)) = event.get("occurredAt") else {
            return Ok(0.0);
        };
        if iso.is_empty() {
            return Ok(0.0);
        }
        match self.time.age_seconds(iso.clone()).await {
            Ok(Some(age)) => Ok(grace_from_age(
                age,
                self.settings.offline_threshold_seconds as f64,
            )),
            // Best effort: relay if we cannot tell.
            Ok(None) => Ok(0.0),
            Err(e) => Err(HandlerError::transient(e.0)),
        }
    }

    // ---- notification mail --------------------------------------------------------------------------------------

    async fn lookup(
        &self,
        user_id: &str,
        request_id: &Option<String>,
        retry_transient: bool,
    ) -> Result<Option<Value>, RelayError> {
        self.identity
            .lookup_user(user_id.to_owned(), request_id.clone(), retry_transient)
            .await
            .map_err(|e| match e {
                IdentityError::CircuitOpen(m) => RelayError::CircuitOpen(m),
                IdentityError::Failed(m) => RelayError::Failed(HandlerError::transient(m)),
            })
    }

    async fn send_for_event(
        &self,
        event: &Event,
        recipient_id: &str,
        etype: &str,
    ) -> Result<(), RelayError> {
        // Resolve recipient + sender identity from auth-svc (the identity owner); the event id is propagated as
        // X-Request-Id for correlation.
        let request_id = event.get("eventId").map(py_str);
        let event_org_id = event.get("orgId");
        let recipient = self
            .lookup(recipient_id, &request_id, etype == TASK_ASSIGNED)
            .await?;
        let rec = recipient.as_ref().and_then(Value::as_object);
        let Some(rec) = rec.filter(|r| truthy_opt(r.get("email"))) else {
            tracing::info!(recipient = %recipient_id, r#type = %etype, "relay_skipped_no_email");
            return Ok(());
        };
        let org_ok = matches!((event_org_id, rec.get("orgId")), (Some(Value::String(a)), Some(Value::String(b))) if a == b);
        if !org_ok {
            tracing::warn!(recipient = %recipient_id, r#type = %etype, "relay_skipped_org_mismatch");
            return Ok(());
        }
        if rec.get("emailVerified") != Some(&Value::Bool(true)) {
            tracing::info!(recipient = %recipient_id, r#type = %etype, "relay_skipped_unverified_email");
            return Ok(());
        }
        let to_addr = rec.get("email").map(py_str).unwrap_or_default();
        // Invalid recipients are rejected by SMTP and would retry forever: skip (the caller marks sent).
        if !is_valid_email(&to_addr) {
            tracing::warn!(recipient = %recipient_id, recipient_ref = %recipient_ref(&to_addr), "relay_invalid_email_skipped");
            return Ok(());
        }
        // Suspended/removed by the time this delayed send fires: treat as "no email".
        let status_ok = match rec.get("status") {
            None => true,
            Some(Value::String(s)) => s == "active",
            Some(_) => false,
        };
        if !status_ok {
            tracing::info!(recipient = %recipient_id, r#type = %etype, "relay_skipped_ineligible_recipient");
            return Ok(());
        }

        let mut sender_username = String::new();
        let mut reply_to = String::new();
        if let Some(sid) = event.get("senderId").filter(|v| truthy(v)).map(py_str) {
            let sender = match self.lookup(&sid, &request_id, false).await {
                Ok(s) => s,
                Err(RelayError::CircuitOpen(m)) => {
                    tracing::warn!(event_id = ?request_id, sender = %sid, error = %m, "relay_sender_lookup_skipped");
                    None
                }
                Err(e) => return Err(e),
            };
            if let Some(sender) = sender.as_ref().and_then(Value::as_object)
                && matches!((sender.get("orgId"), event_org_id), (Some(Value::String(a)), Some(Value::String(b))) if a == b)
            {
                sender_username = match sender.get("username") {
                    Some(v) if truthy(v) => py_str(v),
                    _ => String::new(),
                };
                let sender_email = sender.get("email").map(py_str).unwrap_or_default();
                if sender.get("emailVerified") == Some(&Value::Bool(true))
                    && truthy_opt(sender.get("email"))
                    && is_valid_email(&sender_email)
                {
                    reply_to = sender_email;
                }
            }
        }

        let origin = self.settings.web_origin.trim_end_matches('/').to_owned();
        let support = self.settings.support_contact_email.as_str();
        let (subject, text, html) = if etype == MESSAGE_CREATED {
            let link = format!("{origin}/app/inbox");
            let body = take_chars(
                event.get("body").and_then(Value::as_str).unwrap_or(""),
                PREVIEW_LEN,
            );
            let who = if sender_username.is_empty() {
                "A teammate".to_owned()
            } else {
                sender_username.clone()
            };
            let (t, h) = render_new_message_email(&who, &body, &link, support);
            (format!("{who} sent you a message"), t, h)
        } else {
            // Cap the title (it lands in the Subject header); keep the full validated description.
            let title_raw = match event.get("title") {
                Some(v) if truthy(v) => py_str(v),
                _ => "Untitled task".to_owned(),
            };
            let title = take_chars(&title_raw, TITLE_LEN);
            let description = match event.get("description") {
                Some(Value::String(s)) => take_chars(s, TASK_DESCRIPTION_LEN),
                _ => String::new(),
            };
            let channel_name = take_chars(&get_str_truthy_or(event, "channelName", ""), TITLE_LEN);
            let channel_name = if channel_name.is_empty() {
                None
            } else {
                Some(channel_name)
            };
            let who = if sender_username.is_empty() {
                "A teammate".to_owned()
            } else {
                sender_username.clone()
            };
            let subject = match &channel_name {
                Some(ch) => format!("BlissWork: New task assigned to {ch} \u{2014} {title}"),
                None => format!("BlissWork: {who} assigned you a task \u{2014} {title}"),
            };
            let assigned_at = match event.get("occurredAt") {
                Some(Value::String(iso)) => match self.time.format_assigned_at(iso.clone()).await {
                    Ok(Some(s)) => s,
                    Ok(None) => String::new(),
                    Err(e) => return Err(RelayError::Failed(HandlerError::transient(e.0))),
                },
                _ => String::new(),
            };
            let (t, h) = render_new_task_email(
                &who,
                &title,
                &description,
                &format!("{origin}/app/tasks/allocated"),
                channel_name.as_deref(),
                &assigned_at,
                support,
            );
            (subject, t, h)
        };
        // A send failure propagates: the caller counts consecutive failures and routes poison to the DLQ.
        let req = MailRequest {
            to: to_addr.clone(),
            subject,
            text_body: text,
            html_body: html,
            from_name: "BlissWork".to_owned(),
            reply_to,
            list_unsubscribe: format!("{origin}/app/settings/notifications"),
            ..MailRequest::default()
        };
        self.mailer
            .send(req)
            .await
            .map_err(|e| RelayError::Failed(e.into()))?;
        tracing::info!(recipient_ref = %recipient_ref(&to_addr), r#type = %etype, recipient = %recipient_id, "relay_email_sent");
        Ok(())
    }

    // ---- mail.outbound ------------------------------------------------------------------------------------------

    /// Put ONE copy of a user's own email on the wire (see the module docs for what it deliberately skips).
    async fn handle_outbound_mail(&self, event: &Event, event_id: &str) -> bool {
        let envelope = get_str_truthy_or(event, "envelope", "");
        let Some(mail_id) = event.get("mailId").filter(|v| truthy(v)).map(py_str) else {
            tracing::warn!(event_id = %event_id, "relay_mail_missing_id");
            return true;
        };
        if !is_valid_email(&envelope) {
            // messaging-svc validates on the way in, so this is a malformed producer: drop the copy loudly.
            tracing::warn!(event_id = %event_id, recipient_ref = %recipient_ref(&envelope), "relay_mail_invalid_envelope");
            return true;
        }
        if !self
            .store
            .relay_claim(event_id.to_owned(), mail_id.clone())
            .await
        {
            // 'sent' = done; still 'pending' = maybe another process mid-send: redeliver later.
            return self.store.is_sent(event_id.to_owned(), mail_id).await;
        }
        let _guard = self.mark_inflight(event_id, &mail_id);

        let sender_name = get_str_truthy_or(event, "fromName", "");
        let sender_address = get_str_truthy_or(event, "fromAddress", "");
        // An empty Subject is both unhelpful and a filtering signal; applied once so both transports agree.
        let subject = {
            let s = get_str_truthy_or(event, "subject", "");
            let s = s.trim();
            if s.is_empty() {
                "(no subject)".to_owned()
            } else {
                s.to_owned()
            }
        };
        let (parts, skipped) = self.collect_attachments(event, event_id, &mail_id).await;
        let (text, html) = render_user_mail(
            &get_str_truthy_or(event, "bodyText", ""),
            &sender_name,
            &sender_address,
            &skipped,
        );

        // Attachment collection is the one open-ended phase: refresh the claim for the reaper.
        self.touch_claim(event_id, &mail_id).await;

        let (transport, covered) = match self
            .decide_transport(event, &mail_id, &parts, &subject, &text, &html)
            .await
        {
            Ok(x) => x,
            Err(exc) => {
                tracing::warn!(mail_id = %mail_id, conflict = exc.conflict, error = %redact_email_addresses(&exc.message), "relay_mail_provider_unavailable");
                return self
                    .handle_provider_unavailable(event_id, event, &mail_id, &exc)
                    .await;
            }
        };
        // `covered` None = a pre-migration row with no recorded set: "assume covered". A local org member's own
        // copy is deliberately never in that set, so it falls through to its own SMTP send.
        if transport == Transport::Provider
            && covered
                .as_ref()
                .is_none_or(|c| c.contains(&envelope.to_lowercase()))
        {
            self.mark_sent(event_id, &mail_id).await;
            self.forget_failures(event_id);
            tracing::info!(event_id = %event_id, mail_id = %mail_id, "relay_mail_sent_via_provider");
            return true;
        }
        if transport == Transport::Undecided {
            // The deciding copy has not finished. It is first on this partition so this should not happen:
            // bounded retries then the DLQ, rather than a copy that spins forever.
            return self
                .retry_or_dlq(
                    event_id,
                    &mail_id,
                    event,
                    "provider transport not decided for this mail",
                    None,
                )
                .await;
        }

        // Relay, or a provider decision that did not cover THIS envelope: this copy needs its own SMTP send.
        self.touch_claim(event_id, &mail_id).await;
        let req = MailRequest {
            to: envelope.clone(),
            subject,
            text_body: text,
            html_body: html,
            // The author's identity in From; the SMTP envelope stays on the deployment's authenticated address.
            from_name: sender_name,
            from_address: sender_address.clone(),
            reply_to: if is_valid_email(&sender_address) {
                sender_address
            } else {
                String::new()
            },
            display_to: list_of_str(event, "to"),
            display_cc: list_of_str(event, "cc"),
            attachments: parts,
            list_unsubscribe: String::new(),
        };
        if let Err(e) = self.mailer.send(req).await {
            let max = if e.permanent { Some(1) } else { None };
            return self
                .retry_or_dlq(event_id, &mail_id, event, &e.message, max)
                .await;
        }
        self.mark_sent(event_id, &mail_id).await;
        self.forget_failures(event_id);
        tracing::info!(event_id = %event_id, mail_id = %mail_id, "relay_mail_sent");
        true
    }

    /// Retry a mail whose provider send could not complete, boundedly, and NEVER via SMTP (the provider may
    /// already have delivered it). 409: poison cap. Anything else: the larger cap so a ~60 s token-refresh sweep
    /// is not mistaken for poison.
    async fn handle_provider_unavailable(
        &self,
        event_id: &str,
        event: &Event,
        mail_id: &str,
        exc: &ProviderMailUnavailable,
    ) -> bool {
        let cap = if exc.conflict {
            self.settings.poison_max_failures
        } else {
            self.settings
                .poison_max_failures
                .max(PROVIDER_UNAVAILABLE_MAX_FAILURES)
        };
        self.retry_or_dlq(
            event_id,
            mail_id,
            event,
            &format!("provider mail unavailable: {}", exc.message),
            Some(cap),
        )
        .await
    }

    /// Which way this mail leaves and, for the deciding copy, actually send it. See the legacy docstring: one
    /// `providerCopy` sends once for every EXTERNAL recipient and records what it covered; the other copies read
    /// the record.
    async fn decide_transport(
        &self,
        event: &Event,
        mail_id: &str,
        parts: &[(String, String, Vec<u8>)],
        subject: &str,
        text_body: &str,
        html_body: &str,
    ) -> Result<(Transport, Covered), ProviderMailUnavailable> {
        let author_id = get_str_truthy_or(event, "authorId", "");
        if author_id.is_empty() {
            // Produced before authorId existed: SMTP is the only route.
            return Ok((Transport::Relay, None));
        }
        if !truthy_opt(event.get("providerCopy")) {
            return Ok(self
                .read_transport(mail_id)
                .await
                .unwrap_or((Transport::Undecided, None)));
        }
        // Read BEFORE sending: the marker that makes the deciding copy idempotent across a redelivery.
        if let Some(decided) = self.read_transport(mail_id).await {
            return Ok(decided);
        }
        let to = list_of_str(event, "providerTo");
        let cc = list_of_str(event, "providerCc");
        let bcc = list_of_str(event, "providerBcc");
        let sent = self
            .provider
            .send(ProviderSendRequest {
                org_id: get_str_truthy_or(event, "orgId", ""),
                author_id,
                mail_id: mail_id.to_owned(),
                subject: subject.to_owned(),
                text_body: text_body.to_owned(),
                html_body: html_body.to_owned(),
                to: to.clone(),
                cc: cc.clone(),
                bcc: bcc.clone(),
                attachments: parts.to_vec(),
            })
            .await?;
        let (transport, covered): (Transport, HashSet<String>) = if sent {
            (
                Transport::Provider,
                to.iter()
                    .chain(&cc)
                    .chain(&bcc)
                    .map(|a| a.to_lowercase())
                    .collect(),
            )
        } else {
            (Transport::Relay, HashSet::new())
        };
        self.record_transport(mail_id, transport, &covered).await;
        Ok((transport, Some(covered)))
    }

    /// A recorded decision for `mail_id`. Retries a transient DB hiccup (0.5 s, 1 s) before giving up as `None`:
    /// the deciding copy reads this before a REAL, non-idempotent provider send, and a too-eager "nobody has
    /// decided" could send the mail through the author's mailbox twice.
    async fn read_transport(&self, mail_id: &str) -> Option<(Transport, Covered)> {
        for attempt in 0..3u32 {
            match self.store.read_transport(mail_id.to_owned()).await {
                Ok(None) => return None,
                Ok(Some(rec)) => {
                    let transport = if rec.transport == "provider" {
                        Transport::Provider
                    } else {
                        Transport::Relay
                    };
                    let covered = rec
                        .covered
                        .map(|v| v.into_iter().map(|a| a.to_lowercase()).collect());
                    return Some((transport, covered));
                }
                Err(e) => {
                    if attempt == 2 {
                        tracing::error!(mail_id = %mail_id, error = %e, "relay_read_transport_failed");
                        return None;
                    }
                    tokio::time::sleep(Duration::from_millis(500 * (1u64 << attempt))).await;
                }
            }
        }
        None
    }

    /// First decision wins. Best-effort, no retry: the provider send this follows has already happened (or
    /// definitively not), so retrying cannot change that outcome. A lost write only makes the other copies fail
    /// safe into a bounded retry and an eventual DLQ.
    async fn record_transport(
        &self,
        mail_id: &str,
        transport: Transport,
        covered: &HashSet<String>,
    ) {
        let name = if transport == Transport::Provider {
            "provider"
        } else {
            "relay"
        };
        let mut list: Vec<String> = covered.iter().cloned().collect();
        list.sort();
        if let Err(e) = self
            .store
            .record_transport(mail_id.to_owned(), name.to_owned(), list)
            .await
        {
            tracing::error!(mail_id = %mail_id, transport = name, error = %e, "relay_record_transport_failed");
        }
    }

    /// Fetch the files that fit. Never fails the mail: a file that cannot be fetched is reported as skipped and
    /// the message still goes out.
    async fn collect_attachments(
        &self,
        event: &Event,
        event_id: &str,
        mail_id: &str,
    ) -> (Vec<(String, String, Vec<u8>)>, Vec<String>) {
        let Some(Value::Array(raw)) = event.get("attachments") else {
            return (Vec::new(), Vec::new());
        };
        let declared: Vec<Attachment> = raw.iter().filter_map(Attachment::from_event).collect();
        if declared.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let budget = self.settings.mail_attachment_budget_bytes;
        let (wanted, oversized) = within_budget(&declared, budget);
        if !oversized.is_empty() {
            tracing::info!(event_id = %event_id, mail_id = %mail_id, count = oversized.len(), budget, "relay_mail_attachments_over_budget");
        }
        let org_id = get_str_truthy_or(event, "orgId", "");
        let mut skipped: Vec<String> = oversized.iter().map(|a| a.filename.clone()).collect();
        if wanted.is_empty() || org_id.is_empty() {
            skipped.extend(wanted.iter().map(|a| a.filename.clone()));
            return (Vec::new(), skipped);
        }

        // Known-size attachments fetch CONCURRENTLY, each capped at its own declared size (within_budget proved
        // the sizes sum to at most the budget). Unknown-size ones run AFTER, sequentially, against what the known
        // batch actually consumed.
        let known: Vec<&Attachment> = wanted.iter().filter(|a| a.size_bytes.is_some()).collect();
        let unknown: Vec<&Attachment> = wanted.iter().filter(|a| a.size_bytes.is_none()).collect();
        let sem = Semaphore::new(known.len().clamp(1, ATTACHMENT_FETCH_CONCURRENCY));
        let fetches = known.iter().map(|att| {
            let sem = &sem;
            let org = org_id.clone();
            async move {
                let _permit = sem.acquire().await.ok();
                self.attachments
                    .fetch(
                        org,
                        mail_id.to_owned(),
                        (*att).clone(),
                        att.size_bytes.unwrap_or(0),
                    )
                    .await
            }
        });
        let known_results = futures_util::future::join_all(fetches).await;
        let mut by_id: HashMap<String, Option<Vec<u8>>> = HashMap::new();
        let mut fetched_known: i64 = 0;
        for (att, data) in known.iter().zip(known_results) {
            fetched_known += data.as_ref().map_or(0, |d| d.len() as i64);
            by_id.insert(att.id.clone(), data);
        }
        let mut remaining = (budget - fetched_known).max(0);
        for att in unknown {
            let data = self
                .attachments
                .fetch(org_id.clone(), mail_id.to_owned(), att.clone(), remaining)
                .await;
            if let Some(d) = &data {
                remaining -= d.len() as i64;
            }
            by_id.insert(att.id.clone(), data);
        }
        let mut parts = Vec::new();
        for att in &wanted {
            match by_id.remove(&att.id).flatten() {
                Some(data) => parts.push((att.filename.clone(), att.mime.clone(), data)),
                None => skipped.push(att.filename.clone()),
            }
        }
        (parts, skipped)
    }

    // ---- failure handling and dedup -----------------------------------------------------------------------------

    fn forget_failures(&self, event_id: &str) {
        if let Ok(mut f) = self.failures.lock() {
            f.remove(event_id);
        }
    }

    /// `_on_failure`, and settle this attempt's claim either way. Retry: release the claim (else the redelivery
    /// finds its own 'pending' row and waits for the reaper). DLQ: the claim becomes terminal ('sent').
    pub async fn retry_or_dlq(
        &self,
        event_id: &str,
        recipient_key: &str,
        event: &Event,
        error: &str,
        max_failures: Option<i64>,
    ) -> bool {
        let done = self.on_failure(event_id, event, error, max_failures).await;
        if !recipient_key.is_empty() {
            if done {
                self.mark_sent(event_id, recipient_key).await;
            } else {
                self.release_claim(event_id, recipient_key).await;
            }
        }
        done
    }

    async fn on_failure(
        &self,
        event_id: &str,
        event: &Event,
        error: &str,
        max_failures: Option<i64>,
    ) -> bool {
        let n = {
            let mut f = self
                .failures
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let n = f.get(event_id).copied().unwrap_or(0) + 1;
            f.insert(event_id.to_owned(), n);
            n
        };
        let error = redact_email_addresses(error);
        tracing::error!(event_id = %event_id, attempt = n, error = %error, "relay_send_failed");
        let cap = max_failures
            .filter(|m| *m != 0)
            .unwrap_or(self.settings.poison_max_failures);
        if i64::from(n) >= cap {
            self.to_dlq(event, &error).await;
            self.forget_failures(event_id);
            return true;
        }
        false
    }

    async fn to_dlq(&self, event: &Event, error: &str) {
        let key = crate::pyval::get_str_or(event, "eventId", "");
        match self
            .dlq
            .publish(key, relay_dlq_envelope(event, error))
            .await
        {
            Ok(()) => {
                tracing::warn!(event_id = ?event.get("eventId"), topic = %self.settings.dlq_topic, "relay_routed_to_dlq")
            }
            Err(e) => {
                tracing::error!(event_id = ?event.get("eventId"), error = %e, "relay_dlq_publish_failed")
            }
        }
    }

    async fn release_claim(&self, event_id: &str, key: &str) {
        if let Err(e) = self
            .store
            .release_claim(event_id.to_owned(), key.to_owned())
            .await
        {
            tracing::warn!(event_id = %event_id, error = %e, "relay_release_claim_failed");
        }
    }

    async fn touch_claim(&self, event_id: &str, key: &str) {
        if let Err(e) = self
            .store
            .touch_claim(event_id.to_owned(), key.to_owned())
            .await
        {
            tracing::warn!(event_id = %event_id, error = %e, "relay_touch_claim_failed");
        }
    }

    /// Flip the dedup row to 'sent': 3 attempts (0.5 s, 1 s apart); `false` (logged) rather than raising, the
    /// email already went out.
    async fn mark_sent(&self, event_id: &str, recipient_id: &str) -> bool {
        for attempt in 0..3u32 {
            match self
                .store
                .relay_mark_sent(event_id.to_owned(), recipient_id.to_owned())
                .await
            {
                Ok(()) => return true,
                Err(e) => {
                    if attempt == 2 {
                        tracing::error!(event_id = %event_id, error = %e, "relay_mark_sent_failed");
                        return false;
                    }
                    tokio::time::sleep(Duration::from_millis(500 * (1u64 << attempt))).await;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grace_window_rules() {
        assert_eq!(grace_from_age(10.0, 60.0), 50.0);
        assert_eq!(grace_from_age(60.0, 60.0), 0.0);
        assert_eq!(grace_from_age(500.0, 60.0), 0.0, "already used up");
        assert_eq!(
            grace_from_age(-30.0, 60.0),
            60.0,
            "a future-stamped event is capped at the window"
        );
    }
}
