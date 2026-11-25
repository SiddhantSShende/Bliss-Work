package api

import (
	"context"
	"fmt"
	"net/http"
	"sync"
	"time"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/config"
	"github.com/task-board/messaging-svc/internal/extmail/entitle"
	"github.com/task-board/messaging-svc/internal/store"
)

// Meeting-length governance.
//
//	Free (TRIAL, no access, or anything we cannot verify)  60 minutes
//	Paid (PAID, or an owner-granted COMPLIMENTARY)         180 minutes
//
// The plan comes from auth-svc's entitlement service — the one place billing
// state is resolved — never from the request or the JWT. If auth-svc cannot be
// reached the org is treated as free: a paid org is briefly capped at 60
// minutes, an unverifiable one is never granted 180.
//
// Only NEW meetings and later duration-changing writes are checked; a meeting
// that already exists keeps the end time it was given.
const (
	FreeMeetingMinutes = 60
	PaidMeetingMinutes = 180
)

// CodeMeetingDurationExceedsPlan is the machine-readable label of a refusal; the
// maximum travels in details.maxMinutes so the client can say what is allowed.
const CodeMeetingDurationExceedsPlan ErrorCode = "meeting_duration_exceeds_plan"

type planFetcher func(ctx context.Context, orgID string) (entitle.OrgEntitlement, error)

type meetingLimiter struct {
	fetch planFetcher
	ttl   time.Duration
	now   func() time.Time

	mu    sync.Mutex
	cache map[string]cachedLimit
}

type cachedLimit struct {
	minutes int
	until   time.Time
}

func newMeetingLimiter(fetch planFetcher, ttl time.Duration) *meetingLimiter {
	return &meetingLimiter{fetch: fetch, ttl: ttl, now: time.Now, cache: map[string]cachedLimit{}}
}

// minutesFor maps an entitlement to the cap. Pure, so the policy is testable.
func minutesFor(e entitle.OrgEntitlement) int {
	if !e.Access || e.Suspended {
		return FreeMeetingMinutes
	}
	switch e.SubscriptionType {
	case "PAID", "COMPLIMENTARY":
		return PaidMeetingMinutes
	}
	return FreeMeetingMinutes
}

// maxMinutes returns the cap for an org. Failures are cached only briefly
// (a quarter of the TTL) so an auth-svc blip neither hammers it nor pins a
// paid org to the free cap for a full interval.
func (l *meetingLimiter) maxMinutes(ctx context.Context, orgID string) int {
	now := l.now()
	l.mu.Lock()
	if c, ok := l.cache[orgID]; ok && now.Before(c.until) {
		l.mu.Unlock()
		return c.minutes
	}
	l.mu.Unlock()

	minutes, ttl := FreeMeetingMinutes, l.ttl/4
	if l.fetch != nil {
		if e, err := l.fetch(ctx, orgID); err == nil {
			minutes, ttl = minutesFor(e), l.ttl
		}
	}
	l.mu.Lock()
	if len(l.cache) > 10000 { // bounded: orgs are few, but never unbounded
		l.cache = map[string]cachedLimit{}
	}
	l.cache[orgID] = cachedLimit{minutes: minutes, until: now.Add(ttl)}
	l.mu.Unlock()
	return minutes
}

// WithMeetingLimits wires the auth-svc lookup. Called once from main; a Server
// without it (unit tests) applies no cap.
func (s *Server) WithMeetingLimits(cfg config.MeetingLimitsConfig) {
	client := &entitle.AuthClient{BaseURL: cfg.AuthURL, Token: cfg.AuthToken, HTTP: &http.Client{Timeout: 3 * time.Second}}
	var fetch planFetcher
	if client.Configured() {
		fetch = client.Get
	}
	s.meetingLimits = newMeetingLimiter(fetch, cfg.CacheTTL)
}

func limitMessage(max int) string {
	if max <= FreeMeetingMinutes {
		return fmt.Sprintf("Your current plan supports meetings up to %d minutes.", max)
	}
	return fmt.Sprintf("Meetings can be scheduled for up to %d minutes.", max)
}

// capMinutes applies a cap to a request's duration. Returns the minutes to use
// and whether the request is acceptable.
//
//	explicit minutes > max  refused
//	explicit 0 ("No end time") and "meet now" with no duration  → the cap
//	otherwise unchanged
//
// requested < 0 means "not specified"; def is what the caller would otherwise
// default to (0 for no end).
func capMinutes(requested *int, def, max int) (int, bool) {
	switch {
	case requested != nil && *requested > max:
		return 0, false
	case requested != nil && *requested == 0, requested == nil && def == 0:
		return max, true
	case requested != nil:
		return *requested, true
	default:
		return min(def, max), true
	}
}

// limitSchedule is the pure rule behind applyMeetingLimit: it rewrites sc.EndsAt
// so the meeting never outlasts max minutes, and reports false for an explicit
// duration above it.
func limitSchedule(max int, req scheduleCallReq, sc schedule) (schedule, bool) {
	def := defaultCallMinutes
	if sc.At == nil {
		def = 0 // "meet now" names no end unless asked to
	}
	mins, ok := capMinutes(req.DurationMinutes, def, max)
	if !ok {
		return sc, false
	}
	sc.EndsAt = store.EndsAtFor(sc.At, time.Duration(mins)*time.Minute)
	return sc, true
}

// applyMeetingLimit enforces the org's cap on a scheduling request. It writes
// the 400 itself and returns false when the request must not proceed.
func (s *Server) applyMeetingLimit(w http.ResponseWriter, r *http.Request, req scheduleCallReq, sc schedule) (schedule, bool) {
	if s.meetingLimits == nil {
		return sc, true
	}
	claims, _ := auth.FromContext(r.Context())
	max := s.meetingLimits.maxMinutes(r.Context(), claims.OrgID)
	out, ok := limitSchedule(max, req, sc)
	if !ok {
		writeAPIErrorDetails(w, r, http.StatusBadRequest, CodeMeetingDurationExceedsPlan, limitMessage(max),
			map[string]any{"maxMinutes": max, "requestedMinutes": *req.DurationMinutes})
		return sc, false
	}
	return out, true
}

// getMeetingLimits serves GET /api/v1/meetings/limits — what the duration picker
// offers. Informational only: the write endpoints enforce the same cap.
func (s *Server) getMeetingLimits(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	max := PaidMeetingMinutes
	if s.meetingLimits != nil {
		max = s.meetingLimits.maxMinutes(r.Context(), claims.OrgID)
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"maxMinutes": max,
		"paid":       max > FreeMeetingMinutes,
		"message":    limitMessage(max),
	})
}
