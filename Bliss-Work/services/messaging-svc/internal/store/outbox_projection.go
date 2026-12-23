package store

import (
	"context"

	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/readcache"
)

// UpsertUser stores/updates a user_projection row (from auth user.created).
//
// RLS: this runs in the AuthConsumer — a cross-org BACKGROUND Kafka consumer
// (it projects user.created for every org off one stream). user_projection is
// RLS-protected, so it runs under BYPASS. (The orgID arg is the row's org, not
// a request-scoped caller org, so it is NOT used to scope app.org_id.)
// `email` may be empty — events produced before auth-svc carried the address
// still replay off the topic. NULLIF + COALESCE below keep an empty one from
// blanking an address the backfill already wrote, which is what makes replaying
// the topic safe rather than destructive.
func (s *Store) UpsertUser(ctx context.Context, userID, orgID, username, displayName, email string) error {
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx,
			`INSERT INTO user_projection (user_id, org_id, username, display_name, email)
			 VALUES ($1, $2, $3, $4, NULLIF(lower($5), ''))
			 ON CONFLICT (user_id) DO UPDATE
			 SET org_id = EXCLUDED.org_id, username = EXCLUDED.username, display_name = EXCLUDED.display_name,
			     email = COALESCE(EXCLUDED.email, user_projection.email)`,
			userID, orgID, username, displayName, email)
		return err
	}); err != nil {
		return err
	}
	// AFTER the commit, never before. Invalidating first opens a window in which
	// a concurrent read repopulates the cache from the pre-commit state and then
	// nothing invalidates it again — the stale value would then live for the
	// full TTL rather than being corrected on the next read.
	//
	// This is the signal that makes the read cache worth having: names change
	// only when auth-svc says so, and this consumer is where it says so. Without
	// it the TTL would have to be short enough to be nearly useless.
	readcache.Del(ctx, s.cache, readcache.UserKey(orgID, userID))
	return nil
}

// AnonymiseUser applies account deletion to the projection: the name becomes the tombstone, the email address is
// erased (NULL, not ''), and the row goes inactive. The row itself stays so messages and channels keep resolving
// their sender, now as "Deleted user". Idempotent. Unlike UpsertUser the NULL is explicit: UpsertUser's COALESCE
// deliberately keeps an old address when the event carries none.
//
// The read cache is invalidated AFTER the commit, for the same reason as in UpsertUser: the cache holds the name.
func (s *Store) AnonymiseUser(ctx context.Context, userID, orgID, username, displayName string) error {
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx,
			`INSERT INTO user_projection (user_id, org_id, username, display_name, email, active)
			 VALUES ($1, $2, $3, $4, NULL, false)
			 ON CONFLICT (user_id) DO UPDATE
			 SET username = EXCLUDED.username, display_name = EXCLUDED.display_name, email = NULL, active = false`,
			userID, orgID, username, displayName)
		return err
	}); err != nil {
		return err
	}
	readcache.Del(ctx, s.cache, readcache.UserKey(orgID, userID))
	return nil
}

// SetUserActive flips user_projection.active for a membership lifecycle event
// (user.deactivated / user.reactivated / user.removed).
//
// The row is never deleted: messages, channel memberships and forward chains
// all reference user_id, and their sender names are resolved through this
// projection — dropping the row would blank the history a departed member left
// behind. Same cross-org BYPASS reasoning as UpsertUser above.
//
// Deliberately does NOT invalidate the read cache, and the reason is narrow
// enough to be worth stating: the cache holds only `username` and
// `display_name`, and this touches neither. A deactivated member keeps the name
// their past messages are rendered under — that is the whole point of not
// deleting the row — so there is nothing cached here that has become wrong.
//
// If `active` is ever added to the cached struct, this needs a Del and an orgID
// parameter to build the key with.
func (s *Store) SetUserActive(ctx context.Context, userID string, active bool) error {
	return s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx,
			`UPDATE user_projection SET active = $2 WHERE user_id = $1`,
			userID, active)
		return err
	})
}
