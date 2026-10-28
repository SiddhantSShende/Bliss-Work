package store

import (
	"context"
	"time"

	"github.com/jackc/pgx/v5"
)

// OutboxBacklog is the standing state of the publish queue, read at scrape time.
type OutboxBacklog struct {
	// Pending rows are eligible to be claimed now.
	Pending int64
	// Deferred rows are on backoff after a row-level rejection.
	Deferred int64
	// OldestAgeSeconds is the age of the oldest ELIGIBLE row: unpublished,
	// non-quarantined and not on backoff. It answers "is the publisher keeping up",
	// which is what the stale-event alerts page on. A row deferred after a broker
	// rejection is deliberately excluded: migration 0042 made it non-blocking, so
	// it is not evidence the pipeline is stuck, and it is counted by Deferred
	// instead.
	OldestAgeSeconds float64
}

// OutboxBacklog reads the queue state. One indexed scan of the unpublished rows.
func (s *Store) OutboxBacklog(ctx context.Context) (OutboxBacklog, error) {
	var b OutboxBacklog
	err := s.pool.QueryRow(ctx, `
		SELECT count(*) FILTER (WHERE next_attempt_at IS NULL OR next_attempt_at <= now()),
		       count(*) FILTER (WHERE next_attempt_at > now()),
		       COALESCE(EXTRACT(EPOCH FROM (now() - min(created_at)
		                FILTER (WHERE next_attempt_at IS NULL OR next_attempt_at <= now()))), 0)::float8
		  FROM outbox
		 WHERE published_at IS NULL AND dead_lettered_at IS NULL`).
		Scan(&b.Pending, &b.Deferred, &b.OldestAgeSeconds)
	return b, err
}

// OutboxWakeChannel is the Postgres NOTIFY channel migration 0042's trigger sends
// on after an outbox INSERT commits.
const OutboxWakeChannel = "outbox_wake"

// ListenOutbox blocks, sending a (coalesced) signal on wake each time the outbox
// trigger fires, until ctx ends. It uses its OWN connection rather than one from
// the pool: LISTEN holds a connection for its whole life, and the pool is small
// (10 per replica) and shared with request handling.
//
// The signal is a hint. A notification can be lost — the connection drops, or
// the process was not yet listening — and nothing depends on one arriving; the
// caller's periodic poll still finds every row. `up` is told when the listener
// is established and when it is lost, for the gauge. A lost connection is
// re-established with backoff; this only returns when ctx is done.
func (s *Store) ListenOutbox(ctx context.Context, wake chan<- struct{}, up func(bool), onErr func(error)) {
	backoff := time.Second
	for ctx.Err() == nil {
		err := s.listenOnce(ctx, wake, up)
		up(false)
		if ctx.Err() != nil {
			return
		}
		onErr(err)
		select {
		case <-ctx.Done():
			return
		case <-time.After(backoff):
		}
		backoff = min(backoff*2, 30*time.Second)
	}
}

func (s *Store) listenOnce(ctx context.Context, wake chan<- struct{}, up func(bool)) error {
	conn, err := pgx.ConnectConfig(ctx, s.pool.Config().ConnConfig.Copy())
	if err != nil {
		return err
	}
	defer func() { _ = conn.Close(context.Background()) }()
	if _, err := conn.Exec(ctx, `LISTEN `+OutboxWakeChannel); err != nil {
		return err
	}
	up(true)
	// Anything committed before LISTEN took effect produced no notification for us;
	// wake once so it is not left to the next poll.
	signal(wake)
	for {
		if _, err := conn.WaitForNotification(ctx); err != nil {
			return err
		}
		signal(wake)
	}
}

func signal(wake chan<- struct{}) {
	select {
	case wake <- struct{}{}:
	default: // one is already pending; coalesce
	}
}
