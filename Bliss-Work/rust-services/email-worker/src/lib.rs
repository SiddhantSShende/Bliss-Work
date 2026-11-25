//! email-worker: the Rust port of `services/email-worker` (Python).
//!
//! Two Kafka consumers in one process, exactly like the legacy `python -m app`:
//!
//! * [`worker::EmailWorker`]: `auth.events` (group `email-worker`) -> invite / password reset / email
//!   verification / support request / Owner deletion notices / billing notices -> SMTP.
//! * [`relay::RelayConsumer`]: `messaging.events.v1` + `task.events.v1` (group `email-worker-relay`) ->
//!   offline-only notification mail, plus `mail.outbound` (a member's own mail relayed to an external address,
//!   optionally through the author's connected mailbox via integrations-svc).
//!
//! Every external dependency sits behind a trait in [`ports`] (database repository, SMTP transport, auth-svc,
//! messaging-svc, integrations-svc, Redis presence, DLQ, time), so the decision logic is unit-testable and the
//! D-02-dependent data access is one replaceable module ([`pg_store`]).
//!
//! STATUS: written without a compiler; never compiled or executed.

pub mod attachments;
pub mod clients;
pub mod config;
pub mod dlq;
pub mod health;
pub mod kafka_loop;
pub mod logsafe;
pub mod mail;
pub mod metrics;
pub mod pg_store;
pub mod ports;
pub mod presence;
pub mod pyval;
pub mod relay;
pub mod resilience;
pub mod runtime;
pub mod stop;
pub mod templates;
pub mod templates_billing;
pub mod worker;

#[cfg(test)]
pub mod testkit;

#[cfg(feature = "smtp-lettre")]
pub mod lettre_transport;
