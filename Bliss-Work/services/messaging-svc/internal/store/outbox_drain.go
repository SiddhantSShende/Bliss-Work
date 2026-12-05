package store

import (
	"context"
	"errors"
	"time"

	"github.com/google/uuid"
)

// NOTE on RLS for this file: outbox, consumed_events, consumed_events_inbox_tasks
// have NO org_id and get NO RLS policy in 0007_rls.sql, so Drain / DeadLetterCount
// need no GUC and stay plain pool ops.

// DrainUnpublished claims up to limit unpublished rows and hands the WHOLE
// BATCH to publish, in insertion order, marking them all once it succeeds.
//
// Claim and mark share ONE transaction, which is what lets `FOR UPDATE SKIP
// LOCKED` do its job: a second replica takes a different batch instead of
// re-publishing this one. (The previous shape — a bare pool Query followed by
// per-row Exec — could not be fixed by adding the clause alone, because outside
// an explicit transaction each statement commits on its own and the row locks
// would be gone before the first message was produced.)
//
// ── Why the batch, and not a row at a time ───────────────────────────────────
// This used to hand rows over one by one, which forced the caller into one
// Kafka write per row. A single-message write waits out the producer's batch
// timeout before it flushes, so the poller was pinned at roughly one message
// per BatchTimeout — around 20 events a second, for every event in the product.
// Handing over the slice lets the caller make one WriteMessages call, which is
// what notification-svc's publisher has always done.
//
// The trade is that the batch is now ALL-OR-NOTHING rather than committing the
// successful prefix: if publish fails, nothing is marked and the next tick
// retries the whole batch. Some of those rows may already be on the wire, so a
// retry can re-produce them — which is fine, because every consumer in the
// platform dedups on eventId and this is an at-least-once pipeline by design.
// Order is preserved either way, since the retry re-reads in created_at order.
//
// ── Why a permanent failure no longer stops the queue ────────────────────────
// "Retry the whole batch next tick" is right for a broker blip and catastrophic
// for a row the broker will never accept: the claim is `ORDER BY created_at`,
// so an unpublishable row is at the head of the queue on every tick, and every
// event behind it — across every topic and every organisation — stops with it,
// indefinitely. That is one bad row causing a total platform event outage, and
// producing one only took a large enough message body.
//
// So a failure is now classified rather than assumed transient. Oversized rows
// are quarantined before they are offered to the producer at all, because the
// producer rejects the ENTIRE WriteMessages call on one oversized message
// (kafka-go returns MessageTooLargeError without sending anything) — so one
// such row would otherwise also block the 499 healthy rows sharing its batch.
// Everything else gets an attempt counter and is quarantined once it is clear
// it will not drain.
//
// Quarantined rows are marked, never deleted: an event that could not be
// published is the only remaining copy of something a consumer needed to see.
func (s *Store) DrainUnpublished(
	ctx context.Context, limit int, opts DrainOptions, publish func([]OutboxRow) error,
) (DrainStats, error) {
	return s.Drain(ctx, limit, opts, func(rows []OutboxRow) PublishOutcome {
		return PublishOutcome{BatchErr: publish(rows)}
	})
}

