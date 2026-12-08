package store

// Failure injection for the best-effort thread backfill in SendTaskDiscussionMessage: when the backfill UPDATE
// fails, the send must still succeed (unchanged contract), the failure must be logged by class only, and no
// database text may reach the log. Helpers: claim_failure_log_db_test.go.

import (
	"context"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

func TestSendTaskDiscussionMessage_FailedBackfillIsLoggedAndTheSendStillSucceeds(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID, allocator, assignee, taskID := newID(), newID(), newID(), newID()
	seedUser(t, s, orgID, allocator, "priya", "Priya Nair")
	seedUser(t, s, orgID, assignee, "sam", "Sam Okafor")
	opened, err := s.OpenTaskDiscussion(ctx, orgID, allocator, taskID, &assignee, nil)
	if err != nil {
		t.Fatal(err)
	}
	blockParking(t, s, "task_discussions", "backfilllog_block", `NEW.thread_id IS NOT NULL`)
	logs := captureDefaultLog(t)

	res, err := s.SendTaskDiscussionMessage(ctx, orgID, allocator, taskID, assignee, "about this task", uuid.Must(uuid.NewV7()).String(), "")
	if err != nil || res == nil || res.ThreadID == "" {
		t.Fatalf("a failed backfill must not fail or alter the send: res=%+v err=%v", res, err)
	}
	var threadID *string
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT thread_id FROM task_discussions WHERE id=$1`, opened.ID).Scan(&threadID)
	}); err != nil {
		t.Fatal(err)
	}
	if threadID != nil {
		t.Fatalf("the injected failure should have left thread_id unset, got %q", *threadID)
	}
	w := onlyWarnings(logs.records(t), "thread backfill failed")
	if len(w) != 1 || w[0]["discussion_id"] != opened.ID || w[0]["org_id"] != orgID || w[0]["error_class"] != "database" {
		t.Fatalf("want one backfill warning with the ids and class, got: %s", logs.raw())
	}
	assertNoSensitiveText(t, logs.raw(), "about this task")
}
