package api

import (
	"net/http"
	"strconv"
	"time"
)

type internalStint struct {
	ID        string     `json:"id"`
	CallID    string     `json:"callId"`
	UserID    string     `json:"userId"`
	OrgID     string     `json:"orgId"`
	CallOrgID string     `json:"callOrgId"`
	JoinedAt  time.Time  `json:"joinedAt"`
	LeftAt    *time.Time `json:"leftAt"`
	UpdatedAt time.Time  `json:"updatedAt"`
	Origin    string     `json:"origin"`
}

type internalStintsResp struct {
	Stints []internalStint `json:"stints"`
	// HasMore is true when the page was full: ask again from NextUpdatedAt/NextID.
	HasMore       bool      `json:"hasMore"`
	NextUpdatedAt time.Time `json:"nextUpdatedAt"`
	NextID        string    `json:"nextId"`
	ServerNow     time.Time `json:"serverNow"`
}

// internalCallStints serves GET /internal/calls/stints for telemetry-svc: every
// continuous stretch a person spent in a call, changed since a cursor. This is
// the SERVER's record of who was in which call and when — written by a trigger on
// call_participants, never by a client — which is what lets activity measurement
// treat meeting time as authoritative instead of as something a client claims.
//
// Paged by (updated_at, id). Open stints (leftAt null) are included and are
// re-sent when they close, so a consumer upserts on `id`.
//
// Auth: shared X-Internal-Token, same as markDelivered.
func (s *Server) internalCallStints(w http.ResponseWriter, r *http.Request) {
	if !internalAuthOK(r) {
		writeErr(w, http.StatusUnauthorized, "bad internal token")
		return
	}
	q := r.URL.Query()
	after := time.Time{}
	if v := q.Get("afterUpdatedAt"); v != "" {
		t, err := time.Parse(time.RFC3339Nano, v)
		if err != nil {
			writeErr(w, http.StatusBadRequest, "afterUpdatedAt must be RFC3339")
			return
		}
		after = t
	}
	afterID := q.Get("afterId")
	if afterID == "" {
		afterID = "00000000-0000-0000-0000-000000000000"
	}
	if !validUUID(afterID) {
		writeErr(w, http.StatusBadRequest, "afterId must be a uuid")
		return
	}
	limit := 500
	if v := q.Get("limit"); v != "" {
		n, err := strconv.Atoi(v)
		if err != nil || n < 1 || n > 1000 {
			writeErr(w, http.StatusBadRequest, "limit must be 1..1000")
			return
		}
		limit = n
	}
	rows, err := s.store.ListCallStints(r.Context(), after, afterID, limit)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	resp := internalStintsResp{Stints: make([]internalStint, 0, len(rows)), ServerNow: time.Now().UTC(),
		NextUpdatedAt: after, NextID: afterID, HasMore: len(rows) == limit}
	for _, c := range rows {
		resp.Stints = append(resp.Stints, internalStint{c.ID, c.CallID, c.UserID, c.OrgID, c.CallOrgID, c.JoinedAt, c.LeftAt, c.UpdatedAt, c.Origin})
	}
	if n := len(rows); n > 0 {
		resp.NextUpdatedAt, resp.NextID = rows[n-1].UpdatedAt, rows[n-1].ID
	}
	writeJSON(w, http.StatusOK, resp)
}
