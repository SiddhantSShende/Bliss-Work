package server

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"os"
	"time"

	"github.com/task-board/shared-authzver"
)

func (s *Server) handleHealthz(w http.ResponseWriter, _ *http.Request) {
	// IMAGE_TAG is set by docker-compose.prod.yml from the deployed commit's
	// short SHA; defaults to "dev" when unset (e.g. a local run outside compose).
	version := os.Getenv("IMAGE_TAG")
	if version == "" {
		version = "dev"
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]string{"status": "ok", "version": version})
}

// handleReadyz is a readiness probe: it verifies the gateway's critical
// dependency (Redis) is reachable before reporting the service ready to take
// traffic. Unlike /healthz (a cheap liveness check), a failure here returns 503
// so orchestrators stop routing to this instance. The Ping is bounded by a
// short timeout so the probe itself can never hang.
func (s *Server) handleReadyz(w http.ResponseWriter, r *http.Request) {
	ctx, cancel := context.WithTimeout(r.Context(), 3*time.Second)
	defer cancel()
	if err := s.store.Ping(ctx); err != nil {
		s.log.Warn("readiness check failed", "err", err)
		http.Error(w, "not ready", http.StatusServiceUnavailable)
		return
	}
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write([]byte("ready"))
}

// authzStatus maps a verification error to the status a caller should see:
// 503 when authorization freshness could not be established for a privileged
// token (fail closed), 401 for everything else (bad signature, expired, stale).
func authzStatus(err error) int {
	switch {
	case errors.Is(err, authzver.ErrUnavailable):
		return http.StatusServiceUnavailable
	case errors.Is(err, authzver.ErrOrgSuspended):
		return http.StatusForbidden // the organization's subscription is suspended
	}
	return http.StatusUnauthorized
}
