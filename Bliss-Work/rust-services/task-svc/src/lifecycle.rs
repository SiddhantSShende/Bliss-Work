//! Task lifecycle accounting — the Rust port of `services/task-svc/app/lifecycle.py`: the ONE
//! definition of "closed" that every analytics aggregate and the complete-project gate share.
//!
//! A task's lifecycle state is derived at read time from the CURRENT assignee statuses (never from
//! the `ignored_at` / `completed_at` stamps, which are history: a reassigned row keeps `ignored_at`
//! while its status is back to SENT).
//!
//! ```text
//! remaining            = rows that are NOT LEFT and NOT IGNORED
//! remaining_incomplete = remaining rows that are NOT COMPLETED
//! left_count           = rows that are LEFT
//!
//! COMPLETED    remaining > 0 && remaining_incomplete == 0
//! IGNORED      remaining == 0 && left_count == 0   (nobody is on it and every row was an Ignore)
//! ABANDONED    remaining == 0 && left_count > 0    (somebody Left; NOT closed)
//! IN_PROGRESS  anything else
//! ```
//!
//! Lifecycle completion = (COMPLETED + IGNORED) / total * 100. Completed and ignored are always
//! reported separately: an ignored task is closed, it is not successfully completed work.
//!
//! STATUS: written without a compiler; never compiled or executed.

/// The per-task counts every analytics query selects (`ta` = `task_assignees`, grouped by task).
pub const PER_TASK_COUNTS_SQL: &str = "\
    COUNT(*) FILTER (WHERE ta.status NOT IN ('LEFT','IGNORED')) AS remaining, \
    COUNT(*) FILTER (WHERE ta.status NOT IN ('LEFT','IGNORED') AND ta.status <> 'COMPLETED') AS remaining_incomplete, \
    COUNT(*) FILTER (WHERE ta.status = 'LEFT') AS left_count";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskLifecycle {
    Completed,
    Ignored,
    Abandoned,
    InProgress,
}

impl TaskLifecycle {
    /// The wire value (`ProjectTaskSummary.taskStatus`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "COMPLETED",
            Self::Ignored => "IGNORED",
            Self::Abandoned => "ABANDONED",
            Self::InProgress => "IN_PROGRESS",
        }
    }

    /// Terminal outcomes that count toward lifecycle completion.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Completed | Self::Ignored)
    }
}

/// `classify`: the lifecycle state of ONE task from its per-task counts.
pub fn classify(remaining: i64, remaining_incomplete: i64, left_count: i64) -> TaskLifecycle {
    if remaining > 0 {
        if remaining_incomplete == 0 {
            TaskLifecycle::Completed
        } else {
            TaskLifecycle::InProgress
        }
    } else if left_count > 0 {
        TaskLifecycle::Abandoned
    } else {
        TaskLifecycle::Ignored
    }
}

/// Counts of tasks per lifecycle state (`LifecycleTally`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub total: i64,
    pub completed: i64,
    pub ignored: i64,
    pub abandoned: i64,
    /// Still active; includes overdue (MISSED) tasks.
    pub in_progress: i64,
}

impl Tally {
    pub fn record(&mut self, state: TaskLifecycle) {
        self.total += 1;
        match state {
            TaskLifecycle::Completed => self.completed += 1,
            TaskLifecycle::Ignored => self.ignored += 1,
            TaskLifecycle::Abandoned => self.abandoned += 1,
            TaskLifecycle::InProgress => self.in_progress += 1,
        }
    }

    pub fn closed(&self) -> i64 {
        self.completed + self.ignored
    }

    /// (completed + ignored) / total * 100 — the project / task completion percentage.
    pub fn lifecycle_rate(&self) -> f64 {
        crate::analytics::rate(self.closed(), self.total)
    }

    /// completed / total * 100 — successfully performed work only.
    pub fn work_rate(&self) -> f64 {
        crate::analytics::rate(self.completed, self.total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_follows_the_python_rule() {
        assert_eq!(classify(2, 0, 0), TaskLifecycle::Completed);
        assert_eq!(classify(2, 1, 0), TaskLifecycle::InProgress);
        assert_eq!(classify(0, 0, 0), TaskLifecycle::Ignored); // every row was an Ignore
        assert_eq!(classify(0, 0, 1), TaskLifecycle::Abandoned); // somebody Left
        assert_eq!(classify(1, 1, 3), TaskLifecycle::InProgress);
        assert!(TaskLifecycle::Ignored.is_closed() && TaskLifecycle::Completed.is_closed());
        assert!(!TaskLifecycle::Abandoned.is_closed() && !TaskLifecycle::InProgress.is_closed());
    }

    #[test]
    fn the_brief_example_is_eighty_percent_and_reassigning_one_ignored_task_makes_it_seventy() {
        let mut tally = Tally::default();
        for _ in 0..5 {
            tally.record(TaskLifecycle::Completed);
        }
        for _ in 0..3 {
            tally.record(TaskLifecycle::Ignored);
        }
        for _ in 0..2 {
            tally.record(TaskLifecycle::InProgress);
        }
        assert_eq!((tally.total, tally.closed()), (10, 8));
        assert_eq!(tally.lifecycle_rate(), 80.0);
        assert_eq!(tally.work_rate(), 50.0);

        let mut reassigned = Tally::default();
        for state in [(5, TaskLifecycle::Completed), (2, TaskLifecycle::Ignored), (3, TaskLifecycle::InProgress)] {
            for _ in 0..state.0 {
                reassigned.record(state.1);
            }
        }
        assert_eq!(reassigned.lifecycle_rate(), 70.0);
    }

    #[test]
    fn an_empty_scope_is_zero_never_a_division_error_or_a_fabricated_hundred() {
        let tally = Tally::default();
        assert_eq!((tally.lifecycle_rate(), tally.work_rate()), (0.0, 0.0));
    }
}
