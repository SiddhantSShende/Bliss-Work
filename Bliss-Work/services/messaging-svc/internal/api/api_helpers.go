package api

import (
	"context"
	"encoding/json"
	"net/http"
	"time"

	"github.com/google/uuid"

	mw "github.com/task-board/messaging-svc/internal/middleware"
)

// clearBodyDeadlines lifts the http.Server's blanket ReadTimeout/WriteTimeout
// for the current request only. It exists for the handful of routes whose
// body legitimately runs long relative to the rest of the API — the 100 MB
// attachment upload and the blob-serving downloads — so the server-wide
// timeouts (sized for ordinary JSON request/response) can't abort a slow but
// legitimate transfer. Those routes stay protected by their own bounds
// instead: http.MaxBytesReader on the upload, and the signed-URL grant plus
// authorization recheck on every download.
func clearBodyDeadlines(w http.ResponseWriter) {
	rc := http.NewResponseController(w)
	_ = rc.SetReadDeadline(time.Time{})
	_ = rc.SetWriteDeadline(time.Time{})
}

func writeJSON(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(v)
}

// writeErr emits the canonical error envelope. Status is the HTTP code; the
// ErrorCode is derived from the status by default.
func writeErr(w http.ResponseWriter, code int, msg string) {
	writeErrR(w, nil, code, msg)
}

// writeErrR is the request-aware variant — it picks up the X-Request-Id stamped
// by the RequestID middleware so the body carries `requestId`.
func writeErrR(w http.ResponseWriter, r *http.Request, code int, msg string) {
	if r != nil {
		writeAPIError(w, r, code, httpStatusToCode(code), msg)
		return
	}
	// Fallback when handler didn't pass r (rare). We can still recover the
	// request-id from the response header — RequestID middleware set it as
	// soon as the request entered the stack.
	rid := w.Header().Get(mw.HeaderRequestID)
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(apiErrorBody{
		Error: apiErrorPayload{Code: httpStatusToCode(code), Message: msg, RequestID: rid},
	})
}

func (s *Server) mapErr(w http.ResponseWriter, err error) {
	s.mapErrR(w, nil, err)
}

func (s *Server) mapErrR(w http.ResponseWriter, r *http.Request, err error) {
	status, code, msg := mapStoreError(err)
	rid := mw.RequestIDFromContext(reqCtx(r))
	if rid == "" {
		// r was nil or context didn't carry one; fall back to the response
		// header which the middleware already populated.
		rid = w.Header().Get(mw.HeaderRequestID)
	}
	if status >= 500 {
		s.log.Error("request failed", "err", err, "request_id", rid)
	}
	// TEMPORARY: diagnostic for the "403 Forbidden on conversation reply /
	// channel message / reaction" investigation. mapStoreError's ErrForbidden
	// case is the ONLY branch that returns http.StatusForbidden, so this is
	// the single chokepoint for every such 403 — and jwtauth.Middleware (see
	// its own "authdiag" log) never returns 403 at all, so a request logged
	// here necessarily passed authentication: whatever is wrong is an
	// AUTHORIZATION refusal (not a conversation member, cross-org resource,
	// or a blocked pair), not a missing/invalid bearer token. Correlate by
	// request_id with the client's matching "[authDiag:response]" line and
	// jwtauth's "authdiag" line. Logs only the route and the id — never the
	// error message, request body, or token. Remove once root-caused.
	if status == http.StatusForbidden && r != nil {
		s.log.Info("authdiag", "method", r.Method, "path", r.URL.Path, "request_id", rid, "status", status)
	}
	if r != nil {
		writeAPIError(w, r, status, code, msg)
		return
	}
	// Fallback path; status/code/msg are still canonical, and we recovered rid.
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(apiErrorBody{Error: apiErrorPayload{Code: code, Message: msg, RequestID: rid}})
}

