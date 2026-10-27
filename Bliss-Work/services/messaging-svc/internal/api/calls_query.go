package api

import (
	"net/http"
	"time"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/store"
)

// onCallUsers serves GET /api/v1/calls/on-call — everyone in this org who is in
// a live call right now.
//
// The client merges it with the presence set to render "Busy" instead of
// "Online". Deliberately UNBOUNDED, unlike /presence/query: presence scales with
// the size of the organisation, but this scales with concurrent call
// participants, which is small by physics — nobody has ten thousand people in
// calls at once, and if they do, the meeting is the problem.
func (s *Server) onCallUsers(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	ids, err := s.store.OnCallUserIDs(r.Context(), claims.OrgID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, ids)
}

// listMyCalls serves GET /api/v1/calls — everything the caller is expected at,
// including meetings hosted by another org.
func (s *Server) listMyCalls(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	_, limit := pageParams(r, DefaultMessagePageSize, MaxMessagePageSize)
	out, err := s.store.ListMyCalls(r.Context(), claims.OrgID, claims.UserID, limit)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

// listMyRingingCalls serves GET /api/v1/calls/ringing.
//
// The client's reconnect catch-up: it calls this once per fresh WS
// connection to recover a ring that started, or is still open, while it was
// offline — see Store.ListMyRingingCalls's own doc comment for why the
// ordinary event-replay path cannot cover this.
func (s *Server) listMyRingingCalls(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	out, err := s.store.ListMyRingingCalls(r.Context(), claims.OrgID, claims.UserID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

// callRangeMaxSpan mirrors store.MaxCallRangeDays so a nonsense window is
// refused as a bad request here rather than being silently clamped into a
// smaller answer than the caller asked for — the store still clamps, because it
// is reachable from more than one caller.
const callRangeMaxSpan = store.MaxCallRangeDays * 24 * time.Hour

// listMyCallsInRange serves GET /api/v1/calls/range?from=&to= — the calendar
// read.
//
// Separate from GET /api/v1/calls rather than a mode of it, for the reason
// store/calls_range.go gives at length: /calls answers "what am I expected at"
// and caps finished calls at a month, which is right for Upcoming and Live and
// leaves a calendar navigated into last quarter looking empty. Both bounds are
// the window's own, so there is no cursor — a week is a week.
//
// `from` and `to` are RFC3339 instants, and the client sends the local
// boundaries of the grid it is about to draw. Half-open [from, to): a meeting
// starting exactly at `to` belongs to the next window, not to two.
func (s *Server) listMyCallsInRange(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())

	from, err := time.Parse(time.RFC3339, r.URL.Query().Get("from"))
	if err != nil {
		writeErr(w, http.StatusBadRequest, "from must be an RFC3339 timestamp")
		return
	}
	to, err := time.Parse(time.RFC3339, r.URL.Query().Get("to"))
	if err != nil {
		writeErr(w, http.StatusBadRequest, "to must be an RFC3339 timestamp")
		return
	}
	if !to.After(from) {
		writeErr(w, http.StatusBadRequest, "to must be after from")
		return
	}
	if to.Sub(from) > callRangeMaxSpan {
		writeErr(w, http.StatusBadRequest, "range is too wide")
		return
	}

	out, err := s.store.ListMyCallsInRange(r.Context(), claims.OrgID, claims.UserID, from, to)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}
