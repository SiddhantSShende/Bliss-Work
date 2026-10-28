package push

import (
	"context"
	"fmt"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Store persists device registrations (table device_tokens, migration 007).
type Store struct{ pool *pgxpool.Pool }

// NewStore wraps the service's existing pool.
func NewStore(pool *pgxpool.Pool) *Store { return &Store{pool: pool} }

// Device is one registration as sent by the app.
type Device struct {
	OrgID      string
	UserID     string
	DeviceID   string
	Token      string
	Platform   string
	AppVersion string
}

// Register records the token for the caller, atomically:
//
//  1. any OTHER token this user previously had for this install is removed (FCM
//     token rotation must replace, not accumulate), and
//  2. the token is upserted on its own uniqueness — if a different user last
//     used this phone, the row moves to the new user, so the previous user stops
//     receiving the new user's notifications.
func (s *Store) Register(ctx context.Context, d Device) error {
	id, err := uuid.NewV7()
	if err != nil {
		return err
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	if _, err := tx.Exec(ctx,
		`DELETE FROM device_tokens WHERE user_id = $1 AND device_id = $2 AND token <> $3`,
		d.UserID, d.DeviceID, d.Token); err != nil {
		return fmt.Errorf("drop rotated token: %w", err)
	}
	if _, err := tx.Exec(ctx,
		`INSERT INTO device_tokens (id, org_id, user_id, device_id, token, platform, app_version, is_active)
		 VALUES ($1, $2, $3, $4, $5, $6, NULLIF($7, ''), true)
		 ON CONFLICT (token) DO UPDATE
		    SET org_id = EXCLUDED.org_id,
		        user_id = EXCLUDED.user_id,
		        device_id = EXCLUDED.device_id,
		        platform = EXCLUDED.platform,
		        app_version = EXCLUDED.app_version,
		        is_active = true,
		        last_seen_at = now()`,
		id, d.OrgID, d.UserID, d.DeviceID, d.Token, d.Platform, d.AppVersion); err != nil {
		return fmt.Errorf("upsert device token: %w", err)
	}
	return tx.Commit(ctx)
}

// Unregister removes the caller's registration for this install (logout). It is
// scoped to user_id so one user can never remove another user's device.
func (s *Store) Unregister(ctx context.Context, userID, deviceID, token string) (int64, error) {
	tag, err := s.pool.Exec(ctx,
		`DELETE FROM device_tokens
		  WHERE user_id = $1 AND (($2 <> '' AND device_id = $2) OR ($3 <> '' AND token = $3))`,
		userID, deviceID, token)
	if err != nil {
		return 0, err
	}
	return tag.RowsAffected(), nil
}

// TokensFor lists the active Android tokens of one user — every device they are
// signed in on.
func (s *Store) TokensFor(ctx context.Context, userID string) ([]string, error) {
	rows, err := s.pool.Query(ctx,
		`SELECT token FROM device_tokens WHERE user_id = $1 AND is_active AND platform = 'android'`, userID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []string
	for rows.Next() {
		var t string
		if err := rows.Scan(&t); err != nil {
			return nil, err
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

// DeleteToken removes a token FCM reported as permanently invalid.
func (s *Store) DeleteToken(ctx context.Context, token string) error {
	_, err := s.pool.Exec(ctx, `DELETE FROM device_tokens WHERE token = $1`, token)
	return err
}

// PurgeOrg removes every registration belonging to a deleted organization, in
// the caller's transaction (same lifecycle as the notifications themselves).
func PurgeOrg(ctx context.Context, tx pgx.Tx, orgID string) error {
	_, err := tx.Exec(ctx, `DELETE FROM device_tokens WHERE org_id = $1`, orgID)
	return err
}