// Drain is DrainUnpublished for a publisher that can report row-level outcomes.
//
// Rows the broker accepted are marked published even when others in the same
// batch were rejected, so one bad row can no longer hold back the 499 healthy rows
// claimed with it (previously the whole batch was rolled back and re-claimed, in
// the same order, on every tick). The rejected rows are updated in the SAME
// transaction that holds their locks — attempts, last error and, for a failure
// about the row itself, next_attempt_at — so none of that bookkeeping can be lost
// to a rollback. A whole-call failure keeps the old all-or-nothing behaviour.
func (s *Store) Drain(
	ctx context.Context, limit int, opts DrainOptions, publish func([]OutboxRow) PublishOutcome,
) (DrainStats, error) {
	var stats DrainStats
	owner := uuid.NewString()

	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return stats, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	// Serialise the CLAIM (claim -> lease -> commit, milliseconds; NOT the publish) across replicas. Without it, replica B can run its claim
	// statement while A's lease is still uncommitted: B cannot see A's lease, so the "live key" filter below does not exclude the key,
	// and B claims the NEWER rows of a key whose OLDER rows A is about to publish -> per-key order inversion (measured: 4 of 8 two-replica
	// runs delivered a key out of order once the claim became claim+lease+commit round trips). The lock is transaction-scoped, so it is
	// released at the claim's commit/rollback or if this process dies; once A's lease is committed, B's claim sees it and skips the key.
	// Different keys still publish concurrently across replicas.
	if _, err := tx.Exec(ctx, `SELECT pg_advisory_xact_lock(hashtext($1)::bigint)`, "messaging-svc:outbox-claim"); err != nil {
		return stats, err
	}

	rows, err := tx.Query(ctx,
		`WITH live AS MATERIALIZED (SELECT DISTINCT kafka_key FROM outbox
		                             WHERE lease_until > now() AND published_at IS NULL AND dead_lettered_at IS NULL)
		 SELECT id, topic, kafka_key, payload FROM outbox
		 WHERE published_at IS NULL AND dead_lettered_at IS NULL
		   AND (next_attempt_at IS NULL OR next_attempt_at <= now())
		   AND (lease_until IS NULL OR lease_until <= now())
		   AND NOT EXISTS (SELECT 1 FROM live WHERE live.kafka_key = outbox.kafka_key)
		 ORDER BY created_at LIMIT $1
		 FOR UPDATE SKIP LOCKED`, limit)
	if err != nil {
		return stats, err
	}
	// Buffer before publishing: a Kafka write while this cursor is open would
	// hit "conn busy" on the same transaction.
	var claimed []OutboxRow
	for rows.Next() {
		var r OutboxRow
		if err := rows.Scan(&r.ID, &r.Topic, &r.Key, &r.Payload); err != nil {
			rows.Close()
			return stats, err
		}
		claimed = append(claimed, r)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return stats, err
	}
	if len(claimed) == 0 {
		return stats, nil
	}

	// Split before producing. An oversized row is knowable from its length, so
	// it is quarantined here rather than after N round trips that could not
	// have worked — and, decisively, rather than being handed to a producer
	// that would refuse the whole batch because of it.
	batch := claimed[:0:0]
	var oversize []OutboxRow
	for _, r := range claimed {
		if opts.MaxPayloadBytes > 0 && len(r.Payload) > opts.MaxPayloadBytes {
			oversize = append(oversize, r)
			continue
		}
		batch = append(batch, r)
	}

	if len(oversize) > 0 {
		ids := rowIDs(oversize)
		if _, err := tx.Exec(ctx,
			`UPDATE outbox
			    SET dead_lettered_at = now(),
			        publish_error = 'payload ' || octet_length(payload::text) ||
			                        ' bytes exceeds the ' || $2 || ' byte publish limit'
			  WHERE id = ANY($1)`, ids, opts.MaxPayloadBytes); err != nil {
			return stats, err
		}
		stats.DeadLettered = len(oversize)
	}

	if len(batch) == 0 {
		// Nothing sendable, but the quarantine above must persist or the same
		// rows block the queue again on the next tick.
		return stats, tx.Commit(ctx)
	}
	if _, err := tx.Exec(ctx,
		`UPDATE outbox SET lease_owner = $2, lease_until = now() + interval '30 seconds'
		  WHERE id = ANY($1) AND published_at IS NULL AND dead_lettered_at IS NULL`, rowIDs(batch), owner); err != nil {
		return stats, err
	}
	if err := tx.Commit(ctx); err != nil {
		return stats, err
	}

	// Produce. Only rows that actually reached Kafka get marked, so a failure
	// here leaves every one of them unpublished for the next tick.
	// A publish may outlast the 30 s lease: keep the claim alive (owner-fenced, own short statement per renewal, nothing held
	// open across the broker call). Stops with the publish; it never publishes or completes, so at-least-once is unchanged.
	renewCtx, stopRenewal := context.WithCancel(ctx)
	defer stopRenewal()
	go s.renewLease(renewCtx, owner)
	outcome := publish(batch)
	stopRenewal()
	if perr := outcome.BatchErr; perr != nil && ctx.Err() != nil {
		// The worker is being cancelled or shut down: that is not a broker verdict, so no attempt is charged — but the rows are
		// leased to US and the cancelled ctx cannot release them. Release on a detached, bounded context, otherwise a restarted
		// worker finds its predecessor's rows leased and publishes nothing for LeaseSeconds.
		rctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
		defer cancel()
		_, rerr := s.pool.Exec(rctx,
			`UPDATE outbox SET lease_owner = NULL, lease_until = NULL
			  WHERE lease_owner = $1 AND published_at IS NULL AND dead_lettered_at IS NULL`, owner)
		return stats, errors.Join(perr, rerr)
	} else if perr != nil {
		// Roll back the claim so the locks are released and the rows stay
		// unpublished, then record the attempt SEPARATELY — the counter has to
		// survive a rollback or it can never reach the quarantine threshold.
		n, cerr := s.recordPublishFailure(ctx, rowIDs(batch), owner, perr, opts.MaxAttempts)
		stats.DeadLettered += n
		// The publish error is the one worth reading, so it comes first; the
		// bookkeeping error is joined rather than swallowed because losing the
		// attempt counter is what would silently restore retry-forever.
		return stats, errors.Join(perr, cerr)
	}

	okIDs := make([]string, 0, len(batch))
	for _, r := range batch {
		if _, bad := outcome.Failed[r.ID]; !bad {
			okIDs = append(okIDs, r.ID)
		}
	}
	completion, err := s.pool.Begin(ctx)
	if err != nil {
		return stats, err
	}
	defer func() { _ = completion.Rollback(ctx) }()
	if len(okIDs) > 0 {
		lat, err := completion.Query(ctx,
			`UPDATE outbox SET published_at = now(), next_attempt_at = NULL, lease_owner = NULL, lease_until = NULL WHERE id = ANY($1) AND lease_owner = $2
			 RETURNING EXTRACT(EPOCH FROM (now() - created_at))::float8`, okIDs, owner)
		if err != nil {
			return stats, err
		}
		for lat.Next() {
			var secs float64
			if err := lat.Scan(&secs); err != nil {
				lat.Close()
				return stats, err
			}
			stats.PublishLatencies = append(stats.PublishLatencies, time.Duration(secs*float64(time.Second)))
		}
		lat.Close()
		if err := lat.Err(); err != nil {
			return stats, err
		}
	}
	if len(outcome.Failed) > 0 {
		ids := make([]string, 0, len(outcome.Failed))
		errs := make([]string, 0, len(outcome.Failed))
		defers := make([]bool, 0, len(outcome.Failed))
		for id, f := range outcome.Failed {
			ids = append(ids, id)
			errs = append(errs, truncateErr(f.Err))
			defers = append(defers, f.Defer)
			if f.Defer {
				stats.Deferred++
			}
		}
		stats.Failed = len(ids)
		// The first two rejections keep the normal pace (a leader election clears in
		// seconds); from the third the delay doubles from 1 s, capped at five minutes.
		// The exponent is row_rejections (migration 0043): consecutive rejections of
		// THIS row by the broker. It is deliberately not publish_attempts, which
		// whole-batch outages also drive up (a 5-minute outage is ~600 attempts, which
		// would put the first real rejection straight on the 5-minute cap). Both are
		// the values BEFORE this increment.
		if _, err := completion.Exec(ctx, `
			UPDATE outbox o
			   SET publish_attempts = o.publish_attempts + 1,
			       row_rejections   = o.row_rejections + 1,
			       publish_error    = f.err,
			       next_attempt_at  = CASE WHEN f.defer AND o.row_rejections >= 2
			           THEN now() + make_interval(secs => LEAST(power(2, LEAST(o.row_rejections - 2, 8))::int, 300))
			           ELSE o.next_attempt_at END,
			       lease_owner = NULL,
			       lease_until = NULL
			  FROM unnest($1::uuid[], $2::text[], $3::bool[]) AS f(id, err, defer)
		 WHERE o.id = f.id AND o.lease_owner = $4`, ids, errs, defers, owner); err != nil {
			return stats, err
		}
	}
	// Commit also releases the row locks. If it fails the rows are already on
	// the wire and stay unpublished, so a later tick re-produces them — the
	// same rare at-least-once duplicate the batch semantics above describe.
	if err := completion.Commit(ctx); err != nil {
		stats.PublishLatencies = nil
		return stats, err
	}
	stats.Published = len(okIDs)
	return stats, nil
}

