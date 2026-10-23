package durable

import (
	"errors"
	"strings"

	"github.com/redis/go-redis/v9"
)

// PartialError is implemented by the error of a bulk outbox write that knows
// exactly which users did not land. Without it a failed chunk of 500 recipients
// is indistinguishable from 500 failures, and one bad key keeps 499 good ones
// owed; with it the owed set is exact.
type PartialError interface {
	error
	// FailedUsers are the users whose write did not complete.
	FailedUsers() []string
	// RejectedUsers is the subset Redis answered with an error about the write
	// itself (see Rejected) rather than about availability.
	RejectedUsers() []string
}

// AsPartial finds a PartialError in err's chain.
func AsPartial(err error) (PartialError, bool) {
	var pe PartialError
	if errors.As(err, &pe) {
		return pe, true
	}
	return nil, false
}

// Split reduces a failed bulk write to the users still owed and the subset of
// those Redis rejected. An error that does not say (a timeout, a connection
// failure, a test fake) leaves everyone owed and no one rejected, which is the
// conservative reading: it is never grounds to park anyone.
func Split(err error, users []string) (failed, rejected []string) {
	if pe, ok := AsPartial(err); ok {
		return pe.FailedUsers(), pe.RejectedUsers()
	}
	return users, nil
}

// Rejected reports whether err is Redis refusing the command for a reason about
// the command or its key — WRONGTYPE, or a generic ERR reply — so repeating it
// can be expected to fail the same way. Everything about availability or capacity
// (timeouts, connection errors, LOADING, READONLY, CLUSTERDOWN, TRYAGAIN, MOVED,
// ASK, OOM, BUSY, MASTERDOWN, NOREPLICAS, auth, client limits) is NOT rejected:
// those are expected to clear on their own and must never lead to parking.
func Rejected(err error) bool {
	if err == nil {
		return false
	}
	if _, ok := err.(redis.Error); !ok {
		return false
	}
	msg := err.Error()
	switch {
	case strings.HasPrefix(msg, "WRONGTYPE"):
		return true
	case strings.HasPrefix(msg, "ERR "):
		// ERR is Redis's catch-all; a few of its uses are about capacity.
		l := strings.ToLower(msg)
		return !strings.Contains(l, "max number of clients") && !strings.Contains(l, "oom")
	}
	return false
}
