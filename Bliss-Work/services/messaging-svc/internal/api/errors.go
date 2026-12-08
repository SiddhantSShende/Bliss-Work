// errors.go: canonical JSON error envelope used by every messaging-svc response.
//
// Shape (matches packages/shared/src/types/errors.ts ApiErrorBody):
//
//	{ "error": { "code": "...", "message": "...", "requestId": "...", "details": {...} } }
//
// The same shape is emitted by all Task-Board services so the frontend can
// surface `requestId` to the user and the support team can pin a trace.
package api

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"

	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/metrics"
	mw "github.com/task-board/messaging-svc/internal/middleware"
	"github.com/task-board/messaging-svc/internal/recurrence"
	"github.com/task-board/messaging-svc/internal/store"
)

// ErrorCode is the snake_case machine-readable error label.
type ErrorCode string

const (
	CodeBadRequest         ErrorCode = "bad_request"
	CodeUnauthorized       ErrorCode = "unauthorized"
	CodeForbidden          ErrorCode = "forbidden"
	CodeNotFound           ErrorCode = "not_found"
	CodeConflict           ErrorCode = "conflict"
	CodeCallSessionActive  ErrorCode = "call_session_active"
	CodeCallEnded          ErrorCode = "call_ended"
	CodeShareActive        ErrorCode = "share_active"
	CodeValidationError    ErrorCode = "validation_error"
	CodeRateLimited        ErrorCode = "rate_limited"
	CodePayloadTooLarge    ErrorCode = "payload_too_large"
	CodeInternalError      ErrorCode = "internal_error"
	CodeServiceUnavailable ErrorCode = "service_unavailable"
	CodeGatewayTimeout     ErrorCode = "gateway_timeout"
	CodeUnsupportedMedia   ErrorCode = "unsupported_media"
	CodePreviewFailed      ErrorCode = "preview_failed"
)

type apiErrorBody struct {
	Error apiErrorPayload `json:"error"`
}

type apiErrorPayload struct {
	Code      ErrorCode      `json:"code"`
	Message   string         `json:"message"`
	RequestID string         `json:"requestId"`
	Details   map[string]any `json:"details,omitempty"`
}

// writeAPIError emits the canonical error envelope.
func writeAPIError(w http.ResponseWriter, r *http.Request, status int, code ErrorCode, message string) {
	writeAPIErrorDetails(w, r, status, code, message, nil)
}

// writeAPIErrorDetails is writeAPIError plus the machine-readable `details`
// object of the envelope (e.g. the limit a request ran into).
func writeAPIErrorDetails(w http.ResponseWriter, r *http.Request, status int, code ErrorCode, message string, details map[string]any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(apiErrorBody{
		Error: apiErrorPayload{
			Code:      code,
			Message:   message,
			RequestID: mw.RequestIDFromContext(r.Context()),
			Details:   details,
		},
	})
}

// httpStatusToCode is the default mapping when a handler hasn't picked a code.
func httpStatusToCode(status int) ErrorCode {
	switch {
	case status == http.StatusBadRequest:
		return CodeBadRequest
	case status == http.StatusUnauthorized:
		return CodeUnauthorized
	case status == http.StatusForbidden:
		return CodeForbidden
	case status == http.StatusNotFound:
		return CodeNotFound
	case status == http.StatusConflict:
		return CodeConflict
	case status == http.StatusUnprocessableEntity:
		return CodeValidationError
	case status == http.StatusTooManyRequests:
		return CodeRateLimited
	case status == http.StatusRequestEntityTooLarge:
		return CodePayloadTooLarge
	case status == http.StatusGatewayTimeout:
		return CodeGatewayTimeout
	case status == http.StatusServiceUnavailable:
		return CodeServiceUnavailable
	case status >= 500:
		return CodeInternalError
	default:
		return CodeBadRequest
	}
}

