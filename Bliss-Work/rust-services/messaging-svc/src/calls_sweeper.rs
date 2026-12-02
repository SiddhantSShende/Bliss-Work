//! Calls, slice (c): the two background sweepers of `api/calls_sweepers.go` and the shared `endedCallSideEffects`.
//!
//! * call sweeper, every 30 s: due SCHEDULED calls start (`call.started` + `call.ring`), overdue calls end, a LIVE call ten minutes from its
//!   scheduled end is told once per end time (`call.ending_soon`), a 1:1 whose other side is gone ends after the 10 s host grace,
//!   abandoned calls (empty for 12 h, no end time) end, and a group call (meeting, channel call, conference) that has had nobody
//!   connected for the reconnect grace (`CALL_RECONNECT_GRACE_SECONDS`, default 90 s) ends as empty;
//! * ring sweeper, every 2 s: unanswered rings become `missed` (`call.no_answer` to the inviter, `call.missed` to the invitee); the only
//!   unanswered ring of a 1:1 ends the call.
//!
//! Both run in EVERY replica on purpose: the store claims rows `FOR UPDATE SKIP LOCKED`, so duplicating the timer buys availability, not work.
//!
//! Lifecycle: each loop owns a `tokio::time::interval_at` (first tick one period after start, a slow sweep skips ticks like Go's `Ticker`),
//! stops at the shutdown signal AFTER the sweep in flight finishes, and its `JoinHandle` is awaited by `main`. A sweep error is logged and the
//! loop continues. The Kafka `StuckTracker` does not apply: it measures consumer batches, and the Go sweepers have no equivalent.
//!
//! The first step, `TopUpDueSeries`, runs only when a time-zone resolver is configured (recurrence needs one; owner decision D-T1).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use serde_json::json;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use uuid::Uuid;

use crate::events::{
    TYPE_CALL_ENDING_SOON, TYPE_CALL_MISSED, TYPE_CALL_NO_ANSWER, TYPE_CALL_RING,
    TYPE_CALL_SHARE_STOPPED, TYPE_CALL_STARTED,
};
use crate::livekit::{LiveKit, ParticipantLister};
use crate::slog;
use crate::store::Store;
use crate::store::calls::CallDto;
use crate::store::calls_sweep::{
    ABANDONED_CALL_AFTER_SECONDS, DUE_SWEEP_LIMIT, ENDING_WARN_WINDOW_SECONDS, ExpiredRing,
    HOST_GRACE_PERIOD_SECONDS, OVERDUE_SWEEP_LIMIT, RECONCILE_CANDIDATE_LIMIT,
    RING_EXPIRY_SWEEP_LIMIT, presence_reconcile_enabled, reconnect_grace_seconds,
};
use crate::store::calls_write::CallNotice;

pub const CALL_SWEEP_INTERVAL: Duration = Duration::from_secs(30);
pub const RING_SWEEP_INTERVAL: Duration = Duration::from_secs(2);

/// The bounded termination-reason taxonomy (`metrics.EndReason*` in Go). One per lifecycle rule.
pub mod end_reason {
    pub const HOST_ENDED: &str = "host_ended";
    pub const HOST_LEFT: &str = "host_left";
    pub const DECLINED: &str = "declined";
    pub const SCHEDULED_END: &str = "scheduled_end";
    pub const ONE_TO_ONE_GONE: &str = "one_to_one_gone";
    pub const ABANDONED: &str = "abandoned";
    pub const EMPTY: &str = "empty";
    pub const ROOM_FINISHED: &str = "room_finished";
    pub const RING_UNANSWERED: &str = "ring_unanswered";
}

/// Reasons nobody asked for - a rule fired, rather than a host acting or the schedule running out
/// (`metrics::UNEXPECTED_END_REASONS`, the one list the pre-registration and the Go contract check share).
fn is_unexpected(reason: &str) -> bool {
    crate::metrics::UNEXPECTED_END_REASONS.contains(&reason)
}

/// The counters of one ENDED transition: every ending under its reason, and the ones nobody asked for also as unexpected.
pub fn count_termination(call_type: &'static str, reason: &'static str) {
    metrics::counter!("messaging_meetings_terminated_total", "call_type" => call_type, "reason" => reason).increment(1);
    if is_unexpected(reason) {
        metrics::counter!("messaging_meetings_terminated_unexpectedly_total", "call_type" => call_type, "reason" => reason).increment(1);
    }
}

