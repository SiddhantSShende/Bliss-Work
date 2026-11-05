package server

import (
	"encoding/json"
	"net/http"
	"strings"
)

// extractToken reads the bearer token from the Authorization header or, failing
// that, the ?token= query parameter.
func extractToken(r *http.Request) string {
	if h := r.Header.Get("Authorization"); h != "" {
		if strings.HasPrefix(strings.ToLower(h), "bearer ") {
			return strings.TrimSpace(h[len("Bearer "):])
		}
	}
	return strings.TrimSpace(r.URL.Query().Get("token"))
}

// handlePresence returns the IDs of users currently connected within the
// caller's org (derived from the verified Bearer token).
func (s *Server) handlePresence(w http.ResponseWriter, r *http.Request) {
	claims, err := s.verifier.VerifyFor(r.Context(), extractToken(r), r.Method)
	if err != nil {
		http.Error(w, http.StatusText(authzStatus(err)), authzStatus(err))
		return
	}
	ids, err := s.store.OnlineUserIDs(r.Context(), claims.OrgID)
	if err != nil {
		s.log.Error("presence query failed", "err", err)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}
	if ids == nil {
		ids = []string{}
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(ids)
}

// maxPresenceQuery bounds one presence query. Generous next to a screenful of
// avatars and finite, so this cannot become a way to make the gateway issue an
// unbounded pipeline on an unauthenticated-adjacent path.
const maxPresenceQuery = 500

// handlePresenceQuery answers "which of THESE users are online".
//
// The bounded counterpart to /presence, and the one clients should move to.
// /presence returns every online member of the caller's org, which means one
// Redis key whose size and read rate scale with the organisation — and that is
// the one part of the keyspace sharding cannot help, because a key lives on one
// node no matter how many nodes exist.
//
// This reads per-user keys instead, which are hash-tagged by user id and shard
// evenly, and its cost scales with what the client is actually displaying.
//
// POST rather than GET because the user list is the request, and a few hundred
// ids do not belong in a query string.
func (s *Server) handlePresenceQuery(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	claims, err := s.verifier.VerifyFor(r.Context(), extractToken(r), r.Method)
	if err != nil {
		http.Error(w, http.StatusText(authzStatus(err)), authzStatus(err))
		return
	}
	var body struct {
		UserIDs []string `json:"userIds"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&body); err != nil {
		http.Error(w, "invalid body", http.StatusBadRequest)
		return
	}
	if len(body.UserIDs) > maxPresenceQuery {
		http.Error(w, "too many userIds", http.StatusBadRequest)
		return
	}

	online, err := s.store.OnlineAmong(r.Context(), body.UserIDs)
	if err != nil {
		s.log.Error("presence query failed", "err", err, "org", claims.OrgID)
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}
	// NOTE: the answer is not filtered by the caller's org. Presence for a user
	// id you already hold is not a disclosure — you had to know the id to ask —
	// and filtering would mean a per-user org lookup, which is precisely the
	// cross-key read this endpoint exists to avoid. The org-scoped view is
	// still /presence.
	if online == nil {
		online = []string{}
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(online)
}
