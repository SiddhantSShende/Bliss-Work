package api

import (
	"context"
	"encoding/json"
	"net/http"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/store"
)

// Call surface. Three shapes, one entity — see store/calls.go and
// migrations/0015_calls.sql for why they share a table.
//
//	CHANNEL  POST /channels/{id}/calls          schedule; no link exists
//	         GET  /channels/{id}/calls          what is scheduled or live
//	MEETING  POST /meetings                     schedule with a roster
//	         POST /calls/{id}/invites           mint a join link (host only)
//	         POST /calls/join                   redeem one — CROSS-ORG entry
//	DIRECT   POST /calls/direct                 a 1:1 call, now or scheduled
//	any      POST /calls/{id}/participants      add someone from YOUR org
//	         POST /calls/{id}/token             the SFU room token, or the lobby
//	         POST /calls/{id}/start             open it, admitting everyone
//	         POST /calls/{id}/share, /share/stop
//	         POST /calls/{id}/leave, /end
//
// Only two of these can widen who is in a room: /calls/{id}/participants, which
// is same-org by construction in the store, and /calls/join, which is the sole
// cross-org path in this service and is gated entirely by possession of a token.
//
// ── All three kinds do all three things ──────────────────────────────────────
// Scheduling, the waiting room and screen sharing are properties of a CALL, not
// of one of its three shapes, so every route below that takes a {id} serves a
// chat, a channel call and a meeting identically. Where they differ is only ever
// the question 0015 already answered — where the roster comes from — and that is
// resolved in the store, once, rather than by branching per kind out here.
//
// Queries (onCallUsers/listMyCalls/listMyRingingCalls/listMyCallsInRange) live in
// calls_query.go; the token/lobby and telemetry routes live in calls_token.go;
// start/share/leave/decline/end live in calls_actions.go; the shared outbox
// notification helpers live in calls_notify.go.

// maxInviteTTL bounds how long a join link can outlive its meeting. A link that
// works for a month is a credential nobody remembers issuing.
const maxInviteTTL = 7 * 24 * time.Hour

// defaultInviteTTL applies when the caller does not ask for one.
const defaultInviteTTL = 24 * time.Hour

// maxMeetingInvitees caps the up-front roster on a scheduled meeting. Past this
// it is a broadcast, not a meeting, and it should not be built by looping
// INSERTs on a request thread.
const maxMeetingInvitees = 200

// maxCallTitleBytes bounds a call title. Bytes rather than runes because the
// limit exists to bound what is stored and shipped in every event, and a rune
// budget lets one emoji-heavy title cost four times another of the same length.
const maxCallTitleBytes = 200

// truncateTitle cuts a title to maxCallTitleBytes WITHOUT splitting a rune.
//
// A plain title[:200] cuts wherever byte 200 falls, and in any non-ASCII title
// that is usually the middle of a multi-byte character: the result is invalid
// UTF-8, which Postgres rejects outright for a text column (so a Hindi or
// Japanese meeting title of the wrong length fails to schedule at all), and
// which encoding/json would ship to clients as a replacement character.
//
// Walking back over continuation bytes drops at most three bytes and always
// lands on a boundary.
func truncateTitle(title string) string {
	if len(title) <= maxCallTitleBytes {
		return title
	}
	cut := maxCallTitleBytes
	for cut > 0 && !utf8.RuneStart(title[cut]) {
		cut--
	}
	return title[:cut]
}

// defaultCallMinutes is how long a SCHEDULED call runs when the organiser does
// not say.
//
// Applied to scheduled calls only, never to "meet now". A call put in the diary
// has an implied length — an hour is what every calendar in the world defaults
// to — and giving it one is what lets the sweeper close a meeting whose
// organiser never turned up to end it. An ad-hoc call has no such implication,
// and cutting one off at an hour because nobody named a duration would be the
// product inventing a rule the user never asked for; those end when the SFU
// reports the room empty instead.
const defaultCallMinutes = 60