func truncateErr(err error) string {
	if err == nil {
		return ""
	}
	s := err.Error()
	if len(s) > 500 {
		s = s[:500]
	}
	return s
}

// recordPublishFailure bumps the attempt counter for a failed batch and
// quarantines any row that has now exhausted it.
//
// Runs in its OWN transaction, deliberately: the caller has just rolled back the
// claim (so the rows are unlocked and still unpublished, which is what preserves
// at-least-once), and a counter written inside that rolled-back transaction
// would be discarded — leaving the row on a permanent retry loop with a
// permanently zero attempt count.
//
// Returns how many rows were quarantined by this call.
func (s *Store) recordPublishFailure(
	ctx context.Context, ids []string, owner string, cause error, maxAttempts int,
) (int, error) {
	if len(ids) == 0 {
		return 0, nil
	}
	// Truncated: this lands in a text column that a human reads, and a broker
	// error can carry a very long message.
	reason := cause.Error()
	if len(reason) > 500 {
		reason = reason[:500]
	}

	if maxAttempts <= 0 {
		_, err := s.pool.Exec(ctx,
			`UPDATE outbox SET publish_attempts = publish_attempts + 1, publish_error = $3, lease_owner = NULL, lease_until = NULL
			  WHERE id = ANY($1) AND lease_owner = $2 AND published_at IS NULL`, ids, owner, reason)
		return 0, err
	}

	// ── One UPDATE per row, not two CTEs ─────────────────────────────────────
	// This was a `WITH bumped AS (UPDATE ...), dead AS (UPDATE ... FROM bumped)`
	// pair, and it silently did nothing: Postgres will not modify the same row
	// twice in a single statement, so the second UPDATE matched the rows the
	// first had already touched and skipped every one of them. The counter went
	// up forever and NOTHING was ever quarantined — which is precisely the
	// retry-forever wedge this function exists to end, reintroduced by the fix
	// for it. Verified against Postgres 17: the two-CTE form reports 0.
	//
	// A single UPDATE with a CASE decides both things at once, and RETURNING
	// sees the NEW row, so the count comes back from the same statement. The
	// outer SELECT only READS the CTE, so no row is written twice.
	var quarantined int
	err := s.pool.QueryRow(ctx,
		`WITH bumped AS (
		     UPDATE outbox
		        SET publish_attempts = publish_attempts + 1,
		            publish_error    = $3,
		            lease_owner     = NULL,
		            lease_until     = NULL,
		            dead_lettered_at = CASE
			                WHEN publish_attempts + 1 >= $4 THEN now()
		                ELSE dead_lettered_at
		            END
		      WHERE id = ANY($1) AND lease_owner = $2 AND published_at IS NULL AND dead_lettered_at IS NULL
		  RETURNING dead_lettered_at
		 )
		 SELECT count(*) FROM bumped WHERE dead_lettered_at IS NOT NULL`,
		ids, owner, reason, maxAttempts).Scan(&quarantined)
	return quarantined, err
}