/// Counts and logs one ENDED transition. Called by the replica that actually performed it (the store returns a call only to its one
/// winner), so neither the counters nor the log line double-count across replicas. Identifiers and states only.
pub fn record_call_ended(call: &CallDto, reason: &'static str) {
    count_termination(crate::store::calls::call_type_for(&call.kind), reason);
    slog::info(
        "call lifecycle transition",
        &[
            ("impl", json!("rust")),
            ("call_id", json!(call.id)),
            ("kind", json!(call.kind)),
            ("previous_state", json!("LIVE")),
            ("new_state", json!("ENDED")),
            ("termination_reason", json!(reason)),
            ("unexpected", json!(is_unexpected(reason))),
        ],
    );
}

/// One cleanup rule's outcome for a pass: ended N, or failed. A rule that found nothing is not counted.
fn sweep_decision(rule: &'static str, ended: usize, error: Option<&crate::apierror::StoreError>) {
    if let Some(error) = error {
        metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => rule, "outcome" => "error").increment(1);
        metrics::counter!("messaging_meeting_lifecycle_transition_failures_total", "rule" => rule)
            .increment(1);
        warn("call sweep failed", rule, error);
    } else if ended > 0 {
        metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => rule, "outcome" => "ended").increment(ended as u64);
    }
}

/// `endedCallSideEffects`: the `call.ended` event, then closing the SFU room (recording stop is a no-op: recordings stay refused).
/// `reason` is one of [`end_reason`]: every ending states why, so counters and the transition log cannot drift from the code paths.
pub async fn ended_effects(
    store: &Store,
    livekit: Option<&LiveKit>,
    call: &CallDto,
    actor: &str,
    reason: &'static str,
) {
    record_call_ended(call, reason);
    store.ended_call_notify(call, actor).await;
    if let (Some(livekit), Ok(id)) = (livekit, Uuid::parse_str(&call.id)) {
        livekit.close_room(id).await;
    }
}

fn warn(message: &str, rule: &str, error: &crate::apierror::StoreError) {
    slog::warn(
        message,
        &[("rule", json!(rule)), ("err", json!(error.to_string()))],
    );
}

/// `warnEndingSoon`: tell everyone currently in a call that it has ten minutes left. The claim makes it once per end time across
/// replicas; an emit that fails is un-claimed so the next tick retries it rather than losing the notice.
pub async fn warn_ending_soon(store: &Store) {
    let calls = match store
        .claim_ending_soon_calls(ENDING_WARN_WINDOW_SECONDS, OVERDUE_SWEEP_LIMIT)
        .await
    {
        Ok(calls) => calls,
        Err(error) => return warn("call sweep failed", "ending_soon", &error),
    };
    for call in calls {
        let notice = CallNotice {
            kind_type: TYPE_CALL_ENDING_SOON,
            ..CallNotice::default()
        };
        if let Err(error) = store.emit_call_lifecycle(&call, &notice).await {
            slog::warn(
                "call ending notice failed; will retry",
                &[
                    ("call_id", json!(call.id)),
                    ("err", json!(error.to_string())),
                ],
            );
            if let Ok(id) = Uuid::parse_str(&call.id)
                && let Err(release_error) = store.release_ending_warning(id).await
            {
                slog::warn(
                    "call ending notice could not be released",
                    &[
                        ("call_id", json!(call.id)),
                        ("err", json!(release_error.to_string())),
                    ],
                );
            }
            continue;
        }
        slog::info(
            "call ending soon notice sent",
            &[
                ("call_id", json!(call.id)),
                ("ends_at", json!(call.ends_at)),
            ],
        );
    }
}

