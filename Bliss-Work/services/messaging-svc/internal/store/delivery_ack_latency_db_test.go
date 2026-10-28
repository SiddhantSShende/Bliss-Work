package store

// MarkDelivered's create → first-ack latency metric, against a real Postgres
// (opt-in harness; see calls_lifecycle_db_test.go).

import (
	"context"
	"fmt"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	dto "github.com/prometheus/client_model/go"

	"github.com/task-board/messaging-svc/internal/metrics"
)

func ackLatencySamples(t *testing.T) (count uint64, sum float64) {
	t.Helper()
	var m dto.Metric
	if err := metrics.DeliveryAckLatencySeconds.Write(&m); err != nil {
		t.Fatalf("read metric: %v", err)
	}
	return m.GetHistogram().GetSampleCount(), m.GetHistogram().GetSampleSum()
}

func TestMarkDelivered_ObservesCreateToAckLatencyOncePerMessage(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	alice, bob := seedMessageUsers(t, s, orgID)

	sent, err := s.SendMessage(ctx, orgID, alice, bob, "hello", uuid.Must(uuid.NewV7()).String(), SendOptions{})
	if err != nil {
		t.Fatalf("send: %v", err)
	}
	// Age the message so the observed latency is distinguishable from ~0.
	// messages is row-level-secured, so a bare UPDATE would match nothing.
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE messages SET created_at = now() - interval '7 seconds' WHERE id = $1`, sent.MessageID)
		if err == nil && tag.RowsAffected() != 1 {
			err = fmt.Errorf("aged %d rows, want 1", tag.RowsAffected())
		}
		return err
	}); err != nil {
		t.Fatalf("age message: %v", err)
	}

	c0, sum0 := ackLatencySamples(t)
	if err := s.MarkDelivered(ctx, bob, []string{sent.MessageID}); err != nil {
		t.Fatalf("mark delivered: %v", err)
	}
	c1, sum1 := ackLatencySamples(t)
	if c1 != c0+1 {
		t.Fatalf("observations = %d, want exactly 1 for a newly delivered message", c1-c0)
	}
	if d := sum1 - sum0; d < 6.5 || d > 30 {
		t.Fatalf("observed latency %.2fs, want ≈7s (message age at ack)", d)
	}

	// A repeat ack, a self-delivery and an unknown id are not deliveries.
	for _, c := range []struct {
		who string
		ids []string
	}{
		{bob, []string{sent.MessageID}},
		{alice, []string{sent.MessageID}},
		{bob, []string{uuid.NewString()}},
	} {
		if err := s.MarkDelivered(ctx, c.who, c.ids); err != nil {
			t.Fatalf("mark delivered: %v", err)
		}
	}
	if c2, _ := ackLatencySamples(t); c2 != c1 {
		t.Fatalf("a repeat/self/unknown ack added %d observations, want none", c2-c1)
	}
}