// maxCallMinutes bounds what a caller may ask for. Twelve hours is far past any
// real meeting and exists to keep a typo'd duration from writing an `ends_at`
// years out, which is the same as having none at all.
const maxCallMinutes = 12 * 60

// scheduleGraceWindow is how far into the past a scheduledAt may still fall
// and be accepted rather than rejected as a stale request — ordinary clock
// skew and the gap between a client picking a time and the request actually
// arriving, nothing more. A genuinely past date (yesterday, last week) is
// never a real schedule request; the client's own "start now" (an omitted
// scheduledAt, handled separately) is the only intended way to mean "now".
const scheduleGraceWindow = time.Minute

type scheduleCallReq struct {
	Title string `json:"title"`
	Media string `json:"media"`
	// RFC3339. Omit or leave empty to start immediately ("meet now").
	ScheduledAt string `json:"scheduledAt"`
	// How long the call is expected to run. Omit (nil) for defaultCallMinutes
	// on a scheduled call, or for no scheduled end at all on a "meet now". A
	// POINTER because an EXPLICIT 0 is a real, distinct choice — "No end
	// time" (ScheduleCallDialog's own option) — that must not collapse into
	// omitted's different default. A bare int could not tell the two apart,
	// which silently gave every scheduled "No end time" meeting a 60-minute
	// end anyway (see parseSchedule).
	DurationMinutes *int `json:"durationMinutes"`
	// Meetings only: same-org users placed on the roster at creation.
	InviteeIDs []string `json:"inviteeIds"`
}

// schedule is the normalised form of the knobs every scheduling endpoint
// shares. A struct rather than a widening return tuple: there are four values
// now, they are read positionally at three call sites, and a fifth `bool, bool,
// *time.Time` return is where two of them get swapped without the compiler
// noticing.
// badScheduleMsg is the single 400 all three scheduling endpoints answer with.
// One string because they run the same validation: three copies is three places
// for the wording to drift from what parseSchedule actually enforces.
const badScheduleMsg = "media must be audio or video, scheduledAt must be RFC3339 and not in the past, " +
	"durationMinutes must be between 0 and 720"

type schedule struct {
	// At is when the call starts, or nil for "start now".
	At *time.Time
	// EndsAt is when it is scheduled to be over, or nil for no scheduled end.
	EndsAt *time.Time
	Title  string
	Media  string
}

// parseSchedule normalises the request knobs every scheduling endpoint shares.
// Reports false for a media or time this service will not accept, which every
// caller turns into one 400.
func parseSchedule(req scheduleCallReq) (schedule, bool) {
	media := strings.ToLower(strings.TrimSpace(req.Media))
	if media == "" {
		media = "video"
	}
	if media != "audio" && media != "video" {
		return schedule{}, false
	}
	if req.DurationMinutes != nil && (*req.DurationMinutes < 0 || *req.DurationMinutes > maxCallMinutes) {
		return schedule{}, false
	}
	out := schedule{Title: truncateTitle(strings.TrimSpace(req.Title)), Media: media}
	if s := strings.TrimSpace(req.ScheduledAt); s != "" {
		t, err := time.Parse(time.RFC3339, s)
		if err != nil {
			return schedule{}, false
		}
		utc := t.UTC()
		// A meeting cannot be scheduled in the past — "start now" is what an
		// omitted scheduledAt already means, handled above this block. The
		// grace window absorbs clock skew and request latency, not a stale
		// date.
		if utc.Before(time.Now().UTC().Add(-scheduleGraceWindow)) {
			return schedule{}, false
		}
		out.At = &utc
	}
	// Omitted (nil): defaultCallMinutes when scheduled, no scheduled end at
	// all on a "meet now" (EndsAtFor(_, 0) already returns nil for that).
	// An EXPLICIT value — including 0, "No end time" — always wins, whether
	// the call is scheduled or immediate: that is the one case the old bare
	// `int` version of this field could not represent.
	mins := defaultCallMinutes
	switch {
	case req.DurationMinutes != nil:
		mins = *req.DurationMinutes
	case out.At == nil:
		mins = 0
	}
	out.EndsAt = store.EndsAtFor(out.At, time.Duration(mins)*time.Minute)
	return out, true
}

