pub const ASSIGNED: &str = "task.assigned";
pub const ACKNOWLEDGED: &str = "task.acknowledged";
pub const OPEN: &str = "OPEN";
pub const CLOSED: &str = "CLOSED";
pub const PINNED: &str = "PINNED";
pub const UNPINNED: &str = "UNPINNED";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinRow {
    pub status: String,
    pub assignee_status: String,
    pub status_version: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    pub status: &'static str,
    pub assignee_status: String,
    /// Wide on purpose: the event may carry a value outside int4; the caller rejects it only when it writes.
    pub status_version: i64,
    pub close_reason: Option<&'static str>,
}

pub fn plan_transition(
    current: Option<&PinRow>,
    event_type: &str,
    version: i64,
) -> Option<Transition> {
    let close_reason = match event_type {
        "task.completed" => Some("COMPLETED"),
        "task.ignored" => Some("IGNORED"),
        "task.left" => Some("LEFT"),
        "task.missed" => Some("MISSED"),
        "task.deleted" => Some("DELETED"),
        "task.withdrawn" => Some("WITHDRAWN"),
        ASSIGNED | ACKNOWLEDGED => None,
        _ => return None,
    };

    let Some(current) = current else {
        return (event_type == ASSIGNED).then(|| Transition {
            status: OPEN,
            assignee_status: "SENT".to_owned(),
            status_version: version,
            close_reason: None,
        });
    };

    if version <= i64::from(current.status_version) && event_type != ASSIGNED {
        return None;
    }
    if event_type == ASSIGNED {
        return (current.status == CLOSED).then(|| Transition {
            status: OPEN,
            assignee_status: "SENT".to_owned(),
            status_version: version,
            close_reason: None,
        });
    }
    if event_type == ACKNOWLEDGED {
        return (current.status == OPEN).then(|| Transition {
            status: OPEN,
            assignee_status: "ACKNOWLEDGED".to_owned(),
            status_version: version,
            close_reason: None,
        });
    }
    if current.status == CLOSED {
        return None;
    }
    Some(Transition {
        status: CLOSED,
        assignee_status: current.assignee_status.clone(),
        status_version: version,
        close_reason,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserPinChange {
    Changed,
    Unchanged,
    Closed,
}

pub fn plan_user_pin(lifecycle_status: &str, current: &str, want: &str) -> UserPinChange {
    if lifecycle_status != OPEN {
        UserPinChange::Closed
    } else if current == want {
        UserPinChange::Unchanged
    } else {
        UserPinChange::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &str, version: i32) -> PinRow {
        PinRow {
            status: status.to_owned(),
            assignee_status: "SENT".to_owned(),
            status_version: version,
        }
    }

    #[test]
    fn assignment_opens_and_acknowledgement_does_not_close() {
        let opened = plan_transition(None, ASSIGNED, 0).expect("assignment opens");
        assert_eq!(
            (opened.status, opened.assignee_status.as_str()),
            (OPEN, "SENT")
        );
        let ack = plan_transition(Some(&row(OPEN, 0)), ACKNOWLEDGED, 1)
            .expect("acknowledgement updates status");
        assert_eq!(
            (ack.status, ack.assignee_status.as_str()),
            (OPEN, "ACKNOWLEDGED")
        );
    }

    #[test]
    fn terminal_events_close_and_stale_events_are_ignored() {
        let closed = plan_transition(Some(&row(OPEN, 1)), "task.completed", 2)
            .expect("new terminal version closes");
        assert_eq!(
            (closed.status, closed.close_reason),
            (CLOSED, Some("COMPLETED"))
        );
        assert!(plan_transition(Some(&row(CLOSED, 2)), ACKNOWLEDGED, 1).is_none());
    }

    #[test]
    fn every_terminal_contract_closes_with_its_source_reason() {
        for (event, reason) in [
            ("task.completed", "COMPLETED"),
            ("task.ignored", "IGNORED"),
            ("task.left", "LEFT"),
            ("task.missed", "MISSED"),
            ("task.deleted", "DELETED"),
            ("task.withdrawn", "WITHDRAWN"),
        ] {
            let transition =
                plan_transition(Some(&row(OPEN, 1)), event, 2).expect("terminal transition");
            assert_eq!(transition.close_reason, Some(reason), "{event}");
        }
        assert!(plan_transition(Some(&row(OPEN, 1)), "task.reviewed", 2).is_none());
    }

    #[test]
    fn only_assignment_reopens_a_closed_pin_even_with_reset_version() {
        let reopened =
            plan_transition(Some(&row(CLOSED, 10)), ASSIGNED, 0).expect("fresh assignment reopens");
        assert_eq!((reopened.status, reopened.status_version), (OPEN, 0));
        assert!(plan_transition(Some(&row(CLOSED, 10)), "task.completed", 11).is_none());
    }

    #[test]
    fn user_pin_target_state_is_idempotent_and_independent() {
        assert_eq!(
            plan_user_pin(OPEN, PINNED, PINNED),
            UserPinChange::Unchanged
        );
        assert_eq!(
            plan_user_pin(OPEN, PINNED, UNPINNED),
            UserPinChange::Changed
        );
        assert_eq!(
            plan_user_pin(CLOSED, PINNED, UNPINNED),
            UserPinChange::Closed
        );
    }
}
