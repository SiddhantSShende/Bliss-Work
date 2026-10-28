package store

import (
	"context"
	"encoding/json"
	"fmt"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/events"
)

// insertOutbox writes a fully-formed event into the outbox within the given tx.
//
// Writes the outbox row on the CALLER's tx, which already has app.org_id
// (writes) or bypass set; outbox itself is un-policied (no org_id, no RLS
// policy in 0007_rls.sql).
func insertOutbox(ctx context.Context, tx pgx.Tx, key string, payload any) error {
	raw, err := marshalOutboxPayload(payload)
	if err != nil {
		return err
	}
	_, err = tx.Exec(ctx,
		`INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, $2, $3, $4)`,
		uuid.Must(uuid.NewV7()).String(), events.TopicMessaging, key, raw)
	return err
}

// insertOutboxBatch writes many fully-formed events into the outbox in ONE
// round trip, all under the caller's transaction.
//
// The batch form of insertOutbox, and it exists because the row-at-a-time form
// made bulk operations quadratic in round trips: adding 500 people to a channel
// emitted 500 ChannelMemberJoined events and paid a statement for each, inside
// a transaction whose locks and snapshot were held for the whole sequence.
//
// The EVENTS stay individual — each names one person, and batching them into a
// single event would be a contract change for every consumer, for no benefit —
// only the insert is batched. Order is preserved, and every row shares the
// caller's kafka key so per-key ordering on the topic is unchanged.
func insertOutboxBatch(ctx context.Context, tx pgx.Tx, key string, payloads []any) error {
	if len(payloads) == 0 {
		return nil
	}
	ids := make([]string, len(payloads))
	raws := make([][]byte, len(payloads))
	for i, p := range payloads {
		raw, err := marshalOutboxPayload(p)
		if err != nil {
			return err
		}
		ids[i] = uuid.Must(uuid.NewV7()).String()
		raws[i] = raw
	}
	// unnest over parallel arrays: one statement, one parse, one plan, however
	// many rows. WITH ORDINALITY is unnecessary — outbox ordering is by
	// created_at and then by the poller's ORDER BY, and these all share an
	// instant; per-key ordering on Kafka is what actually matters and is
	// preserved by the shared key.
	_, err := tx.Exec(ctx,
		`INSERT INTO outbox (id, topic, kafka_key, payload)
		 SELECT u.id, $2, $3, u.payload
		   FROM unnest($1::uuid[], $4::jsonb[]) AS u(id, payload)`,
		ids, events.TopicMessaging, key, raws)
	return err
}

func marshalOutboxPayload(payload any) ([]byte, error) {
	raw, err := json.Marshal(payload)
	if err != nil {
		return nil, err
	}
	if len(raw) > events.MaxPayloadBytes {
		return nil, fmt.Errorf("outbox event payload is %d bytes; maximum is %d",
			len(raw), events.MaxPayloadBytes)
	}
	return raw, nil
}