// startRecordingAndReflect starts recording for a call that just went LIVE —
// a "meet now" channel call or meeting, or a scheduled one that was just
// explicitly started — and reflects the outcome onto c so the response the
// caller gets back already carries recordingStatus instead of it arriving a
// refetch later.
//
// Best-effort, matching startRecording's own contract: a deployment with no
// recorder configured, or a DIRECT call, simply does nothing here. Shared by
// every path that can move a call to LIVE, which used to repeat this same
// four-line snippet at each one.
func (s *Server) startRecordingAndReflect(ctx context.Context, c *store.CallDTO) {
	if started, _ := s.startRecording(ctx, c.ID, c.OrgID, c.Kind); started {
		st := store.RecordingInProgress
		c.RecordingStatus = &st
	}
}

// scheduleChannelCall serves POST /api/v1/channels/{id}/calls.
//
// Feature 1. The roster is the channel's membership and is never copied, so
// there is nothing to invite and no link to mint — leaving the channel leaves
// the call, at the next token refresh at the latest.
func (s *Server) scheduleChannelCall(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	var req scheduleCallReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	sc, ok := parseSchedule(req)
	if !ok {
		writeErr(w, http.StatusBadRequest, badScheduleMsg)
		return
	}
	if sc, ok = s.applyMeetingLimit(w, r, req, sc); !ok {
		return
	}
	c, err := s.store.ScheduleChannelCall(r.Context(), claims.OrgID, claims.UserID,
		channelID, sc.Title, sc.Media, sc.At, sc.EndsAt)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	s.notifyCall(r.Context(), c, events.TypeCallScheduled, claims.UserID)
	// A channel call with no time on it is live already — there is no later
	// "start" to hang the recording off.
	if c.Status == "LIVE" {
		s.startRecordingAndReflect(r.Context(), c)
	}
	writeJSON(w, http.StatusCreated, c)
}

