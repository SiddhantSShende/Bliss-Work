//! `EmailWorker`: `auth.events` -> SMTP. The Rust port of `app/worker.py`.
//!
//! Handles `invite.created`, `password.reset.requested`, `email.verification.requested`, `support.requested`,
//! `org.delete_requested|cancelled|expiring` (Owner deletion notices) and `billing.notice`.
//!
//! Delivery contract (all of it legacy behaviour):
//!
//! * group `email-worker`, `auto.offset.reset=earliest`, manual commit only AFTER the whole batch was handled;
//!   a transient failure seeks every partition back to the batch start and backs off 2 s;
//! * one message at a time (no internal concurrency: [`claim`](crate::ports::EmailStore::worker_claim)'s
//!   "re-claim a still-pending row" rule depends on it);
//! * an atomic CLAIM in `email_consumed` BEFORE anything externally visible: `Claimed` -> send,
//!   `Duplicate` ('sent' row) -> skip and commit, `Error` (DB failure) -> do NOT send, do NOT commit, retry;
//! * single-use secrets (reset / verify / invite URL, Owner / billing recipient address) are NOT on the Kafka
//!   event: the event carries an `outboxId` and the real payload is fetched from auth-svc. 404 = permanent
//!   (mark handled); anything else is transient;
//! * a failure is counted per event id; at `POISON_MAX_FAILURES` (3) the event goes to the DLQ and the offset
//!   advances; a PERMANENT SMTP rejection dead-letters on the first failure; deletion notices additionally
//!   record `attempts` / `last_error` (address-scrubbed, 200 chars) and `state='failed'` in `email_consumed`;
//! * events with nothing actionable (no address, invalid address, empty message) are marked 'sent' (handled).
//!
//! The claim key is `inviteId or userId or ownerUserId or recipientUserId`, else the event id (the
//! `recipient_id` column is overloaded: D-02 evidence). The claim uses the slim Kafka event; each handler's
//! `_mark_sent` key comes from the (possibly fetched) payload, exactly like legacy.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_kafka::consumer::Consumer;
use bliss_kafka::stuck::StuckTracker;
use serde_json::Value;

use crate::config::Settings;
use crate::dlq::worker_dlq_envelope;
use crate::health::Heartbeats;
use crate::kafka_loop::{
    BatchSource, KafkaParams, RETRY_BACKOFF, by_partition, commit_batch, reconnect_delay, seek_back,
};
use crate::logsafe::{is_valid_email, recipient_ref, redact_email_addresses};
use crate::metrics::static_str;
use crate::ports::{
    ClaimOutcome, DlqSink, EmailStore, Identity, MailError, MailRequest, Mailer, StoreError,
    TimeOps,
};
use crate::pyval::{
    Event, first_truthy, get_str_or, get_str_truthy_or, py_str, take_chars, truthy_opt,
};
use crate::stop::Stop;
use crate::templates::{
    render_email_verification_email, render_invite_email, render_org_delete_notice_email,
    render_password_reset_email, render_support_request_email,
};
use crate::templates_billing::{BillingWhen, WHEN_FIELDS, render_billing_notice_email};

pub const INVITE_CREATED: &str = "invite.created";
pub const PASSWORD_RESET_REQUESTED: &str = "password.reset.requested";
pub const EMAIL_VERIFICATION_REQUESTED: &str = "email.verification.requested";
pub const SUPPORT_REQUESTED: &str = "support.requested";
pub const ORG_DELETE_REQUESTED: &str = "org.delete_requested";
pub const ORG_DELETE_CANCELLED: &str = "org.delete_cancelled";
pub const ORG_DELETE_EXPIRING: &str = "org.delete_expiring";
pub const ORG_NOTICE_TYPES: [&str; 3] = [
    ORG_DELETE_REQUESTED,
    ORG_DELETE_CANCELLED,
    ORG_DELETE_EXPIRING,
];
pub const BILLING_NOTICE: &str = "billing.notice";
/// Fallback only: auth-svc always sets `recipient` on the event itself.
pub const SUPPORT_REQUEST_RECIPIENT: &str = "siddhant.shende@consultrnr.com";

fn is_handled_type(t: &str) -> bool {
    matches!(
        t,
        INVITE_CREATED
            | PASSWORD_RESET_REQUESTED
            | EMAIL_VERIFICATION_REQUESTED
            | SUPPORT_REQUESTED
            | BILLING_NOTICE
    ) || ORG_NOTICE_TYPES.contains(&t)
}