/// `sweepOverdueCalls`.
pub async fn sweep_calls(store: &Store, livekit: Option<&LiveKit>) {
    // Step 0: keep recurring series written ahead. Needs the time-zone resolver (owner decision D-T1); skipped while it is unconfigured.
    if store.zones.is_configured() {
        match store
            .top_up_due_series(crate::store::calls_meetings::SERIES_SWEEP_LIMIT)
            .await
        {
            Ok(0) => {}
            Ok(advanced) => slog::info("meeting series topped up", &[("series", json!(advanced))]),
            Err(error) => warn("call sweep failed", "series", &error),
        }
    }

    match store.activate_due_calls(DUE_SWEEP_LIMIT).await {
        Ok(due) => {
            for activated in due {
                let call = &activated.call;
                store.notify_call(call, TYPE_CALL_STARTED, "").await;
                store
                    .ring_users(call, &activated.rung, TYPE_CALL_RING, &call.created_by)
                    .await;
                slog::info(
                    "call started: it reached its scheduled start",
                    &[
                        ("call_id", json!(call.id)),
                        ("kind", json!(call.kind)),
                        ("scheduled_at", json!(call.scheduled_at)),
                    ],
                );
            }
        }
        Err(error) => warn("call sweep failed", "due", &error),
    }

    match store.expire_overdue_calls(OVERDUE_SWEEP_LIMIT).await {
        Ok(overdue) => {
            for call in overdue {
                ended_effects(store, livekit, &call, "", end_reason::SCHEDULED_END).await;
                slog::info(
                    "call ended: it reached its scheduled end",
                    &[
                        ("call_id", json!(call.id)),
                        ("kind", json!(call.kind)),
                        ("ends_at", json!(call.ends_at)),
                    ],
                );
            }
        }
        Err(error) => sweep_decision("overdue", 0, Some(&error)),
    }

    // "10 minutes left". After the overdue sweep so a call that has just ended is never warned, and before the hostless/abandoned
    // rules, which are about calls that are already being closed for other reasons.
    warn_ending_soon(store).await;

    // Lost-webhook reconciliation, BEFORE the empty-call rule below so a phantom closed here is already counted as a departure when
    // that rule looks. It only ever closes roster rows; whether the call is then empty is still the next rule's decision, a full grace
    // later.
    if let Some(livekit) = livekit {
        reconcile_presence(store, livekit).await;
    }

    // A failure in one rule is logged and counted and the rules after it STILL RUN: returning here (as an earlier version did) let one
    // failing query silently switch off the empty-call and abandoned rules behind it for as long as it kept failing.
    match store
        .expire_hostless_calls(HOST_GRACE_PERIOD_SECONDS, OVERDUE_SWEEP_LIMIT)
        .await
    {
        Ok(hostless) => {
            sweep_decision("hostless", hostless.len(), None);
            for call in hostless {
                ended_effects(store, livekit, &call, "", end_reason::ONE_TO_ONE_GONE).await;
                slog::info(
                    "call ended: the other side of a 1:1 has been gone longer than the grace period",
                    &[
                        ("call_id", json!(call.id)),
                        ("kind", json!(call.kind)),
                        ("grace", json!(format!("{HOST_GRACE_PERIOD_SECONDS}s"))),
                    ],
                );
            }
        }
        Err(error) => sweep_decision("hostless", 0, Some(&error)),
    }
    match store
        .expire_abandoned_calls(ABANDONED_CALL_AFTER_SECONDS, OVERDUE_SWEEP_LIMIT)
        .await
    {
        Ok(abandoned) => {
            sweep_decision("abandoned", abandoned.len(), None);
            for call in abandoned {
                ended_effects(store, livekit, &call, "", end_reason::ABANDONED).await;
                slog::info(
                    "call ended: nobody has been in it, and it has no scheduled end",
                    &[
                        ("call_id", json!(call.id)),
                        ("kind", json!(call.kind)),
                        ("idle", json!("12h")),
                    ],
                );
            }
        }
        Err(error) => sweep_decision("abandoned", 0, Some(&error)),
    }
    let grace = reconnect_grace_seconds();
    match store.expire_empty_calls(grace, OVERDUE_SWEEP_LIMIT).await {
        Ok(emptied) => {
            sweep_decision("empty", emptied.len(), None);
            for call in emptied {
                ended_effects(store, livekit, &call, "", end_reason::EMPTY).await;
                slog::info(
                    "call ended: nobody has been connected to it longer than the reconnect grace period",
                    &[
                        ("call_id", json!(call.id)),
                        ("kind", json!(call.kind)),
                        ("grace", json!(format!("{grace}s"))),
                    ],
                );
            }
        }
        Err(error) => sweep_decision("empty", 0, Some(&error)),
    }
    match store.count_live_calls().await {
        Ok(n) => metrics::gauge!("messaging_active_meetings").set(n as f64),
        Err(error) => warn("call sweep failed", "active_gauge", &error),
    }
}

/// Bounds one `ListParticipants` call; a slow SFU must not stall the sweep.
const SFU_TIMEOUT: Duration = Duration::from_secs(5);

