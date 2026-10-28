package store

import (
	"context"
	"fmt"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// The backlog gauge is read on the pool with no org context, as a plain role.
// consumer_dead_letters is FORCE ROW LEVEL SECURITY, so without the bypass the
// count was always 0 whatever was parked. Rows from several orgs must all count.
func TestCountUnresolvedDeadLetters_SeesEveryOrgsRows(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	consumer := "dl-count-" + uuid.NewString()

	insert := func(org string, offset int, resolved bool) {
		t.Helper()
		if err := s.withBypass(ctx, func(tx pgx.Tx) error {
			_, err := tx.Exec(ctx, `
				INSERT INTO consumer_dead_letters
				  (id, consumer, topic, kafka_partition, kafka_offset, org_id, reason, error,
				   attempts, payload_sha256, first_failed_at, resolved_at)
				VALUES ($1, $2, 't', 0, $3, $4, 'retries_exhausted', 'e', 1, 'x', now(),
				        CASE WHEN $5 THEN now() END)`,
				uuid.Must(uuid.NewV7()).String(), consumer, offset, org, resolved)
			return err
		}); err != nil {
			t.Fatalf("insert dead letter: %v", err)
		}
	}
	orgA, orgB := uuid.NewString(), uuid.NewString()
	insert(orgA, 1, false)
	insert(orgA, 2, false)
	insert(orgB, 3, false)
	insert(orgB, 4, true) // resolved: must not count

	n, err := s.CountUnresolvedDeadLetters(ctx, consumer)
	if err != nil {
		t.Fatalf("count: %v", err)
	}
	if n != 3 {
		t.Fatal(fmt.Sprintf("CountUnresolvedDeadLetters = %d, want 3 unresolved rows across 2 orgs "+
			"(0 means the count ran under RLS with no org set)", n))
	}
}