// listChannelCalls serves GET /api/v1/channels/{id}/calls.
func (s *Server) listChannelCalls(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	_, limit := pageParams(r, DefaultMessagePageSize, MaxMessagePageSize)
	out, err := s.store.ListChannelCalls(r.Context(), claims.OrgID, claims.UserID, channelID, limit)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

// scheduleMeetingReq is a scheduleCallReq plus what only a meeting can carry.
type scheduleMeetingReq struct {
	scheduleCallReq
	// ChannelIDs are channels whose members are invited. The caller must be in
	// each of them.
	ChannelIDs []string `json:"channelIds"`
	// Recurrence, when set, makes this the first of a repeating series and
	// requires scheduledAt. See meeting_series.go.
	Recurrence *recurrenceReq `json:"recurrence"`
}

// scheduleMeeting serves POST /api/v1/meetings.
//
// Feature 2. Distinct from a channel call precisely because its roster is
// explicit: that is what makes a link meaningful, and what lets someone outside
// the org hold a seat. It may also be addressed to channels (whose members are
// invited) and may repeat; the response is the meeting written, which for a
// series is its first occurrence.
func (s *Server) scheduleMeeting(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req scheduleMeetingReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	sc, ok := parseSchedule(req.scheduleCallReq)
	if !ok {
		writeErr(w, http.StatusBadRequest, badScheduleMsg)
		return
	}
	if sc, ok = s.applyMeetingLimit(w, r, req.scheduleCallReq, sc); !ok {
		return
	}
	invitees, msg := parseIDList(req.InviteeIDs, maxMeetingInvitees, "invitee")
	if msg != "" {
		writeErr(w, http.StatusBadRequest, msg)
		return
	}
	opts, msg := meetingOptions(req, sc)
	if msg != "" {
		writeErr(w, http.StatusBadRequest, msg)
		return
	}
	c, err := s.store.ScheduleMeetingWithOptions(r.Context(), claims.OrgID, claims.UserID,
		sc.Title, sc.Media, sc.At, sc.EndsAt, invitees, opts)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	// One announcement, whether or not it repeats: the first occurrence is what
	// people are being told about. The rest are written quietly as they come
	// inside the horizon, and each one announces itself when it STARTS, exactly
	// as a one-off does.
	s.notifyCall(r.Context(), c, events.TypeCallScheduled, claims.UserID)
	// Same as a channel call: "meet now" has no start request to follow.
	if c.Status == "LIVE" {
		s.startRecordingAndReflect(r.Context(), c)
	}
	writeJSON(w, http.StatusCreated, c)
}

type directCallReq struct {
	PeerID string `json:"peerId"`
	// PeerIDs starts ONE ad-hoc conference with all of them (2 or more) instead
	// of a 1:1 with PeerID. Never combined with scheduledAt.
	PeerIDs []string `json:"peerIds"`
	Media   string   `json:"media"`
	Title   string   `json:"title"`
	// RFC3339. Omit to ring now; set it to schedule the call for later.
	ScheduledAt string `json:"scheduledAt"`
	// How long the call is expected to run; see scheduleCallReq — a pointer
	// for the same reason: an explicit 0 ("No end time") must not collapse
	// into the same case as omitting the field.
	DurationMinutes *int `json:"durationMinutes"`
}

// startDirectCall serves POST /api/v1/calls/direct — a call in a one-to-one
// chat, either now or in the diary.
//
// Channels and meetings could already be scheduled; chats could only ring
// immediately, which is the gap `scheduledAt` closes. It is the same knob, with
// the same RFC3339 parsing and the same "omit it to start now" default as the
// other two endpoints, so a scheduled call behaves identically whichever of the
// three places it was arranged in — including sitting behind the waiting room
// until whoever scheduled it starts it.
func (s *Server) startDirectCall(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req directCallReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if len(req.PeerIDs) > 0 {
		s.startConferenceCall(w, r, req)
		return
	}
	if !validUUID(req.PeerID) {
		writeErr(w, http.StatusBadRequest, "invalid peerId")
		return
	}
	direct := scheduleCallReq{
		Title:           req.Title,
		Media:           req.Media,
		ScheduledAt:     req.ScheduledAt,
		DurationMinutes: req.DurationMinutes,
	}
	sc, ok := parseSchedule(direct)
	if !ok {
		writeErr(w, http.StatusBadRequest, badScheduleMsg)
		return
	}
	// A plain ring (no schedule, no duration) is a one-to-one chat call, not a
	// meeting, and is left uncapped; a scheduled or explicitly timed one is.
	if sc.At != nil || req.DurationMinutes != nil {
		if sc, ok = s.applyMeetingLimit(w, r, direct, sc); !ok {
			return
		}
	}
	c, err := s.store.CreateDirectCall(r.Context(), claims.OrgID, claims.UserID,
		req.PeerID, sc.Title, sc.Media, sc.At, sc.EndsAt)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	// A scheduled chat call is an appointment the peer needs to see coming.
	// An immediate one rings the peer right away — the unified call room has
	// no signaling path of its own left to announce it on, so this IS the
	// announcement, same as addCallParticipant's and startConferenceCall's
	// own ringUsers calls.
	if sc.At != nil {
		s.notifyCall(r.Context(), c, events.TypeCallScheduled, claims.UserID)
	} else {
		s.ringUsers(r.Context(), c, []string{req.PeerID}, events.TypeCallRing, claims.UserID)
	}
	writeJSON(w, http.StatusCreated, c)
}

type addParticipantReq struct {
	UserID string `json:"userId"`
}

// addCallParticipant serves POST /api/v1/calls/{id}/participants.
//
// Feature 3. The store enforces that the invitee is in the CALLER's org, so
// this can never be used to bring an outsider into a channel call — cross-org
// entry exists on the link path alone.
func (s *Server) addCallParticipant(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	var req addParticipantReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.UserID) {
		writeErr(w, http.StatusBadRequest, "invalid userId")
		return
	}
	if err := s.store.AddParticipant(r.Context(), claims.OrgID, claims.UserID, callID, req.UserID); err != nil {
		s.mapErrR(w, r, err)
		return
	}
	c, err := s.store.GetCallAs(r.Context(), claims.OrgID, claims.UserID, callID, claims.Roles)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	// Ring the newcomer specifically, then refresh the room for everyone else.
	s.ringUsers(r.Context(), c, []string{req.UserID}, events.TypeCallRing, claims.UserID)
	s.notifyCall(r.Context(), c, events.TypeCallParticipantAdded, claims.UserID)
	writeJSON(w, http.StatusOK, c)
}

