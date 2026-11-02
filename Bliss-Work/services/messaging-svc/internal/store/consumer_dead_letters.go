package store

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// A Kafka consumer parks an event here instead of either retrying it forever
// (which wedges the partition behind it) or discarding it. See
// migrations/0041_consumer_dead_letters.sql for the rationale and the encryption
// posture. The table is org-isolated like every org-bearing table; consumers and
// the re-drive tool are cross-org background paths, so they run under BYPASS.

// DeadLetter is one event a consumer gave up retrying.
type DeadLetter struct {
	Consumer      string
	Topic         string
	Partition     int
	Offset        int64
	OrgID         string // "" when the event was unparseable
	EventID       string
	EventType     string
	Reason        string // stable code: retries_exhausted, malformed, permanent_db
	Err           string
	Attempts      int
	Payload       []byte
	FirstFailedAt time.Time
}

// DeadLetterRecord is a stored row with its payload decrypted for re-driving.
type DeadLetterRecord struct {
	ID string
	DeadLetter
	QuarantinedAt time.Time
}

const maxDeadLetterErrRunes = 500

// QuarantineConsumerEvent records an event a consumer is about to commit past
// WITHOUT having applied it. The caller must treat a returned error as "the
// event is not parked" and keep it uncommitted. Idempotent per source
// (consumer, topic, partition, offset): quarantining the same event again — a
// crash between this write and the offset commit — updates the row rather than
// duplicating it, and reopens it if it had been resolved. The identity fields are
// refreshed too: a topic that was recreated reuses offsets, and keeping the old
// event's payload against the new event's coordinates would re-drive the wrong
// event.
func (s *Store) QuarantineConsumerEvent(ctx context.Context, d DeadLetter) error {
	sum := sha256.Sum256(d.Payload)
	var orgArg *string
	if _, err := uuid.Parse(d.OrgID); err == nil {
		orgArg = &d.OrgID
	}
	first := d.FirstFailedAt
	if first.IsZero() {
		first = time.Now().UTC()
	}
	return s.withBypass(ctx, func(tx pgx.Tx) error {
		var enc []byte
		if orgArg != nil {
			var err error
			if enc, err = s.crypto.Encrypt(ctx, tx, d.OrgID, string(d.Payload)); err != nil {
				return fmt.Errorf("encrypt dead-letter payload: %w", err)
			}
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO consumer_dead_letters
			  (id, consumer, topic, kafka_partition, kafka_offset, org_id, event_id, event_type,
			   reason, error, attempts, payload_enc, payload_sha256, first_failed_at)
			VALUES ($1, $2, $3, $4, $5, $6, NULLIF($7, ''), NULLIF($8, ''), $9, $10, $11, $12, $13, $14)
			ON CONFLICT (consumer, topic, kafka_partition, kafka_offset) DO UPDATE
			   SET org_id = EXCLUDED.org_id, event_id = EXCLUDED.event_id, event_type = EXCLUDED.event_type,
			       reason = EXCLUDED.reason, error = EXCLUDED.error, attempts = EXCLUDED.attempts,
			       payload_enc = EXCLUDED.payload_enc, payload_sha256 = EXCLUDED.payload_sha256,
			       first_failed_at = EXCLUDED.first_failed_at,
			       quarantined_at = now(), resolved_at = NULL, resolution = NULL`,
			uuid.Must(uuid.NewV7()).String(), d.Consumer, d.Topic, d.Partition, d.Offset, orgArg,
			d.EventID, d.EventType, d.Reason, truncateRunes(d.Err, maxDeadLetterErrRunes), d.Attempts,
			enc, hex.EncodeToString(sum[:]), first)
		return err
	})
}

// CountUnresolvedDeadLetters is the standing backlog for one consumer, read at
// scrape time so a restart cannot reset it to "all clear".
func (s *Store) CountUnresolvedDeadLetters(ctx context.Context, consumer string) (int64, error) {
	// BYPASS, like every other operator/background read in this file: the table
	// is FORCE ROW LEVEL SECURITY, so a bare pool query as the (non-owner,
	// non-superuser) service role sees no org's rows and the gauge read 0 forever.
	var n int64
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx,
			`SELECT count(*) FROM consumer_dead_letters WHERE consumer = $1 AND resolved_at IS NULL`,
			consumer).Scan(&n)
	})
	return n, err
}

// ListUnresolvedDeadLetters returns up to limit parked events, oldest first,
// with payloads decrypted. A row whose payload was never stored (unparseable
// event) comes back with a nil Payload.
func (s *Store) ListUnresolvedDeadLetters(ctx context.Context, consumer string, limit int) ([]DeadLetterRecord, error) {
	type raw struct {
		rec DeadLetterRecord
		enc []byte
	}
	var pending []raw
	// Warm every (org, DEK version) pair this page needs while the tx (and its
	// pooled connection) is still open — rows here can legitimately span more
	// than one org, same as HydrateMessages — then decrypt after commit with
	// no connection held. See warmMessageBodyVersions' doc comment.
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		pending = nil
		rows, err := tx.Query(ctx, `
			SELECT id::text, consumer, topic, kafka_partition, kafka_offset, COALESCE(org_id::text, ''),
			       COALESCE(event_id, ''), COALESCE(event_type, ''), reason, error, attempts,
			       payload_enc, first_failed_at, quarantined_at
			  FROM consumer_dead_letters
			 WHERE consumer = $1 AND resolved_at IS NULL
			 ORDER BY quarantined_at, kafka_partition, kafka_offset
			 LIMIT $2`, consumer, limit)
		if err != nil {
			return err
		}
		for rows.Next() {
			var r raw
			d := &r.rec
			if err := rows.Scan(&d.ID, &d.Consumer, &d.Topic, &d.Partition, &d.Offset, &d.OrgID,
				&d.EventID, &d.EventType, &d.Reason, &d.Err, &d.Attempts, &r.enc,
				&d.FirstFailedAt, &d.QuarantinedAt); err != nil {
				rows.Close()
				return err
			}
			pending = append(pending, r)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return err
		}

		versionsByOrg := map[string]map[int]struct{}{}
		for _, r := range pending {
			if len(r.enc) == 0 || r.rec.OrgID == "" {
				continue
			}
			v, ok := s.crypto.PeekVersion(r.enc)
			if !ok {
				continue
			}
			if versionsByOrg[r.rec.OrgID] == nil {
				versionsByOrg[r.rec.OrgID] = map[int]struct{}{}
			}
			versionsByOrg[r.rec.OrgID][v] = struct{}{}
		}
		for orgID, versions := range versionsByOrg {
			if err := s.crypto.WarmVersions(ctx, tx, orgID, versions); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return nil, err
	}

	out := make([]DeadLetterRecord, 0, len(pending))
	for _, r := range pending {
		if len(r.enc) > 0 && r.rec.OrgID != "" {
			plain, err := s.crypto.DecryptCached(r.rec.OrgID, r.enc)
			if err != nil {
				return nil, fmt.Errorf("decrypt dead letter %s: %w", r.rec.ID, err)
			}
			r.rec.Payload = []byte(plain)
		}
		out = append(out, r.rec)
	}
	return out, nil
}

// ResolveDeadLetter closes a parked event once it has been re-applied or an
// operator has decided it needs no action. The row is kept, with how it ended.
func (s *Store) ResolveDeadLetter(ctx context.Context, id, resolution string) error {
	return s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx,
			`UPDATE consumer_dead_letters SET resolved_at = now(), resolution = $2
			  WHERE id = $1 AND resolved_at IS NULL`, id, resolution)
		return err
	})
}
