package server

import (
	"context"
	"time"

	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

// offlineAfterGrace withdraws userID from orgID's online set, and announces
// presence.offline, once the person has stayed without any connection for the
// grace period (see offlineGrace). The check-and-remove is atomic in the store,
// so a user who reconnected in the meantime is left online and nothing is sent.
func (s *Server) offlineAfterGrace(orgID, userID string) {
	s.offline.run(orgID+"|"+userID, func() {
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		becameOffline, err := s.store.RemoveOrgPresenceIfLast(ctx, orgID, userID)
		if err != nil {
			s.log.Error("remove org presence failed", "err", err, "org", orgID)
			return
		}
		// Broadcast presence.offline ONLY on the present→absent transition
		// (last socket closed across all nodes).
		if !becameOffline {
			wsmetrics.PresenceOfflineTotal.WithLabelValues(wsmetrics.PresenceOfflineSuppressed).Inc()
			return
		}
		wsmetrics.PresenceOfflineTotal.WithLabelValues(wsmetrics.PresenceOfflineBroadcast).Inc()
		if s.presence != nil {
			s.presence.Offline(ctx, orgID, userID)
		}
	})
}

// GracefulShutdown is what a stopping process calls: settle deferred
// presence.offline decisions, close every socket, WAIT for each connection's
// cleanup to withdraw its presence (bounded by ctx), and only then stop the
// presence batcher so the last transitions are flushed. Before this the process
// could exit while those cleanups were still queued, leaving users shown online
// until the 120 s stale cutoff, and with the batcher already stopped every late
// cleanup took the immediate O(N) path.
func (s *Server) GracefulShutdown(ctx context.Context) {
	s.offline.stop()
	s.hub.CloseAll()
	for s.activeConns.Load() > 0 {
		select {
		case <-ctx.Done():
			s.log.Warn("shutdown: connections still cleaning up", "open", s.activeConns.Load())
			if s.presence != nil {
				s.presence.Stop()
			}
			return
		case <-time.After(10 * time.Millisecond):
		}
	}
	if s.presence != nil {
		s.presence.Stop()
	}
}

// BeginShutdown settles every deferred presence.offline immediately and makes
// later ones immediate, so a stopping process leaves no user shown online.
func (s *Server) BeginShutdown() {
	s.offline.stop()
	// Their presence.offline events were just queued; deliver them now.
	if s.presence != nil {
		s.presence.Stop()
	}
}
