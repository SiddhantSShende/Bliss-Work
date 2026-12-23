//! The organisation's tracking switch applied to client-reported beacon events (audit MSA-08).
//!
//! SOURCE-ONLY: written without a Rust toolchain on this host, never compiled; compile and run
//! `cargo test -p telemetry-svc` (including `--test beacon`) before this ships. The Python twin is
//! `services/telemetry-svc/app/tracking.py`; keep the two in step.
//!
//! The rule (docs/TELEMETRY.md, "Organisation switch"):
//!
//! * Organisation tracking ON (the existing `tracking_settings.enabled`): every client-reported event is
//!   stored, exactly as before.
//! * Organisation tracking OFF: nothing new is stored from the client EXCEPT the security / audit records —
//!   category `security`, and the file open/download audit source (of which only the derived `file.*`
//!   security row is kept). That includes the Windows OS-capture events `app.focus` / `os.idle`: the action
//!   name decides, not the client-claimed category.
//! * If the switch cannot be read, the org counts as OFF (fail closed).
//!
//! There is no per-member consent record: capture is governed by the organisation's switch.

use bliss_db::Tx;
use uuid::Uuid;

use crate::activity::FILE_SECURITY_ACTIONS;
use crate::settings::load_settings;

/// The Windows OS-level capture actions (`activity-outbox.ts` `toWire`: kind `app` | `idle`).
pub const CAPTURE_ACTIONS: [&str; 2] = ["app.focus", "os.idle"];

/// What the server knows when a beacon arrives. `Default` is the fail-closed value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrackingState {
    pub org_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Store the event as offered.
    Store,
    /// Org tracking is off and this is the source of a file audit record: keep only its `file.*` security row.
    MirrorOnly,
    Drop,
}

/// What to do with ONE client-reported event. `category` must be the EFFECTIVE category (already clamped to
/// the set a client may claim), so an unknown value has already become `navigation`.
pub fn classify(action: &str, category: &str, state: TrackingState) -> Disposition {
    if state.org_enabled {
        return Disposition::Store;
    }
    if CAPTURE_ACTIONS.contains(&action) {
        return Disposition::Drop;
    }
    if category == "security" {
        return Disposition::Store;
    }
    if FILE_SECURITY_ACTIONS
        .iter()
        .any(|(offered, _)| *offered == action)
    {
        return Disposition::MirrorOnly;
    }
    Disposition::Drop
}

/// The org switch, read NOW and never cached, so a switch-off applies to the very next request. The lookup
/// runs inside its own SAVEPOINT so a failed statement does not poison the beacon's transaction; any failure
/// is fail-closed (the org counts as OFF).
pub async fn load_state(tx: &mut Tx, org: Uuid) -> TrackingState {
    if sqlx::query("SAVEPOINT tracking_state")
        .execute(tx.conn())
        .await
        .is_err()
    {
        tracing::warn!("tracking_state_lookup_failed");
        return TrackingState::default();
    }
    let looked_up = load_settings(tx, org).await.ok().map(|s| s.enabled);
    if looked_up.is_none() {
        let _ = sqlx::query("ROLLBACK TO SAVEPOINT tracking_state")
            .execute(tx.conn())
            .await;
    }
    let released = sqlx::query("RELEASE SAVEPOINT tracking_state")
        .execute(tx.conn())
        .await
        .is_ok();
    match looked_up {
        Some(org_enabled) if released => TrackingState { org_enabled },
        _ => {
            tracing::warn!("tracking_state_lookup_failed");
            TrackingState::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: TrackingState = TrackingState { org_enabled: true };
    const OFF: TrackingState = TrackingState { org_enabled: false };

    #[test]
    fn the_default_state_is_fail_closed() {
        assert!(!TrackingState::default().org_enabled);
    }

    #[test]
    fn org_on_stores_everything() {
        for category in ["app", "engagement", "security", "navigation", "site"] {
            for action in ["app.focus", "os.idle", "page.view"] {
                assert_eq!(classify(action, category, ON), Disposition::Store);
            }
        }
    }

    #[test]
    fn org_off_drops_capture_events_whatever_the_claimed_category() {
        for category in ["app", "engagement", "security", "navigation", "site"] {
            for action in CAPTURE_ACTIONS {
                assert_eq!(classify(action, category, OFF), Disposition::Drop);
            }
        }
    }

    #[test]
    fn org_off_keeps_security_records_and_only_the_security_row_of_file_audit_sources() {
        assert_eq!(classify("page.view", "navigation", OFF), Disposition::Drop);
        assert_eq!(
            classify("screenshot.attempted", "security", OFF),
            Disposition::Store
        );
        for (action, _) in FILE_SECURITY_ACTIONS.iter() {
            assert_eq!(classify(action, "engagement", OFF), Disposition::MirrorOnly);
        }
    }
}