// mapStoreError translates known store errors to canonical (status, code, message).
func mapStoreError(err error) (int, ErrorCode, string) {
	switch {
	case errors.Is(err, store.ErrLastOwner):
		// 409, not 500: the request was well-formed and the caller was allowed
		// to make it — it just would have left the channel with no owner. The
		// client shows "transfer ownership first", which a 500 could not.
		return http.StatusConflict, CodeConflict,
			"a channel must keep an owner — transfer ownership first"
	case errors.Is(err, store.ErrAlreadyRecording):
		// 409, not the generic 503 startCallRecording otherwise answers with:
		// the request was well-formed and the caller was entitled to make it —
		// somebody else's request just won the race to record this call first
		// (see idx_call_recordings_one_active_per_call, 0029). Indistinguishable
		// from an SFU outage would tell the caller to retry a request that is
		// not going to succeed differently.
		return http.StatusConflict, CodeConflict, "recording already in progress"
	case errors.Is(err, store.ErrCallSessionActive):
		return http.StatusConflict, CodeCallSessionActive, "this call is active on another device"
	case errors.Is(err, recurrence.ErrInvalid):
		// 400: the rule is the caller's own input and the message says which part
		// of it is wrong ("weekly recurrence needs at least one weekday").
		return http.StatusBadRequest, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrMeetingTooLarge):
		return http.StatusBadRequest, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrBlobGone):
		// 409: the upload itself was fine; a concurrent removal unlinked the
		// shared bytes while it was being recorded. Uploading again works.
		return http.StatusConflict, CodeConflict, err.Error()
	case errors.Is(err, store.ErrCallFull):
		// 409: well-formed and allowed, but the call is at its limit — the client
		// can say so, and nothing about retrying the same request changes it.
		return http.StatusConflict, CodeConflict, err.Error()
	case errors.Is(err, store.ErrTooManySeries):
		// 409: well-formed and allowed, but the organiser is at the limit — a state
		// the client can resolve by cancelling one.
		return http.StatusConflict, CodeConflict, err.Error()
	case errors.Is(err, store.ErrSeriesCancelled):
		// 409: well-formed, and the caller organised it — it just no longer exists
		// to be changed.
		return http.StatusConflict, CodeConflict, err.Error()
	case errors.Is(err, store.ErrForbidden):
		return http.StatusForbidden, CodeForbidden, "forbidden"
	case errors.Is(err, store.ErrTaskDiscussionTargetRequired):
		return http.StatusBadRequest, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrMixedForwardScope):
		// 400, not 403: the caller can read every source message named — the
		// request just asks for an order (chronological, across two scopes)
		// that does not exist.
		return http.StatusBadRequest, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrSelfCall):
		// 400, not 403 or 500: the request is simply nonsensical — there is
		// no peer to ring — not a permission problem or a server fault.
		return http.StatusBadRequest, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrInviteInvalid):
		// 404, not 403. A 403 would confirm the token names a real meeting,
		// turning this endpoint into an oracle for guessing links; and the
		// store deliberately collapses unknown/expired/revoked/spent into one
		// error so the status cannot distinguish them either.
		return http.StatusNotFound, CodeNotFound, "this invite link is no longer valid"
	case errors.Is(err, store.ErrCallEnded):
		// 409 with its own code, not the generic "conflict": a client opening a
		// meeting that is over has to say "this meeting has ended", and must be
		// able to tell that apart from every other 409 without matching on the
		// message. Never a 403 — the caller is allowed here, there is just
		// nothing left to join. Authorization failures stay 403.
		return http.StatusConflict, CodeCallEnded, "this call has already ended"
	case errors.Is(err, store.ErrCallNotStarted):
		// 409, and pointedly not 403: the caller is entitled to be here, the
		// call simply has not been opened yet. A 403 would read as "you are not
		// allowed in this call", which is the opposite of what is true of
		// someone sitting in its waiting room.
		return http.StatusConflict, CodeConflict, "this call has not started yet"
	case errors.Is(err, store.ErrShareAlreadyActive):
		// Its own code, not the generic "conflict": the client needs to tell
		// "someone else is presenting" apart from every other 409 — recording
		// the error, rolling back the local publish and showing a specific
		// message, rather than treating it the same as e.g. a call that has
		// not started — without matching on the message text.
		return http.StatusConflict, CodeShareActive, "another participant is already sharing their screen"
	case errors.Is(err, store.ErrShareSourceInvalid):
		return http.StatusBadRequest, CodeValidationError,
			"source must be screen, window or tab"
	case errors.Is(err, store.ErrNoInviteForKind):
		// A channel call has no link by design — the channel IS the guest list.
		return http.StatusBadRequest, CodeBadRequest,
			"only meetings can be joined by link; a channel call is open to its channel members"
	// ── Call transcript (chat / notes) ────────────────────────
	// Same reasoning as the mail cases below: a malformed request and one
	// ErrForbidden refuses are different failures, and a client cannot act
	// on "forbidden" for a message it merely typed too much of.
	case errors.Is(err, store.ErrTranscriptTextInvalid),
		errors.Is(err, store.ErrTranscriptEntryIDInvalid),
		errors.Is(err, store.ErrTranscriptCursorInvalid):
		return http.StatusUnprocessableEntity, CodeValidationError, err.Error()
	case errors.Is(err, livekit.ErrNotConfigured):
		// 503 with an internal_error code was self-contradictory: the envelope
		// said "we broke" about a state that is simply how this deployment is
		// configured. Clients switch on the CODE.
		return http.StatusServiceUnavailable, CodeServiceUnavailable,
			"calling is not configured on this deployment"
	case errors.Is(err, livekit.ErrEgressNotConfigured):
		// Recording needs LiveKit Egress, a separate process this deployment may
		// not run (see docs/OPERATIONS.md §11). Without this case the error fell
		// through to the default and the button reported a 500 "internal error"
		// — which is both alarming and untrue, and gave the UI nothing to say
		// beyond "couldn't change the recording".
		return http.StatusServiceUnavailable, CodeServiceUnavailable,
			"recording is not enabled on this deployment"
	// ── Mail composition ────────────────────────────────────────────────
	// Each of these names a specific field the composer can point at, which is
	// the whole reason they are distinct errors rather than one "bad request":
	// "could not send" is not an answer anyone can act on.
	case errors.Is(err, store.ErrMailNoRecipients):
		return http.StatusUnprocessableEntity, CodeValidationError,
			"add at least one recipient"
	case errors.Is(err, store.ErrMailTooManyAddrs):
		return http.StatusUnprocessableEntity, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrMailSubjectTooLong),
		errors.Is(err, store.ErrMailBodyTooLong):
		return http.StatusUnprocessableEntity, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrMailInvalidAddress):
		// err.Error() names the offending address so the composer can highlight
		// that chip. Safe to echo: it is the caller's own input.
		return http.StatusUnprocessableEntity, CodeValidationError, err.Error()
	case errors.Is(err, store.ErrMailNoDeliverable):
		return http.StatusUnprocessableEntity, CodeValidationError,
			"none of these addresses could be delivered to"
	case errors.Is(err, store.ErrMailAlreadySent):
		// 409, not 400: the request was well-formed and the caller was entitled
		// to make it — the mail has simply already left.
		return http.StatusConflict, CodeConflict, "this mail has already been sent"
	case errors.Is(err, store.ErrNotFound):
		return http.StatusNotFound, CodeNotFound, "not found"
	case errors.Is(err, store.ErrQuotaExceeded):
		return http.StatusRequestEntityTooLarge, CodePayloadTooLarge, "upload quota exceeded"
	case errors.Is(err, pgx.ErrNoRows):
		return http.StatusNotFound, CodeNotFound, "not found"
	case errors.Is(err, context.Canceled):
		// 499 client-closed-request (nginx convention)
		return 499, CodeBadRequest, "client closed request"
	case errors.Is(err, context.DeadlineExceeded):
		return http.StatusGatewayTimeout, CodeGatewayTimeout, "request timed out"
	default:
		return http.StatusInternalServerError, CodeInternalError, "internal error"
	}
}

// callFailReason classifies an error from the call-join path into the
// bounded taxonomy metrics.CallFailedTotal accepts. Deliberately separate
// from mapStoreError: that function's job is picking an HTTP status and a
// user-facing message, and several of its distinctions do not matter for a
// metric label (ErrCallEnded and ErrCallNotStarted are different 409s for a
// user, but the same "the call isn't joinable right now" reason for an
// alert). Kept here, not in the metrics package, so the package that reads
// store/livekit error sentinels is the package that already imports
// store/livekit — metrics stays a leaf package with no reason to import
// either (see metrics/calls.go's own doc comment).
func callFailReason(err error) string {
	switch {
	case errors.Is(err, store.ErrForbidden):
		return metrics.FailReasonPermissionDenied
	case errors.Is(err, store.ErrCallEnded), errors.Is(err, store.ErrCallNotStarted), errors.Is(err, store.ErrCallSessionActive):
		return metrics.FailReasonCallUnavailable
	case errors.Is(err, livekit.ErrNotConfigured):
		return metrics.FailReasonLiveKitConnection
	default:
		return metrics.FailReasonServerError
	}
}
