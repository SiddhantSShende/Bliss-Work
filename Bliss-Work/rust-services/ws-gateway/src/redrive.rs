//! Replay-outbox redrive, the port of `internal/durable/redrive.go` (decision logic) used by the
//! `outbox-redrive` tool.
//!
//! Parked records (see `park.rs`) are re-applied to Redis by an operator, in a dry run first. Per record:
//!
//! * undecodable (unknown version, no recipients or payload, not JSON): counted and LEFT in the topic;
//! * older than `max_age` (default 24 h, the outbox TTL: nothing could still be replayed from it): counted as
//!   expired and skipped;
//! * otherwise written in chunks of 500 recipients, scored with the record's own `scoreMs`.
//!
//! A write that fails is counted and the run exits non-zero: run it again (the write is an idempotent ZADD).
//! The topic is read up to the end offsets observed when the run STARTED, so a busy topic cannot keep the tool
//! alive for ever and a record parked meanwhile is left for the next run.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use crate::park::{Record, decode};

pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
pub const DEFAULT_CHUNK: usize = 500;

/// What to do with one parked message.
#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "short-lived command value; boxing would only add an allocation"
)]
pub enum Disposition {
    Undecodable,
    /// Older than `max_age`; `recipients` still counts toward the total.
    Expired {
        recipients: usize,
    },
    Live(Record),
}

pub fn classify(value: &[u8], now_ms: i64, max_age: Duration) -> Disposition {
    let Ok(record) = decode(value) else {
        return Disposition::Undecodable;
    };
    let age_ms = now_ms.saturating_sub(record.score_ms);
    if age_ms > i64::try_from(max_age.as_millis()).unwrap_or(i64::MAX) {
        return Disposition::Expired {
            recipients: record.recipients.len(),
        };
    }
    Disposition::Live(record)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub records: usize,
    pub undecodable: usize,
    pub expired: usize,
    /// Recipients across decodable records, including expired ones.
    pub recipients: usize,
    /// Recipients written (or that would be, in a dry run).
    pub written: usize,
    /// Recipients whose write failed; run again.
    pub failed: usize,
}

impl Stats {
    /// The report line, as the Go tool prints it (`would_write` in a dry run: nothing was written).
    pub fn report(&self, apply: bool) -> String {
        format!(
            "records={} undecodable={} expired={} recipients={} {}={} failed={}",
            self.records,
            self.undecodable,
            self.expired,
            self.recipients,
            if apply { "written" } else { "would_write" },
            self.written,
            self.failed
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::park::{PARKED_VERSION, encode};

    fn parked(score_ms: i64, recipients: usize) -> Vec<u8> {
        let mut record = Record {
            reason: "rejected".into(),
            score_ms,
            event_id: "e".into(),
            recipients: (0..recipients).map(|i| format!("u{i}")).collect(),
            ..Record::default()
        };
        record.set_outbox(b"x");
        encode(&record).unwrap().remove(0).value
    }

    #[test]
    fn a_fresh_record_is_live_and_keeps_its_score() {
        let now = 1_000_000_000;
        match classify(&parked(now - 1000, 2), now, DEFAULT_MAX_AGE) {
            Disposition::Live(record) => {
                assert_eq!(record.v, PARKED_VERSION);
                assert_eq!(record.score_ms, now - 1000);
                assert_eq!(record.recipients.len(), 2);
            }
            other => panic!("expected live, got {other:?}"),
        }
    }

    #[test]
    fn a_record_older_than_the_outbox_ttl_is_expired_but_still_counted() {
        let now = 1_000_000_000_000;
        let old = now - 25 * 60 * 60 * 1000;
        assert!(matches!(
            classify(&parked(old, 3), now, DEFAULT_MAX_AGE),
            Disposition::Expired { recipients: 3 }
        ));
        // exactly at the limit is still live (Go: `> MaxAge`)
        let edge = now - 24 * 60 * 60 * 1000;
        assert!(matches!(
            classify(&parked(edge, 1), now, DEFAULT_MAX_AGE),
            Disposition::Live(_)
        ));
    }

    #[test]
    fn anything_this_version_cannot_read_is_undecodable() {
        for bad in [
            &b"not json"[..],
            br#"{"v":2,"outbox":"AQ==","recipients":["u"],"scoreMs":1}"#,
            br#"{"v":1,"outbox":"AQ==","recipients":[],"scoreMs":1}"#,
            br#"{"v":1,"outbox":"","recipients":["u"],"scoreMs":1}"#,
        ] {
            assert!(matches!(
                classify(bad, 10, DEFAULT_MAX_AGE),
                Disposition::Undecodable
            ));
        }
    }

    #[test]
    fn the_report_matches_the_go_tool() {
        let stats = Stats {
            records: 3,
            undecodable: 1,
            expired: 1,
            recipients: 9,
            written: 4,
            failed: 0,
        };
        assert_eq!(
            stats.report(true),
            "records=3 undecodable=1 expired=1 recipients=9 written=4 failed=0"
        );
        assert!(stats.report(false).contains("would_write=4"));
    }
}