// reqCtx returns r.Context() or context.Background() to keep the logger happy.
func reqCtx(r *http.Request) context.Context {
	if r == nil {
		return context.Background()
	}
	return r.Context()
}

// recoverer is a request-aware panic recoverer that emits the canonical error
// envelope and logs with the request id. Replaces chi.middleware.Recoverer so
// panics don't escape as bare 500s.
func (s *Server) recoverer(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defer func() {
			if rec := recover(); rec != nil {
				s.log.Error("panic", "err", rec, "request_id", mw.RequestIDFromContext(r.Context()), "path", r.URL.Path)
				writeAPIError(w, r, http.StatusInternalServerError, CodeInternalError, "internal error")
			}
		}()
		next.ServeHTTP(w, r)
	})
}

// readyz is the readiness probe. It pings Postgres with a short timeout and
// returns 200 "ready" when the pool is reachable, or the canonical 503 envelope
// when it isn't — so orchestrators stop routing traffic to an unhealthy replica.
func (s *Server) readyz(w http.ResponseWriter, r *http.Request) {
	ctx, cancel := context.WithTimeout(r.Context(), 3*time.Second)
	defer cancel()
	if err := s.store.Pool().Ping(ctx); err != nil {
		s.log.Warn("readyz: database not ready", "err", err, "request_id", mw.RequestIDFromContext(r.Context()))
		writeAPIError(w, r, http.StatusServiceUnavailable, CodeServiceUnavailable, "database not ready")
		return
	}
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write([]byte("ready"))
}

func validUUID(s string) bool {
	_, err := uuid.Parse(s)
	return err == nil
}

// MaxMessageBodyBytes bounds a single chat message.
//
// ── Why a message needs a size at all ────────────────────────────────────────
// This used to be unbounded: every send site checked `body == ""` and nothing
// else, so the only ceiling was smallBody (1 MiB) on the whole request. A body
// is not just stored — it is copied into an outbox row, published as a Kafka
// message, and then written into the replay ZSET of EVERY recipient. So one
// number decided the size of four different things, and it was a megabyte.
//
// Three failures came out of that, and they are all the same root cause:
//
//   - Kafka rejects a message over ~1 MiB. The producer fails the whole write
//     BEFORE sending anything, the outbox marks nothing published, and the next
//     tick re-claims the same head-of-queue row — forever. One message could
//     permanently stop every event in the platform. (The poller now quarantines
//     such a row rather than retrying it, but not producing one is the fix.)
//   - The replay outbox stores the full event per recipient against a Redis
//     with `noeviction`, so a large body times a large channel could fill the
//     instance — taking presence, the node registry and the shared rate-limit
//     buckets down with it.
//   - Every copy is durable: the outbox row, the Kafka log and 7 days of Redis.
//
// ── Why 8 KiB ────────────────────────────────────────────────────────────────
// Sized from what a chat message IS, not from what a request can carry. Slack
// caps a message at 4,000 characters; 8 KiB is comfortably above that even for
// multi-byte scripts, and it makes the worst case arithmetic knowable: a
// 10,000-member channel message costs ~90 MB of Redis rather than ~10 GB, and
// no single event can approach the broker limit.
//
// Counted in BYTES, not runes, because bytes are what Kafka, Postgres and Redis
// actually pay for — a rune limit would let a message of astral-plane
// characters cost four times its stated size.
//
// Attachments are the answer for anything larger, and they already exist: they
// stream to object storage and travel as a reference rather than as an event
// payload.
const MaxMessageBodyBytes = 8 << 10

// validMessageBody reports whether a body is present and within the cap.
// Every send path must use this — see maxbody_test.go, which enumerates the
// routes and fails when a new one forgets.
func validMessageBody(s string) bool {
	return s != "" && len(s) <= MaxMessageBodyBytes
}

// errBodyTooLong is the shared 400 for an over-cap body. One message, so the
// client can show the same thing wherever the send came from.
const errBodyTooLong = "message body exceeds 8192 bytes"
