package api

import (
	"net/http"
)

// denyIfOrgSuspended refuses a signed-link request when the organization named in the
// grant has been suspended (its AEIV subscription lapsed). Those routes sit outside
// /api/v1 — the browser cannot authenticate a subresource GET — so the shared JWT
// guard never sees them; a link issued BEFORE the suspension would otherwise keep
// working until it expires. Returns true when it wrote the refusal.
//
// Fails open if the flag cannot be read (Redis down): the commercial control must not
// take a healthy organization's media offline. The JWT paths keep their own policy.
func (s *Server) denyIfOrgSuspended(w http.ResponseWriter, r *http.Request, orgID string) bool {
	if s.orgSuspended == nil || !s.orgSuspended(r.Context(), orgID) {
		return false
	}
	writeAPIError(w, r, http.StatusForbidden, CodeForbidden, "organization suspended")
	return true
}
