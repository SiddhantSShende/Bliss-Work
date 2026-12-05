package store

import "context"

// OutboxPendingCount returns the number of outbox rows still waiting to be
// published (published_at IS NULL AND dead_lettered_at IS NULL — the same
// predicate Drain claims on), saturating at limit. The LIMIT inside the
// subquery stops the scan after `limit` rows, so the cost is bounded by the cap
// and not by the table size. Rows leased by an in-flight publish are still
// unpublished and are therefore counted.
func (s *Store) OutboxPendingCount(ctx context.Context, limit int) (int64, error) {
	var n int64
	err := s.pool.QueryRow(ctx,
		`SELECT count(*) FROM (SELECT 1 FROM outbox
		   WHERE published_at IS NULL AND dead_lettered_at IS NULL LIMIT $1) AS pending`, limit).Scan(&n)
	return n, err
}
