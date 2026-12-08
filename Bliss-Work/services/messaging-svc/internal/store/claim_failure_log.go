package store

import (
	"context"
	"errors"
	"log/slog"

	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/crypto"
)

// errClass reduces an error to a fixed, non-sensitive label for logs. It never returns err.Error():
// decrypt errors can name an org and a key version, key-service errors can wrap transport errors
// (hosts, URLs) and database errors can quote row values.
func errClass(err error) string {
	var pgErr interface{ SQLState() string }
	switch {
	case err == nil:
		return "none"
	case errors.Is(err, ErrExtLeaseLost):
		return "lease_lost"
	case errors.Is(err, context.Canceled), errors.Is(err, context.DeadlineExceeded):
		return "context"
	case errors.Is(err, crypto.ErrUnavailable):
		return "key_service_unavailable"
	case errors.Is(err, crypto.ErrCrypto):
		return "crypto"
	case errors.Is(err, pgx.ErrNoRows):
		return "no_rows"
	case errors.As(err, &pgErr):
		return "database"
	default:
		return "other"
	}
}

// logClaimDecryptFailure records that a claimed row could not be decrypted and what happened when the
// store tried to park it. Observation only: the caller's control flow is unchanged, and no error text
// (which can carry ids, hosts or row values) is logged, only a class.
func logClaimDecryptFailure(what, id, orgID string, decryptErr, parkErr error) {
	if parkErr != nil {
		slog.Warn("claimed row could not be decrypted and could not be parked; row left leased until its lease expires",
			"what", what, "id", id, "org_id", orgID, "decrypt_error_class", errClass(decryptErr), "park_error_class", errClass(parkErr))
		return
	}
	slog.Warn("claimed row could not be decrypted and was parked",
		"what", what, "id", id, "org_id", orgID, "decrypt_error_class", errClass(decryptErr))
}
