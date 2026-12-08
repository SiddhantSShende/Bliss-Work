//! sticky-relay: the delivery watchdog.
//!
//! A desktop note appears because a `task.assigned` frame reaches the client. If that frame is
//! lost (a reconnect at the wrong moment, a user offline past the gateway's replay window) the
//! note never appears and nothing notices. sticky-svc records whether each pin was ever confirmed
//! delivered; this service turns "open, never confirmed" into one `sticky.refresh` nudge per
//! person ("you may have notes you have not seen; re-fetch") on `task.events.v1`.
//!
//! Port of `services/sticky-relay` (Go). Behaviour, wire formats, metric names and log fields are
//! the original's; see `docs/migration/rust/SERVICE_MIGRATIONS.md#sticky-relay` for the evidence and the
//! few written-down differences.

pub mod config;
pub mod emit;
pub mod gotime;
pub mod health;
pub mod metrics;
pub mod pins;
pub mod relay;
pub mod sweep;