/// `reconcilePresence`: closes roster rows the SFU has stopped listing - see `Store::reconcile_presence` for the rules, which this only
/// drives. The one thing it adds is the discipline about the SFU: a listing that fails, for any reason, means NOTHING happens to that
/// call this pass. Not "nobody is here" - unknown.
pub async fn reconcile_presence<L: ParticipantLister>(store: &Store, lister: &L) {
    if !presence_reconcile_enabled() {
        return;
    }
    let ids = match store.reconcile_candidates(RECONCILE_CANDIDATE_LIMIT).await {
        Ok(ids) => ids,
        Err(error) => {
            metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "error").increment(1);
            metrics::counter!("messaging_meeting_lifecycle_transition_failures_total", "rule" => "reconcile").increment(1);
            return warn("call sweep failed", "reconcile", &error);
        }
    };
    let grace = reconnect_grace_seconds();
    for call in ids {
        let listed = match tokio::time::timeout(
            SFU_TIMEOUT,
            lister.list_participants(&call.to_string()),
        )
        .await
        {
            Ok(Ok(listed)) => listed,
            Ok(Err(error)) => {
                metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "sfu_error").increment(1);
                slog::warn(
                    "presence reconcile skipped: the SFU could not be asked",
                    &[
                        ("impl", json!("rust")),
                        ("call_id", json!(call.to_string())),
                        ("err", json!(error)),
                    ],
                );
                continue;
            }
            Err(_) => {
                metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "sfu_error").increment(1);
                slog::warn(
                    "presence reconcile skipped: the SFU did not answer in time",
                    &[
                        ("impl", json!("rust")),
                        ("call_id", json!(call.to_string())),
                    ],
                );
                continue;
            }
        };
        if listed.iter().any(|participant| !participant.known_state()) {
            metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "sfu_error").increment(1);
            slog::warn(
                "presence reconcile skipped: the SFU returned an unknown participant state",
                &[
                    ("impl", json!("rust")),
                    ("call_id", json!(call.to_string())),
                ],
            );
            continue;
        }
        let connected: std::collections::HashSet<String> = listed
            .iter()
            .filter(|p| p.connected())
            .map(|p| p.identity.to_ascii_lowercase())
            .collect();
        let result = match store.reconcile_presence(call, &connected, grace).await {
            Ok(result) => result,
            Err(error) => {
                metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "error").increment(1);
                metrics::counter!("messaging_meeting_lifecycle_transition_failures_total", "rule" => "reconcile").increment(1);
                warn("call sweep failed", "reconcile", &error);
                continue;
            }
        };
        if result.skipped {
            continue;
        }
        if result.marked > 0 {
            metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "marked").increment(result.marked as u64);
        }
        if result.confirmed > 0 {
            metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "confirmed").increment(result.confirmed as u64);
        }
        if result.marked > 0 || result.confirmed > 0 {
            slog::info(
                "presence reconcile observed",
                &[
                    ("impl", json!("rust")),
                    ("call_id", json!(call.to_string())),
                    ("marked_absent", json!(result.marked)),
                    ("confirmed_present", json!(result.confirmed)),
                    ("sfu_connected", json!(connected.len())),
                ],
            );
        }
        for closed in &result.closed {
            slog::info(
                "presence reconcile closed a phantom participant: the SFU has not listed them for the whole reconnect grace",
                &[
                    ("impl", json!("rust")),
                    ("call_id", json!(call.to_string())),
                    ("participant_id", json!(closed.user.to_string())),
                    ("grace", json!(format!("{grace}s"))),
                ],
            );
            if closed.was_sharing {
                store
                    .notify_share(call, TYPE_CALL_SHARE_STOPPED, &closed.user.to_string(), "")
                    .await;
            }
            store.notify_participant_left(call, closed.user).await;
        }
    }
}

/// `resolveExpiredRing`.
async fn resolve_expired_ring(store: &Store, livekit: Option<&LiveKit>, ring: ExpiredRing) {
    let call = match &ring.ended {
        Some(call) => call.clone(),
        None => match store.call_for_notify(ring.call_id).await {
            Ok(call) => call,
            Err(error) => {
                slog::warn(
                    "ring expiry notify failed",
                    &[
                        ("call", json!(ring.call_id.to_string())),
                        ("err", json!(error.to_string())),
                    ],
                );
                return;
            }
        },
    };
    if let Some(inviter) = ring.inviter {
        store
            .ring_users(
                &call,
                &[inviter],
                TYPE_CALL_NO_ANSWER,
                &ring.invitee.to_string(),
            )
            .await;
    }
    let inviter_text = ring.inviter.map(|id| id.to_string()).unwrap_or_default();
    store
        .ring_users(&call, &[ring.invitee], TYPE_CALL_MISSED, &inviter_text)
        .await;
    if let Some(ended) = &ring.ended {
        ended_effects(store, livekit, ended, "", end_reason::RING_UNANSWERED).await;
        slog::info(
            "call ended: the only ring on it went unanswered",
            &[
                ("call_id", json!(ring.call_id.to_string())),
                ("invitee", json!(ring.invitee.to_string())),
            ],
        );
    } else {
        slog::info(
            "call ring expired unanswered",
            &[
                ("call_id", json!(ring.call_id.to_string())),
                ("invitee", json!(ring.invitee.to_string())),
            ],
        );
    }
}