// DeadLetterCount reports how many rows are currently quarantined, for the
// readiness/metrics surface. A non-zero value means events were accepted from a
// user and will never reach a consumer, which is worth paging on.
func (s *Store) DeadLetterCount(ctx context.Context) (int64, error) {
	var n int64
	err := s.pool.QueryRow(ctx,
		`SELECT count(*) FROM outbox WHERE dead_lettered_at IS NOT NULL`).Scan(&n)
	return n, err
}

func rowIDs(rows []OutboxRow) []string {
	ids := make([]string, len(rows))
	for i, r := range rows {
		ids[i] = r.ID
	}
	return ids
}

// leaseRenewInterval is how often a live claim's lease is extended (a third of the 30 s lease); a variable so tests can shorten it.
var leaseRenewInterval = 10 * time.Second

const leaseRenewMax = 5 * time.Minute // a publish is bounded by the producer timeout; never renew forever

// renewLease extends the lease of every still-unpublished row held by owner until ctx ends, the claim is gone (completed,
// released or reclaimed by another owner: 0 rows) or leaseRenewMax passes. A failed renewal is retried on the next tick.
func (s *Store) renewLease(ctx context.Context, owner string) {
	t := time.NewTicker(leaseRenewInterval)
	defer t.Stop()
	deadline := time.Now().Add(leaseRenewMax)
	for time.Now().Before(deadline) {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
		tag, err := s.pool.Exec(ctx,
			`UPDATE outbox SET lease_until = now() + interval '30 seconds'
			  WHERE lease_owner = $1 AND published_at IS NULL AND dead_lettered_at IS NULL`, owner)
		if err == nil && tag.RowsAffected() == 0 {
			return
		}
	}
}
