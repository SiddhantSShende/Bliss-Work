"""Task lifecycle accounting — the ONE definition of "closed" that every analytics
aggregate and the project-completion gate share.

There is no whole-task status in this schema, only `task_assignees.status` per
assignee, so a task's lifecycle state is *derived* from its assignee rows, always
at read time from the CURRENT statuses (never from timestamps — `ignored_at`
/`completed_at` are history, a reassigned row keeps `ignored_at` while its status
is back to SENT). That is also why reassignment and reopening need no special
casing in any aggregate: the row's status leaves IGNORED, so the task leaves the
ignored count on the next read.

Per task, with
    remaining            = rows that are NOT LEFT and NOT IGNORED
    remaining_incomplete = remaining rows that are NOT COMPLETED
    left_count           = rows that are LEFT

    COMPLETED    remaining > 0 and remaining_incomplete == 0
                 (someone still on the task finished it; people who left or ignored
                 it do not hold it open — unchanged from before)
    IGNORED      remaining == 0 and left_count == 0
                 (nobody is on it and every row was an Ignore: the work was
                 intentionally excluded. A terminal outcome, NOT a completion)
    ABANDONED    remaining == 0 and left_count > 0
                 (somebody withdrew with Leave; not closed — see TASK_LIFECYCLE_OPEN_ISSUES)
    IN_PROGRESS  anything else (a SENT / ACKNOWLEDGED / MISSED row remains)

Lifecycle completion = (COMPLETED + IGNORED) / total tasks * 100. COMPLETED and
IGNORED are always reported separately: an ignored task is closed, it is not
"successfully completed work", so `work completion` (COMPLETED / total) is kept
next to it and the two are never merged into one count.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Literal

# The per-task row every analytics query selects, keyed on the `ta` alias of
# task_assignees and grouped by task. One SQL spelling, so the aggregates, the
# per-project ranking and the complete-project gate cannot drift apart.
PER_TASK_COUNTS_SQL = (
    "COUNT(*) FILTER (WHERE ta.status NOT IN ('LEFT','IGNORED')) AS remaining, "
    "COUNT(*) FILTER ("
    "    WHERE ta.status NOT IN ('LEFT','IGNORED') AND ta.status <> 'COMPLETED'"
    ") AS remaining_incomplete, "
    "COUNT(*) FILTER (WHERE ta.status = 'LEFT') AS left_count"
)

TaskLifecycle = Literal["COMPLETED", "IGNORED", "ABANDONED", "IN_PROGRESS"]


def classify(remaining: int, remaining_incomplete: int, left_count: int) -> TaskLifecycle:
    """Lifecycle state of ONE task from its per-task counts (module docstring)."""
    if remaining > 0:
        return "COMPLETED" if remaining_incomplete == 0 else "IN_PROGRESS"
    # Nobody remains: every row is LEFT or IGNORED. Any Leave keeps it unclosed.
    return "ABANDONED" if left_count > 0 else "IGNORED"


def is_closed(state: TaskLifecycle) -> bool:
    return state in ("COMPLETED", "IGNORED")


def rate(numerator: int, denominator: int) -> float:
    """0..100; 0.0 (never a ZeroDivisionError, never a fabricated 100) when there is nothing to measure."""
    return (numerator / denominator * 100) if denominator else 0.0


@dataclass(frozen=True)
class LifecycleTally:
    total: int = 0
    completed: int = 0
    ignored: int = 0
    abandoned: int = 0
    in_progress: int = 0  # still active: includes overdue (MISSED) tasks

    @property
    def closed(self) -> int:
        return self.completed + self.ignored

    @property
    def lifecycle_rate(self) -> float:
        """(completed + ignored) / total — the project / task completion percentage."""
        return rate(self.closed, self.total)

    @property
    def work_rate(self) -> float:
        """completed / total — successfully performed work only; ignored tasks do not count."""
        return rate(self.completed, self.total)


def tally(rows) -> LifecycleTally:
    """Fold per-task rows (each exposing remaining / remaining_incomplete / left_count)."""
    counts = {"COMPLETED": 0, "IGNORED": 0, "ABANDONED": 0, "IN_PROGRESS": 0}
    total = 0
    for r in rows:
        total += 1
        counts[classify(r.remaining, r.remaining_incomplete, r.left_count)] += 1
    return LifecycleTally(
        total=total,
        completed=counts["COMPLETED"],
        ignored=counts["IGNORED"],
        abandoned=counts["ABANDONED"],
        in_progress=counts["IN_PROGRESS"],
    )
