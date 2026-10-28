package middleware

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type claimOutcome int

const (
	claimFresh      claimOutcome = iota // this request owns the key and must run
	claimReplay                         // the original finished 2xx
	claimInFlight                       // the original is still running
	claimOtherRoute                     // the key belongs to a different request
)

type claimResult struct {
	outcome claimOutcome
	stored  *storedResponse // set for claimReplay when a response was recorded
}

// claimIdempotencyKey claims (user_id, key) for route in ONE statement: a new
// row, or the takeover of a stale in_progress row left by the same route. When
// the key is already held it reports why, from the row's own state.
func claimIdempotencyKey(ctx context.Context, pool *pgxpool.Pool, userID, key, route string, staleAfter time.Duration) (claimResult, error) {
	if pool == nil {
		return claimResult{}, errors.New("nil pool")
	}
	for attempt := 0; attempt < claimAttempts; attempt++ {
		var claimed bool
		err := pool.QueryRow(ctx, `
			INSERT INTO idempotency_keys AS k (user_id, key, route, state, updated_at)
			VALUES ($1, $2, $3, 'in_progress', now())
			ON CONFLICT (user_id, key) DO UPDATE
			   SET updated_at = now()
			 WHERE k.state = 'in_progress'
			   AND k.route = EXCLUDED.route
			   AND k.updated_at < now() - make_interval(secs => $4)
			RETURNING true`,
			userID, key, route, staleAfter.Seconds()).Scan(&claimed)
		if err == nil {
			return claimResult{outcome: claimFresh}, nil
		}
		if !errors.Is(err, pgx.ErrNoRows) {
			return claimResult{}, err
		}

		var (
			heldRoute, state string
			status           *int32
			ctype            *string
			body             []byte
		)
		err = pool.QueryRow(ctx, `
			SELECT route, state, response_status, response_type, response_body
			  FROM idempotency_keys WHERE user_id = $1 AND key = $2`,
			userID, key).Scan(&heldRoute, &state, &status, &ctype, &body)
		if errors.Is(err, pgx.ErrNoRows) {
			continue // released between our two statements; claim again
		}
		if err != nil {
			return claimResult{}, err
		}
		if heldRoute != "" && heldRoute != route {
			return claimResult{outcome: claimOtherRoute}, nil
		}
		if state == "in_progress" {
			return claimResult{outcome: claimInFlight}, nil
		}
		res := claimResult{outcome: claimReplay}
		if status != nil {
			res.stored = &storedResponse{status: int(*status), body: body}
			if ctype != nil {
				res.stored.contentType = *ctype
			}
		}
		return res, nil
	}
	// The row kept vanishing under us; tell the client to retry shortly.
	return claimResult{outcome: claimInFlight}, nil
}

// completeIdempotencyKey marks a claim done and records the response to replay.
// A nil response stores nothing, so the replay is a bare 204.
func completeIdempotencyKey(ctx context.Context, pool *pgxpool.Pool, userID, key, route string, resp *storedResponse) error {
	if pool == nil {
		return errors.New("nil pool")
	}
	var (
		status *int32
		ctype  *string
		body   []byte
	)
	if resp != nil {
		st := int32(resp.status)
		status = &st
		if resp.contentType != "" {
			ctype = &resp.contentType
		}
		body = resp.body
	}
	_, err := pool.Exec(ctx, `
		UPDATE idempotency_keys
		   SET state = 'done', updated_at = now(),
		       response_status = $4, response_type = $5, response_body = $6
		 WHERE user_id = $1 AND key = $2 AND route = $3 AND state = 'in_progress'`,
		userID, key, route, status, ctype, body)
	return err
}

// releaseIdempotencyKey deletes a claim that never completed, symmetric with
// claimIdempotencyKey. Used to undo a claim when the wrapped handler fails, so
// a legitimate retry with the same key isn't silently dropped. A done claim is
// never touched.
func releaseIdempotencyKey(ctx context.Context, pool *pgxpool.Pool, userID, key string) error {
	if pool == nil {
		return errors.New("nil pool")
	}
	_, err := pool.Exec(ctx,
		`DELETE FROM idempotency_keys WHERE user_id = $1 AND key = $2 AND state = 'in_progress'`,
		userID, key)
	return err
}
