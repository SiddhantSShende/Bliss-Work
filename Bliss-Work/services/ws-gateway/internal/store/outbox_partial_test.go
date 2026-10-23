package store

// A bulk outbox write is a pipeline, not a transaction: one user's key being
// unwritable must not hide the fact that the others landed. These run against
// real Redis (skipped when unreachable, like the other store tests).

import (
	"context"
	"errors"
	"fmt"
	"testing"
	"time"

	"github.com/task-board/ws-gateway/internal/durable"
)

func TestAppendOutboxMulti_ReportsExactlyTheUsersThatFailed(t *testing.T) {
	st := testStore(t)
	ctx := context.Background()
	run := time.Now().UnixNano()
	good1, bad, good2 := fmt.Sprintf("u-good1-%d", run), fmt.Sprintf("u-bad-%d", run), fmt.Sprintf("u-good2-%d", run)

	// Make bad's outbox key the wrong type, which Redis refuses a ZADD against.
	if err := st.rdb.Set(ctx, st.outboxKey(bad), "not a zset", time.Minute).Err(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { st.rdb.Del(ctx, st.outboxKey(good1), st.outboxKey(bad), st.outboxKey(good2)) })

	err := st.AppendOutboxMulti(ctx, []string{good1, bad, good2}, 1000, []byte(`{"n":1}`))
	if err == nil {
		t.Fatal("expected an error for the unwritable key")
	}
	var oe *OutboxError
	if !errors.As(err, &oe) {
		t.Fatalf("error is %T, want *OutboxError", err)
	}
	if len(oe.Failed) != 1 || oe.Failed[0] != bad {
		t.Fatalf("Failed = %v, want [%s]", oe.Failed, bad)
	}
	if len(oe.Rejected) != 1 || oe.Rejected[0] != bad {
		t.Fatalf("Rejected = %v: WRONGTYPE is a refusal, not an outage", oe.Rejected)
	}
	if _, ok := durable.AsPartial(err); !ok {
		t.Fatal("the store's error must satisfy durable.PartialError")
	}

	// The other users were written despite the error.
	for _, u := range []string{good1, good2} {
		n, _, rerr := st.Replay(ctx, u, 0)
		if rerr != nil || len(n) != 1 {
			t.Fatalf("%s: replay = %d events, %v; the pipeline must have written it", u, len(n), rerr)
		}
	}

	// Writing the same event again is a no-op for the users already written.
	_ = st.AppendOutboxMulti(ctx, []string{good1, bad, good2}, 1000, []byte(`{"n":1}`))
	if n, _, _ := st.Replay(ctx, good1, 0); len(n) != 1 {
		t.Fatalf("repeat write duplicated the event: %d", len(n))
	}
}

// A transport failure is owed by everyone and rejected by no one: it must never
// be mistaken for a refusal.
func TestAppendOutboxMulti_TimeoutIsNotARejection(t *testing.T) {
	st := testStore(t)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	err := st.AppendOutboxMulti(ctx, []string{"a", "b"}, 1, []byte(`{}`))
	if err == nil {
		t.Fatal("expected an error from a cancelled context")
	}
	failed, rejected := durable.Split(err, []string{"a", "b"})
	if len(failed) != 2 || len(rejected) != 0 {
		t.Fatalf("failed=%v rejected=%v", failed, rejected)
	}
}
