-- 014_task_reassignment — remember WHICH assignments were reopened by "Reassign", so
-- the assignee's client can ask them to acknowledge the reopened work.
--
-- Purely additive: both columns are nullable / defaulted, every existing row keeps its
-- meaning (reassign_count = 0: never reopened), and rolling the service back leaves the
-- new columns unread — safe for the rolling deploy where old and new replicas overlap.
--
--   task_assignees.reassign_count  how many times this assignment has been reopened by
--                                  POST /tasks/{id}/reassign. It is the reassignment
--                                  EVENT NUMBER: reassign also clears `acknowledged_at`
--                                  and puts the row back to SENT, so an acknowledgement
--                                  can only ever belong to the current count — one given
--                                  for an earlier reopening is gone by construction.
--   task_assignees.reassigned_at   when the latest reopening happened (null = never).
--
-- The acknowledgement itself is not new storage: it is the existing
-- `acknowledged_at` / status = ACKNOWLEDGED, written by the existing
-- POST /tasks/{id}/assignees/me/acknowledge, which only ever acts on the caller's own
-- row (the caller comes from the verified token, never from the request).

ALTER TABLE task_assignees ADD COLUMN IF NOT EXISTS reassign_count int NOT NULL DEFAULT 0;
ALTER TABLE task_assignees ADD COLUMN IF NOT EXISTS reassigned_at timestamptz;