/// A handler failure. `permanent` = a permanent SMTP rejection (dead-letter on the first failure).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandlerError {
    pub message: String,
    pub permanent: bool,
}

impl HandlerError {
    pub fn transient(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            permanent: false,
        }
    }
}

impl From<MailError> for HandlerError {
    fn from(e: MailError) -> Self {
        Self {
            message: e.message,
            permanent: e.permanent,
        }
    }
}

impl From<StoreError> for HandlerError {
    fn from(e: StoreError) -> Self {
        Self::transient(e.0)
    }
}

pub struct EmailWorker {
    settings: Arc<Settings>,
    store: Arc<dyn EmailStore>,
    time: Arc<dyn TimeOps>,
    mailer: Arc<dyn Mailer>,
    identity: Arc<dyn Identity>,
    dlq: Arc<dyn DlqSink>,
    heartbeats: Heartbeats,
    /// Consecutive failure count per event id; poison messages are routed to the DLQ.
    failures: Mutex<HashMap<String, u32>>,
}

impl EmailWorker {
    pub fn new(
        settings: Arc<Settings>,
        store: Arc<dyn EmailStore>,
        time: Arc<dyn TimeOps>,
        mailer: Arc<dyn Mailer>,
        identity: Arc<dyn Identity>,
        dlq: Arc<dyn DlqSink>,
        heartbeats: Heartbeats,
    ) -> Self {
        Self {
            settings,
            store,
            time,
            mailer,
            identity,
            dlq,
            heartbeats,
            failures: Mutex::new(HashMap::new()),
        }
    }

    // ---- consumer lifecycle -----------------------------------------------------------------------------------

