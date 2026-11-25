//! Who needs nudging, and when. The whole policy of the watchdog, kept pure (no Kafka, no HTTP,
//! no clock) so it can be table-tested: port of `internal/sweep/sweep.go`, verified against the
//! real Go `sweep.Plan` over 313 pin pages in `tests/legacy_parity.rs`.
//!
//! Three rules exist only to keep this from becoming a source of noise: one refresh per PERSON
//! per sweep however many pins they have, a hard cap after which a pin is left to the client's
//! own periodic poll, and (server-side, in sticky-svc's claim query) exponential backoff.

use std::collections::HashMap;

/// Where the watchdog gives up on a pin. Past this the client's own re-fetch is the safety net.
pub const MAX_NUDGES: i64 = 12;

/// One open, never-confirmed commitment, as sticky-svc reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub task_id: String,
    pub org_id: String,
    pub assignee_id: String,
    pub delivery_attempts: i64,
}

/// One nudge: "you have notes you may not have seen; re-fetch". A count and no task content, on
/// purpose (no PII on a repair channel).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refresh {
    pub org_id: String,
    pub assignee_id: String,
    pub pin_count: i64,
}

/// `DeliveryAttempts` is the POST-claim count and the server claims while the PRE-claim count is
/// below [`MAX_NUDGES`], so the last claim it ever makes comes back as exactly `MAX_NUDGES`: that
/// is a real, allowed nudge (`<=`, not `<`).
fn is_due(p: &Pin) -> bool {
    p.delivery_attempts <= MAX_NUDGES
}

/// Turn a page of undelivered pins into the nudges to send now. Input order is preserved (the
/// output is deterministic, which matters for a job that logs what it did). People are keyed by
/// (org, person): the same person id in two orgs is two recipients.
///
/// The key is built exactly like the Go code builds it, `org + "\0" + person`, and the person id
/// of a nudge is cut back out of it by offset. That means ids containing a NUL byte collide the
/// way they do in Go (`("o\0x", "a")` and `("o", "x\0a")` are one bucket). Real ids are UUIDs, so
/// this never matters in practice; it is kept so the two implementations agree on every input.
pub fn plan(pins: &[Pin]) -> Vec<Refresh> {
    struct Bucket {
        org_id: String,
        count: i64,
        due: bool,
    }
    let mut order: Vec<String> = Vec::new();
    let mut by_assignee: HashMap<String, Bucket> = HashMap::new();
    for p in pins {
        if p.assignee_id.is_empty() || p.org_id.is_empty() {
            continue;
        }
        let key = format!("{}\0{}", p.org_id, p.assignee_id);
        let bucket = by_assignee.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            Bucket {
                org_id: p.org_id.clone(),
                count: 0,
                due: false,
            }
        });
        bucket.count += 1;
        if is_due(p) {
            bucket.due = true;
        }
    }
    order
        .into_iter()
        .filter_map(|key| {
            let b = by_assignee.get(&key)?;
            // Nudge a person if ANY of their pins is due; the count reports every undelivered
            // pin they have, including ones still inside their own backoff.
            b.due.then(|| Refresh {
                org_id: b.org_id.clone(),
                assignee_id: key.get(b.org_id.len() + 1..).unwrap_or_default().to_owned(),
                pin_count: b.count,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(org: &str, who: &str, attempts: i64) -> Pin {
        Pin {
            task_id: "t".into(),
            org_id: org.into(),
            assignee_id: who.into(),
            delivery_attempts: attempts,
        }
    }

    #[test]
    fn sends_the_last_allowed_nudge() {
        assert_eq!(plan(&[pin("o", "a", MAX_NUDGES)]).len(), 1);
    }

    #[test]
    fn drops_pins_past_the_cap() {
        assert!(plan(&[pin("o", "a", MAX_NUDGES + 1)]).is_empty());
    }

    #[test]
    fn groups_per_person_and_scopes_by_org() {
        let got = plan(&[pin("o1", "a", 1), pin("o1", "a", 2), pin("o2", "a", 1)]);
        assert_eq!(
            got,
            [
                Refresh {
                    org_id: "o1".into(),
                    assignee_id: "a".into(),
                    pin_count: 2
                },
                Refresh {
                    org_id: "o2".into(),
                    assignee_id: "a".into(),
                    pin_count: 1
                }
            ]
        );
    }

    #[test]
    fn one_due_pin_nudges_and_the_count_includes_the_rest() {
        let got = plan(&[pin("o", "a", 13), pin("o", "a", 1), pin("o", "a", 20)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].pin_count, 3);
    }

    #[test]
    fn pins_with_an_empty_org_or_person_are_skipped() {
        assert_eq!(
            plan(&[pin("", "a", 1), pin("o", "", 1), pin("o", "a", 1)]).len(),
            1
        );
    }
}
