//! Calls, slice (c): the two background sweepers of `api/calls_sweepers.go` and the shared `endedCallSideEffects`.
//!
//! * call sweeper, every 30 s: due SCHEDULED calls start (`call.started` + `call.ring`), overdue calls end, a LIVE call ten minutes from its
//!   scheduled end is told once per end time (`call.ending_soon`), hostless calls end after the
//!   10 s host grace, abandoned calls (empty for 12 h, no end time) end, empty ad-hoc conferences end after 10 s;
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
    TYPE_CALL_ENDING_SOON, TYPE_CALL_MISSED, TYPE_CALL_NO_ANSWER, TYPE_CALL_RING, TYPE_CALL_STARTED,
};
use crate::livekit::LiveKit;
use crate::slog;
use crate::store::Store;
use crate::store::calls::CallDto;
use crate::store::calls_sweep::{
    ABANDONED_CALL_AFTER_SECONDS, CONFERENCE_EMPTY_GRACE_PERIOD_SECONDS, DUE_SWEEP_LIMIT,
    ENDING_WARN_WINDOW_SECONDS, ExpiredRing, HOST_GRACE_PERIOD_SECONDS, OVERDUE_SWEEP_LIMIT,
    RING_EXPIRY_SWEEP_LIMIT,
};
use crate::store::calls_write::CallNotice;

pub const CALL_SWEEP_INTERVAL: Duration = Duration::from_secs(30);
pub const RING_SWEEP_INTERVAL: Duration = Duration::from_secs(2);

/// `endedCallSideEffects`: the `call.ended` event, then closing the SFU room (recording stop is a no-op: recordings stay refused).
pub async fn ended_effects(store: &Store, livekit: Option<&LiveKit>, call: &CallDto, actor: &str) {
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
                ended_effects(store, livekit, &call, "").await;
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
        Err(error) => warn("call sweep failed", "overdue", &error),
    }

    // "10 minutes left". After the overdue sweep so a call that has just ended is never warned, and before the hostless/abandoned
    // rules, which are about calls that are already being closed for other reasons.
    warn_ending_soon(store).await;

    // A failure in the three rules below ends the sweep (Go returns), the next tick retries.
    match store
        .expire_hostless_calls(HOST_GRACE_PERIOD_SECONDS, OVERDUE_SWEEP_LIMIT)
        .await
    {
        Ok(hostless) => {
            for call in hostless {
                ended_effects(store, livekit, &call, "").await;
                slog::info(
                    "call ended: its host has been gone longer than the grace period",
                    &[
                        ("call_id", json!(call.id)),
                        ("kind", json!(call.kind)),
                        ("grace", json!(format!("{HOST_GRACE_PERIOD_SECONDS}s"))),
                    ],
                );
            }
        }
        Err(error) => return warn("call sweep failed", "hostless", &error),
    }
    match store
        .expire_abandoned_calls(ABANDONED_CALL_AFTER_SECONDS, OVERDUE_SWEEP_LIMIT)
        .await
    {
        Ok(abandoned) => {
            for call in abandoned {
                ended_effects(store, livekit, &call, "").await;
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
        Err(error) => return warn("call sweep failed", "abandoned", &error),
    }
    match store
        .expire_empty_conferences(CONFERENCE_EMPTY_GRACE_PERIOD_SECONDS, OVERDUE_SWEEP_LIMIT)
        .await
    {
        Ok(emptied) => {
            for call in emptied {
                ended_effects(store, livekit, &call, "").await;
                slog::info(
                    "call ended: an ad-hoc conference has had nobody in it longer than the grace period",
                    &[
                        ("call_id", json!(call.id)),
                        ("kind", json!(call.kind)),
                        (
                            "grace",
                            json!(format!("{CONFERENCE_EMPTY_GRACE_PERIOD_SECONDS}s")),
                        ),
                    ],
                );
            }
        }
        Err(error) => warn("call sweep failed", "empty_conference", &error),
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
        ended_effects(store, livekit, ended, "").await;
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
}