/// `sweepExpiredRings`.
pub async fn sweep_rings(store: &Store, livekit: Option<&LiveKit>) {
    match store
        .expire_ringing_invitations(RING_EXPIRY_SWEEP_LIMIT)
        .await
    {
        Ok(rings) => {
            for ring in rings {
                resolve_expired_ring(store, livekit, ring).await;
            }
        }
        Err(error) => slog::warn("ring sweep failed", &[("err", json!(error.to_string()))]),
    }
}

fn spawn_loop<F, Fut>(
    period: Duration,
    mut shutdown: watch::Receiver<bool>,
    mut sweep: F,
) -> JoinHandle<()>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send,
{
    tokio::spawn(async move {
        let mut ticker = interval_at(Instant::now() + period, period);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() { return; }
                }
                _ = ticker.tick() => {
                    if *shutdown.borrow() { return; }
                    sweep().await;
                }
            }
        }
    })
}

/// `RunCallSweeper`.
pub fn spawn_call_sweeper(
    store: Store,
    livekit: Option<LiveKit>,
    shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_loop(CALL_SWEEP_INTERVAL, shutdown, move || {
        let (store, livekit) = (store.clone(), livekit.clone());
        async move { sweep_calls(&store, livekit.as_ref()).await }
    })
}

/// `RunRingSweeper`.
pub fn spawn_ring_sweeper(
    store: Store,
    livekit: Option<LiveKit>,
    shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_loop(RING_SWEEP_INTERVAL, shutdown, move || {
        let (store, livekit) = (store.clone(), livekit.clone());
        async move { sweep_rings(&store, livekit.as_ref()).await }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_match_go() {
        assert_eq!(CALL_SWEEP_INTERVAL, Duration::from_secs(30));
        assert_eq!(RING_SWEEP_INTERVAL, Duration::from_secs(2));
    }

    /// Explicit actions and the schedule are expected endings; only the rules that fire on their own are "unexpected".
    #[test]
    fn only_automatic_rules_count_as_unexpected_terminations() {
        for reason in [
            end_reason::HOST_ENDED,
            end_reason::HOST_LEFT,
            end_reason::DECLINED,
            end_reason::SCHEDULED_END,
            end_reason::RING_UNANSWERED,
        ] {
            assert!(!is_unexpected(reason), "{reason}");
        }
        for reason in [
            end_reason::ONE_TO_ONE_GONE,
            end_reason::ABANDONED,
            end_reason::EMPTY,
            end_reason::ROOM_FINISHED,
        ] {
            assert!(is_unexpected(reason), "{reason}");
        }
    }

    /// The reasons declared in `end_reason` are exactly the label values pre-registered, in the same order of meaning.
    #[test]
    fn every_end_reason_is_a_registered_label_value() {
        for reason in [
            end_reason::HOST_ENDED,
            end_reason::HOST_LEFT,
            end_reason::DECLINED,
            end_reason::SCHEDULED_END,
            end_reason::ONE_TO_ONE_GONE,
            end_reason::ABANDONED,
            end_reason::EMPTY,
            end_reason::ROOM_FINISHED,
            end_reason::RING_UNANSWERED,
        ] {
            assert!(
                crate::metrics::ALL_END_REASONS.contains(&reason),
                "{reason} is not a registered reason"
            );
        }
        assert_eq!(crate::metrics::ALL_END_REASONS.len(), 9);
        for unexpected in crate::metrics::UNEXPECTED_END_REASONS {
            assert!(crate::metrics::ALL_END_REASONS.contains(&unexpected));
        }
    }

    /// The sweep tick must stay at most half the reconnect grace, or one tick could straddle the whole recovery window.
    #[test]
    fn sweep_tick_is_at_most_half_the_reconnect_grace() {
        let grace =
            Duration::from_secs(crate::store::calls_sweep::MEETING_RECONNECT_GRACE_SECONDS as u64);
        assert!(CALL_SWEEP_INTERVAL * 2 <= grace);
    }
}