type createInviteReq struct {
	// Seconds. Clamped to maxInviteTTL.
	TTLSeconds int  `json:"ttlSeconds"`
	MaxUses    *int `json:"maxUses"`
}

// createCallInvite serves POST /api/v1/calls/{id}/invites. MEETINGS ONLY.
func (s *Server) createCallInvite(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	var req createInviteReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	ttl := defaultInviteTTL
	if req.TTLSeconds > 0 {
		ttl = time.Duration(req.TTLSeconds) * time.Second
		if ttl > maxInviteTTL {
			ttl = maxInviteTTL
		}
	}
	if req.MaxUses != nil && *req.MaxUses <= 0 {
		writeErr(w, http.StatusBadRequest, "maxUses must be positive when set")
		return
	}
	inv, err := s.store.CreateInvite(r.Context(), claims.OrgID, claims.UserID, callID, ttl, req.MaxUses)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	// The token is in this response and nowhere else, ever again.
	writeJSON(w, http.StatusCreated, inv)
}

// revokeCallInvite serves DELETE /api/v1/calls/{id}/invites/{inviteId}.
func (s *Server) revokeCallInvite(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	inviteID := chi.URLParam(r, "inviteId")
	if !validUUID(callID) || !validUUID(inviteID) {
		writeErr(w, http.StatusBadRequest, "invalid id")
		return
	}
	if err := s.store.RevokeInvite(r.Context(), claims.OrgID, claims.UserID, callID, inviteID); err != nil {
		s.mapErrR(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type joinByTokenReq struct {
	Token string `json:"token"`
}

// joinCallByToken serves POST /api/v1/calls/join.
//
// THE cross-org entry point, and the only one. The caller is a fully
// authenticated BlissWork user — this is not an anonymous guest door — but
// their org is irrelevant to the decision, which rests entirely on holding a
// live token. On success they gain a participant row stamped with their OWN
// org, which is what the calls RLS policy reads to let them see the meeting.
func (s *Server) joinCallByToken(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req joinByTokenReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	tok := strings.TrimSpace(req.Token)
	if tok == "" || len(tok) > 128 {
		// Length-bound before hashing: the token is a fixed-size base64url
		// string, so anything else is not worth a database round trip.
		s.mapErrR(w, r, store.ErrInviteInvalid)
		return
	}
	c, err := s.store.RedeemInvite(r.Context(), claims.OrgID, claims.UserID, tok)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	s.notifyCall(r.Context(), c, events.TypeCallParticipantAdded, claims.UserID)
	writeJSON(w, http.StatusOK, c)
}

// getCall serves GET /api/v1/calls/{id}.
func (s *Server) getCall(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	c, err := s.store.GetCallAs(r.Context(), claims.OrgID, claims.UserID, callID, claims.Roles)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, c)
}