    pub async fn run(&self, kafka: KafkaParams, stop: Stop) {
        let s = &self.settings;
        tracing::info!(topic = %s.auth_topic, group = %s.consumer_group, smtp = %format!("{}:{}", s.smtp_host, s.smtp_port), "starting");
        // ONE tracker across reconnects; zeroed only on a deliberate stop.
        let mut stuck = StuckTracker::new("email-worker", static_str(&s.consumer_group));
        let mut attempt = 0u32;
        while !stop.is_stopped() {
            let consumer = match Consumer::new(
                &kafka.brokers,
                &s.consumer_group,
                &[s.auth_topic.as_str()],
                kafka.security.clone(),
            ) {
                Ok(c) => c,
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay = reconnect_delay(Duration::from_secs(1), attempt);
                    tracing::warn!(attempt, next_delay_s = delay.as_secs_f64(), error = %error, "kafka_connect_retry");
                    stop.sleep_or_stop(delay).await;
                    continue;
                }
            };
            attempt = 0;
            tracing::info!(topic = %s.auth_topic, "ready");
            if let Err(error) = self.consume_loop(&consumer, &mut stuck, &stop).await {
                tracing::warn!(error = %error, "consume_loop_error_reconnecting");
            }
        }
        stuck.on_shutdown();
        tracing::info!("stopped");
    }

    pub async fn consume_loop(
        &self,
        source: &dyn BatchSource,
        stuck: &mut StuckTracker,
        stop: &Stop,
    ) -> Result<(), String> {
        while !stop.is_stopped() {
            let batch = source.fetch().await?;
            stuck.on_batch_fetched(&batch);
            let handled = !batch.is_empty();
            let parts = by_partition(&batch);
            let mut ok = true;
            for (_, messages) in &parts {
                for m in messages {
                    let payload = m.payload.as_deref().unwrap_or(&[]);
                    if !self.handle_message(payload).await {
                        // A transient failure below the poison threshold: do NOT advance the offset.
                        ok = false;
                    }
                }
            }
            if handled && ok {
                let topics = commit_batch(source, &parts)?;
                stuck.on_commit(topics.iter().map(String::as_str));
            } else if handled {
                // Not committing is not enough: the fetch position has moved. Seek back to make the retry real.
                seek_back(source, &parts);
                stop.sleep_or_stop(RETRY_BACKOFF).await;
            }
            if stop.is_stopped() {
                break;
            }
            self.heartbeats.record("invite");
        }
        Ok(())
    }

    // ---- one event ----------------------------------------------------------------------------------------------

    /// Process one event. `true` = the offset may advance; `false` = a transient failure, the batch must not be
    /// committed.
    pub async fn handle_message(&self, raw: &[u8]) -> bool {
        let Ok(Value::Object(mut event)) = serde_json::from_slice::<Value>(raw) else {
            // Bad JSON or not an object: skipped.
            tracing::warn!("bad_json_skipped");
            return true;
        };
        let event_type = match event.get("type").and_then(Value::as_str) {
            Some(t) if is_handled_type(t) => t.to_owned(),
            _ => return true,
        };
        let Some(event_id_v) = event.get("eventId").filter(|v| crate::pyval::truthy(v)) else {
            tracing::warn!(r#type = %event_type, "missing_event_id_skipped");
            return true;
        };
        let event_id = py_str(event_id_v);
        // inviteId for invites, userId for reset/verify, ... read from the (possibly still slim) event: also the
        // CLAIM key; an event lacking all of them falls back to the event id.
        let recipient_key = first_truthy(
            &event,
            &["inviteId", "userId", "ownerUserId", "recipientUserId"],
        );
        let claim_recipient_id = recipient_key.clone().unwrap_or_else(|| event_id.clone());

        match self
            .store
            .worker_claim(event_id.clone(), claim_recipient_id)
            .await
        {
            // The DB could not tell us whether this was already sent. NOT a duplicate: committing here would
            // lose the email over a transient blip. Not counted toward the poison threshold either.
            ClaimOutcome::Error => return false,
            ClaimOutcome::Duplicate => {
                tracing::info!(event_id = %event_id, "duplicate_skipped");
                return true;
            }
            ClaimOutcome::Claimed => {}
        }

        let outcome = self
            .fetch_and_send(&mut event, &event_type, &event_id, recipient_key)
            .await;
        match outcome {
            Ok(Settled::Handled) => {
                self.forget_failures(&event_id);
                true
            }
            Ok(Settled::Gone) => true,
            Err(e) => {
                let max = if e.permanent { Some(1) } else { None };
                self.on_failure(&event_id, &event, &e.message, max).await
            }
        }
    }

    async fn fetch_and_send(
        &self,
        event: &mut Event,
        event_type: &str,
        event_id: &str,
        recipient_key: Option<String>,
    ) -> Result<Settled, HandlerError> {
        if let Some(outbox_id) = event
            .get("outboxId")
            .filter(|v| crate::pyval::truthy(v))
            .map(py_str)
        {
            // The raw secret never travels over Kafka: this is the only place it reaches this process.
            match self.identity.fetch_outbox_event(outbox_id).await {
                Err(message) => return Err(HandlerError::transient(message)),
                Ok(None) => {
                    // Permanent: the row is gone or already redacted. Nothing to retry: mark handled.
                    tracing::warn!(event_id = %event_id, r#type = %event_type, "outbox_event_gone_skipped");
                    self.mark_sent(event_id, recipient_key).await;
                    return Ok(Settled::Gone);
                }
                Ok(Some(Value::Object(fetched))) => *event = fetched,
                Ok(Some(_)) => {
                    return Err(HandlerError::transient("outbox payload is not an object"));
                }
            }
        }
        match event_type {
            INVITE_CREATED => self.send_invite(event).await?,
            PASSWORD_RESET_REQUESTED => self.send_password_reset(event).await?,
            SUPPORT_REQUESTED => self.send_support_request(event).await?,
            BILLING_NOTICE => self.send_billing_notice(event).await?,
            t if ORG_NOTICE_TYPES.contains(&t) => self.send_org_delete_notice(event, t).await?,
            _ => self.send_email_verification(event).await?, // EMAIL_VERIFICATION_REQUESTED
        }
        Ok(Settled::Handled)
    }

    fn forget_failures(&self, event_id: &str) {
        if let Ok(mut f) = self.failures.lock() {
            f.remove(event_id);
        }
    }

    fn support(&self) -> &str {
        &self.settings.support_contact_email
    }

    fn product_mail(&self, to: String, subject: String, text: String, html: String) -> MailRequest {
        MailRequest {
            to,
            subject,
            text_body: text,
            html_body: html,
            from_name: "BlissWork".to_owned(),
            reply_to: self.settings.support_contact_email.clone(),
            ..MailRequest::default()
        }
    }

    // ---- handlers ------------------------------------------------------------------------------------------------

    async fn send_invite(&self, event: &Event) -> Result<(), HandlerError> {
        let event_id = get_str_or(event, "eventId", "None");
        let invite_id = first_truthy(event, &["inviteId"]);
        let email = event.get("email");
        if !truthy_opt(email) || !truthy_opt(event.get("inviteUrl")) {
            tracing::warn!(event_id = %event_id, has_email = truthy_opt(email), has_url = truthy_opt(event.get("inviteUrl")), "incomplete_invite_skipped");
            self.mark_sent(&event_id, invite_id).await;
            return Ok(());
        }
        let email = email.map(py_str).unwrap_or_default();
        // Invalid recipients are rejected by SMTP and would retry forever: skip (mark sent) instead.
        if !is_valid_email(&email) {
            tracing::warn!(event_id = %event_id, recipient_ref = %recipient_ref(&email), "invite_invalid_email_skipped");
            self.mark_sent(&event_id, invite_id).await;
            return Ok(());
        }
        let org_name = get_str_or(event, "orgName", "your team");
        let (text, html) = render_invite_email(
            &org_name,
            &get_str_or(event, "invitedByUsername", "A teammate"),
            &get_str_or(event, "inviteUrl", ""),
            &get_str_or(event, "expiresAt", ""),
            self.support(),
        );
        let subject = format!("You're invited to {org_name} on BlissWork");
        self.mailer
            .send(self.product_mail(email.clone(), subject, text, html))
            .await?;
        // The durable dedup-row write happens only after a successful send.
        self.mark_sent(&event_id, invite_id.clone()).await;
        tracing::info!(event_id = %event_id, invite_id = ?invite_id, recipient_ref = %recipient_ref(&email), org_name = %org_name, "invite_email_sent");
        Ok(())
    }

    async fn send_password_reset(&self, event: &Event) -> Result<(), HandlerError> {
        let event_id = get_str_or(event, "eventId", "None");
        let user_id = first_truthy(event, &["userId"]);
        let email = event.get("email");
        if !truthy_opt(email) || !truthy_opt(event.get("resetUrl")) {
            tracing::warn!(event_id = %event_id, has_email = truthy_opt(email), has_url = truthy_opt(event.get("resetUrl")), "incomplete_reset_skipped");
            self.mark_sent(&event_id, user_id).await;
            return Ok(());
        }
        let email = email.map(py_str).unwrap_or_default();
        if !is_valid_email(&email) {
            tracing::warn!(event_id = %event_id, recipient_ref = %recipient_ref(&email), "reset_invalid_email_skipped");
            self.mark_sent(&event_id, user_id).await;
            return Ok(());
        }
        let (text, html) = render_password_reset_email(
            &get_str_or(event, "resetUrl", ""),
            &get_str_or(event, "expiresAt", ""),
            self.support(),
        );
        self.mailer
            .send(self.product_mail(
                email.clone(),
                "Reset your BlissWork password".into(),
                text,
                html,
            ))
            .await?;
        self.mark_sent(&event_id, user_id).await;
        tracing::info!(event_id = %event_id, recipient_ref = %recipient_ref(&email), "password_reset_email_sent");
        Ok(())
    }

    async fn send_email_verification(&self, event: &Event) -> Result<(), HandlerError> {
        let event_id = get_str_or(event, "eventId", "None");
        let user_id = first_truthy(event, &["userId"]);
        let email = event.get("email");
        if !truthy_opt(email) || !truthy_opt(event.get("verifyUrl")) {
            tracing::warn!(event_id = %event_id, has_email = truthy_opt(email), has_url = truthy_opt(event.get("verifyUrl")), "incomplete_verification_skipped");
            self.mark_sent(&event_id, user_id).await;
            return Ok(());
        }
        let email = email.map(py_str).unwrap_or_default();
        if !is_valid_email(&email) {
            tracing::warn!(event_id = %event_id, recipient_ref = %recipient_ref(&email), "verification_invalid_email_skipped");
            self.mark_sent(&event_id, user_id).await;
            return Ok(());
        }
        let (text, html) = render_email_verification_email(
            &get_str_or(event, "verifyUrl", ""),
            &get_str_or(event, "expiresAt", ""),
            self.support(),
        );
        self.mailer
            .send(self.product_mail(
                email.clone(),
                "Verify your BlissWork email".into(),
                text,
                html,
            ))
            .await?;
        self.mark_sent(&event_id, user_id).await;
        tracing::info!(event_id = %event_id, recipient_ref = %recipient_ref(&email), "verification_email_sent");
        Ok(())
    }

    /// A Support-form submission to the fixed support inbox, Reply-To the submitter's verified address when
    /// auth-svc supplied one.
    async fn send_support_request(&self, event: &Event) -> Result<(), HandlerError> {
        let event_id = get_str_or(event, "eventId", "None");
        let user_id = first_truthy(event, &["userId"]);
        let recipient = get_str_truthy_or(event, "recipient", SUPPORT_REQUEST_RECIPIENT);
        if !truthy_opt(event.get("message")) {
            tracing::warn!(event_id = %event_id, "incomplete_support_request_skipped");
            self.mark_sent(&event_id, user_id).await;
            return Ok(());
        }
        let mut reply_to = get_str_truthy_or(event, "replyTo", "");
        if !reply_to.is_empty() && !is_valid_email(&reply_to) {
            reply_to.clear();
        }
        let (text, html) = render_support_request_email(
            &get_str_or(event, "username", "a BlissWork user"),
            &get_str_or(event, "orgId", ""),
            &get_str_or(event, "message", ""),
        );
        let mut req = self.product_mail(recipient, "BlissWork support request".into(), text, html);
        req.reply_to = reply_to;
        self.mailer.send(req).await?;
        self.mark_sent(&event_id, user_id).await;
        tracing::info!(event_id = %event_id, "support_request_email_sent");
        Ok(())
    }

    /// Email the Owner about their organization's scheduled deletion. A transient SMTP failure raises
    /// (redelivered); no usable address is permanent: marked handled (the in-app notice still reaches admins).
    async fn send_org_delete_notice(
        &self,
        event: &Event,
        event_type: &str,
    ) -> Result<(), HandlerError> {
        let event_id = get_str_or(event, "eventId", "None");
        let owner_id = first_truthy(event, &["ownerUserId"]);
        let email = event.get("ownerEmail");
        let email_s = email.map(py_str).unwrap_or_default();
        if !truthy_opt(email) || !is_valid_email(&email_s) {
            tracing::warn!(event_id = %event_id, r#type = %event_type, has_owner = owner_id.is_some(), "org_notice_no_recipient");
            self.mark_sent(&event_id, owner_id).await;
            return Ok(());
        }
        let purge_after = get_str_truthy_or(event, "purgeAfter", "");
        let when = if purge_after.is_empty() {
            "the end of the grace period".to_owned()
        } else {
            self.format_when(&purge_after).await?
        };
        let (text, html) = render_org_delete_notice_email(
            event_type,
            &get_str_truthy_or(event, "orgName", "your organization"),
            &when,
            &self.settings.web_origin,
            self.support(),
        );
        let subject = match event_type {
            ORG_DELETE_REQUESTED => "Your BlissWork organization is scheduled for deletion",
            ORG_DELETE_CANCELLED => "Your BlissWork organization will not be deleted",
            _ => "Your BlissWork organization will be deleted soon",
        };
        self.mailer
            .send(self.product_mail(email_s.clone(), subject.into(), text, html))
            .await?;
        self.mark_sent(&event_id, owner_id).await;
        tracing::info!(event_id = %event_id, r#type = %event_type, recipient_ref = %recipient_ref(&email_s), "org_notice_email_sent");
        Ok(())
    }

    /// One owner/admin (or the platform owner) subscription notice. Same posture as the deletion notices.
    async fn send_billing_notice(&self, event: &Event) -> Result<(), HandlerError> {
        let event_id = get_str_or(event, "eventId", "None");
        let recipient_id = first_truthy(event, &["recipientUserId"]);
        let email = event.get("recipientEmail");
        let email_s = email.map(py_str).unwrap_or_default();
        if !truthy_opt(email) || !is_valid_email(&email_s) {
            tracing::warn!(event_id = %event_id, kind = ?event.get("kind"), "billing_notice_no_recipient");
            self.mark_sent(&event_id, recipient_id).await;
            return Ok(());
        }
        let mut dates: Vec<String> = Vec::with_capacity(4);
        for (key, default) in WHEN_FIELDS {
            match event.get(key) {
                Some(v) if crate::pyval::truthy(v) => {
                    dates.push(self.format_when(&py_str(v)).await?)
                }
                _ => dates.push(default.to_owned()),
            }
        }
        let whens = BillingWhen {
            end: dates[0].clone(),
            trial_end: dates[1].clone(),
            suspend: dates[2].clone(),
            delete: dates[3].clone(),
        };
        let (subject, text, html) = render_billing_notice_email(
            &get_str_truthy_or(event, "kind", ""),
            &get_str_truthy_or(event, "orgName", ""),
            event,
            &whens,
            &self.settings.web_origin,
            self.support(),
        );
        self.mailer
            .send(self.product_mail(email_s.clone(), subject, text, html))
            .await?;
        self.mark_sent(&event_id, recipient_id).await;
        tracing::info!(event_id = %event_id, kind = ?event.get("kind"), recipient_ref = %recipient_ref(&email_s), "billing_notice_email_sent");
        Ok(())
    }

    /// `_format_when` through PostgreSQL: an unparseable value is returned unchanged; a database failure is a
    /// transient failure of the event.
    async fn format_when(&self, iso: &str) -> Result<String, HandlerError> {
        match self.time.format_when(iso.to_owned()).await {
            Ok(Some(s)) => Ok(s),
            Ok(None) => Ok(iso.to_owned()),
            Err(e) => Err(HandlerError::transient(e.0)),
        }
    }

    // ---- failure accounting -------------------------------------------------------------------------------------

    /// Delivery status for deletion notices: count the attempt, remember the error CLASS (address-scrubbed),
    /// mark the row 'failed' once dead-lettered. Best effort: bookkeeping must never mask the failure it
    /// describes.
    async fn record_notice_outcome(&self, event: &Event, error: &str, failed: bool) {
        let is_notice = event
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| ORG_NOTICE_TYPES.contains(&t));
        if !is_notice {
            return;
        }
        let event_id = get_str_or(event, "eventId", "None");
        let recipient = first_truthy(event, &["ownerUserId"]).unwrap_or_else(|| event_id.clone());
        let scrubbed = take_chars(&redact_email_addresses(error), 200);
        let scrubbed = if error.is_empty() {
            None
        } else {
            Some(scrubbed)
        };
        if let Err(e) = self
            .store
            .record_notice_outcome(event_id.clone(), recipient, failed, scrubbed)
            .await
        {
            tracing::error!(event_id = %event_id, error = %e, "notice_status_write_failed");
        }
    }

    /// Count consecutive failures; route poison messages to the DLQ. `false` below the threshold (the offset is
    /// left uncommitted and Kafka redelivers); `true` at/after it (DLQ published, the offset advances).
    pub async fn on_failure(
        &self,
        event_id: &str,
        event: &Event,
        error: &str,
        max_failures: Option<u32>,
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
        tracing::error!(event_id = %event_id, attempt = n, error = %redact_email_addresses(error), "invite_email_failed");
        let cap = max_failures
            .filter(|m| *m != 0)
            .map_or(self.settings.poison_max_failures, i64::from);
        let dead = i64::from(n) >= cap;
        self.record_notice_outcome(event, error, dead).await;
        if dead {
            if event
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| ORG_NOTICE_TYPES.contains(&t))
            {
                tracing::error!(event_id = %event_id, r#type = ?event.get("type"), "org_notice_dead_lettered");
            }
            self.to_dlq(event, error).await;
            self.forget_failures(event_id);
            return true;
        }
        false
    }

    async fn to_dlq(&self, event: &Event, error: &str) {
        // `event` may be the FETCHED payload; the raw secret fields are stripped before it reaches Kafka.
        let key = get_str_or(event, "eventId", "");
        match self
            .dlq
            .publish(key, worker_dlq_envelope(event, error))
            .await
        {
            Ok(()) => {
                tracing::warn!(event_id = ?event.get("eventId"), topic = %self.settings.dlq_topic, "invite_routed_to_dlq")
            }
            // DLQ is best-effort (legacy): the offset still advances.
            Err(e) => {
                tracing::error!(event_id = ?event.get("eventId"), error = %e, "dlq_publish_failed")
            }
        }
    }

    // ---- durable dedup ------------------------------------------------------------------------------------------

    /// Write the durable dedup row: 3 attempts, 0.5 s then 1 s apart. `false` (logged) rather than raising: the
    /// crash window this cannot close is unavoidable without a distributed transaction across SMTP and
    /// Postgres.
    async fn mark_sent(&self, event_id: &str, recipient_key: Option<String>) -> bool {
        // email_consumed.recipient_id is uuid NOT NULL: key on the event's own uuid when it names no recipient.
        let recipient = recipient_key.unwrap_or_else(|| event_id.to_owned());
        for attempt in 0..3u32 {
            match self
                .store
                .worker_mark_sent(event_id.to_owned(), recipient.clone())
                .await
            {
                Ok(()) => return true,
                Err(e) => {
                    if attempt == 2 {
                        tracing::error!(event_id = %event_id, error = %e, "mark_sent_failed");
                        return false;
                    }
                    tokio::time::sleep(Duration::from_millis(500 * (1u64 << attempt))).await;
                }
            }
        }
        false
    }
}

enum Settled {
    Handled,
    Gone,
}
