package store

import (
	"context"
	"errors"
	"strings"
	"testing"

	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/migrations"
)

func TestSendMessageAndChannelMessageCommitTheirOutboxEvents(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	senderID, recipientID := seedMessageUsers(t, s, orgID)

	dm, err := s.SendMessage(ctx, orgID, senderID, recipientID, "direct", uuid.NewString(), SendOptions{})
	if err != nil {
		t.Fatalf("SendMessage: %v", err)
	}
	channel, err := s.CreateChannel(ctx, orgID, senderID, "reliability-test", false, []string{recipientID})
	if err != nil {
		t.Fatalf("CreateChannel: %v", err)
	}
	channelMessage, err := s.SendChannelMessage(ctx, orgID, channel.ID, senderID,
		"channel", uuid.NewString(), "", "", "")
	if err != nil {
		t.Fatalf("SendChannelMessage: %v", err)
	}

	for _, tc := range []struct {
		name      string
		messageID string
		eventType string
	}{
		{"direct message", dm.MessageID, events.TypeMessageCreated},
		{"channel message", channelMessage.MessageID, events.TypeChannelMessageCreated},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var count int
			err := s.pool.QueryRow(ctx,
				`SELECT count(*) FROM outbox WHERE payload->>'messageId' = $1 AND payload->>'type' = $2`,
				tc.messageID, tc.eventType).Scan(&count)
			if err != nil {
				t.Fatalf("query outbox: %v", err)
			}
			if count != 1 {
				t.Fatalf("outbox has %d matching events for persisted message %s, want 1",
					count, tc.messageID)
			}
		})
	}
}

func TestOutboxRetriesPublicationFailureUntilAcknowledged(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	id := uuid.Must(uuid.NewV7()).String()
	if _, err := s.pool.Exec(ctx,
		`INSERT INTO outbox (id, topic, kafka_key, payload, created_at)
		 VALUES ($1, $2, $3, $4, '1970-01-01 00:00:00+00')`,
		id, events.TopicMessaging, "conversation", []byte(`{"eventId":"retry-test"}`)); err != nil {
		t.Fatalf("insert outbox row: %v", err)
	}

	publishErr := errors.New("Kafka temporarily unavailable")
	_, err := s.DrainUnpublished(ctx, 1, DrainOptions{MaxPayloadBytes: events.MaxPayloadBytes},
		func(rows []OutboxRow) error {
			if len(rows) != 1 || rows[0].ID != id {
				t.Fatalf("failed publish batch = %#v, want only row %s", rows, id)
			}
			return publishErr
		})
	if !errors.Is(err, publishErr) {
		t.Fatalf("failed drain error = %v, want %v", err, publishErr)
	}

	var deadLettered bool
	var attempts int
	if err := s.pool.QueryRow(ctx,
		`SELECT dead_lettered_at IS NOT NULL, publish_attempts FROM outbox WHERE id = $1`, id).
		Scan(&deadLettered, &attempts); err != nil {
		t.Fatalf("read failed row: %v", err)
	}
	if deadLettered || attempts != 1 {
		t.Fatalf("after transient failure: dead-lettered=%v attempts=%d; want false and 1",
			deadLettered, attempts)
	}

	stats, err := s.DrainUnpublished(ctx, 1, DrainOptions{MaxPayloadBytes: events.MaxPayloadBytes},
		func(rows []OutboxRow) error {
			if len(rows) != 1 || rows[0].ID != id {
				t.Fatalf("retry batch = %#v, want only row %s", rows, id)
			}
			return nil
		})
	if err != nil {
		t.Fatalf("retry drain: %v", err)
	}
	if stats.Published != 1 {
		t.Fatalf("published rows = %d, want 1", stats.Published)
	}
}

func TestOutboxMigrationRequeuesRecoverableDeadLetters(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	id := uuid.Must(uuid.NewV7()).String()
	if _, err := s.pool.Exec(ctx,
		`INSERT INTO outbox
		 (id, topic, kafka_key, payload, publish_attempts, dead_lettered_at, publish_error, created_at)
		 VALUES ($1, $2, $3, $4, 600, now(), 'previous transient failures', '1970-01-01 00:00:00+00')`,
		id, events.TopicMessaging, "conversation", []byte(`{"eventId":"recover-test"}`)); err != nil {
		t.Fatalf("insert dead-lettered row: %v", err)
	}

	migration, err := migrations.FS.ReadFile("0040_outbox_retry_recovery.sql")
	if err != nil {
		t.Fatalf("read recovery migration: %v", err)
	}
	if _, err := s.pool.Exec(ctx, string(migration)); err != nil {
		t.Fatalf("apply recovery migration: %v", err)
	}

	var deadLettered bool
	var attempts int
	if err := s.pool.QueryRow(ctx,
		`SELECT dead_lettered_at IS NOT NULL, publish_attempts FROM outbox WHERE id = $1`, id).
		Scan(&deadLettered, &attempts); err != nil {
		t.Fatalf("read requeued row: %v", err)
	}
	if deadLettered || attempts != 0 {
		t.Fatalf("after migration: dead-lettered=%v attempts=%d; want false and 0",
			deadLettered, attempts)
	}

	stats, err := s.DrainUnpublished(ctx, 1, DrainOptions{MaxPayloadBytes: events.MaxPayloadBytes},
		func(rows []OutboxRow) error {
			if len(rows) != 1 || rows[0].ID != id {
				t.Fatalf("recovery batch = %#v, want only row %s", rows, id)
			}
			return nil
		})
	if err != nil {
		t.Fatalf("publish recovered row: %v", err)
	}
	if stats.Published != 1 {
		t.Fatalf("published recovered rows = %d, want 1", stats.Published)
	}
}

func TestOutboxDeadLetterRecoveryDoesNotReleaseOversizedRows(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	id := uuid.Must(uuid.NewV7()).String()
	oversizedJSON := []byte(`"` + strings.Repeat("x", events.MaxPayloadBytes) + `"`)
	if _, err := s.pool.Exec(ctx,
		`INSERT INTO outbox
		 (id, topic, kafka_key, payload, publish_attempts, dead_lettered_at, publish_error)
		 VALUES ($1, $2, $3, $4, 600, now(), 'historical oversized event')`,
		id, events.TopicMessaging, "conversation", oversizedJSON); err != nil {
		t.Fatalf("insert oversized dead-lettered row: %v", err)
	}

	migration, err := migrations.FS.ReadFile("0040_outbox_retry_recovery.sql")
	if err != nil {
		t.Fatalf("read recovery migration: %v", err)
	}
	if _, err := s.pool.Exec(ctx, string(migration)); err != nil {
		t.Fatalf("apply recovery migration: %v", err)
	}

	var deadLettered bool
	if err := s.pool.QueryRow(ctx,
		`SELECT dead_lettered_at IS NOT NULL FROM outbox WHERE id = $1`, id).Scan(&deadLettered); err != nil {
		t.Fatalf("read oversized row: %v", err)
	}
	if !deadLettered {
		t.Fatal("migration released an oversized event that Kafka cannot accept")
	}
}
