package server

import (
	"context"
	"io"
	"log/slog"
	"sync/atomic"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/prometheus/client_golang/prometheus/testutil"

	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

func TestOfflineGrace_RunsAfterGraceAndOnlyOncePerKey(t *testing.T) {
	g := newOfflineGrace(40 * time.Millisecond)
	var n atomic.Int32
	g.run("k", func() { n.Add(1) })
	g.run("k", func() { n.Add(10) }) // a second close restarts the wait and replaces the first
	time.Sleep(15 * time.Millisecond)
	if n.Load() != 0 {
		t.Fatalf("fn ran before the grace period elapsed")
	}
	time.Sleep(120 * time.Millisecond)
	if n.Load() != 10 {
		t.Fatalf("got %d, want only the latest decision (10) to run, once", n.Load())
	}
}

func TestOfflineGrace_ZeroGraceAndNilRunImmediately(t *testing.T) {
	var n int
	newOfflineGrace(0).run("k", func() { n++ })
	var nilGrace *offlineGrace
	nilGrace.run("k", func() { n++ })
	if n != 2 {
		t.Fatalf("got %d immediate runs, want 2", n)
	}
}

func TestOfflineGrace_StopFlushesPendingAndMakesLaterRunsImmediate(t *testing.T) {
	g := newOfflineGrace(time.Hour)
	var n atomic.Int32
	g.run("a", func() { n.Add(1) })
	g.run("b", func() { n.Add(1) })
	g.stop()
	if n.Load() != 2 {
		t.Fatalf("stop ran %d pending decisions, want 2", n.Load())
	}
	g.run("c", func() { n.Add(1) })
	if n.Load() != 3 {
		t.Fatal("run after stop must be immediate")
	}
}

// A person whose only socket closes and who reconnects inside the grace period
// is never announced offline; one who stays away is, exactly once.
func TestOfflineAfterGrace_ReconnectWithinGraceSendsNothing(t *testing.T) {
	st := newTestStore(t)
	s := &Server{
		store:   st,
		offline: newOfflineGrace(150 * time.Millisecond),
		log:     slog.New(slog.NewTextHandler(io.Discard, nil)),
	}
	ctx := context.Background()
	org, user := "org-"+uuid.NewString(), "user-"+uuid.NewString()
	counter := func(o string) float64 { return testutil.ToFloat64(wsmetrics.PresenceOfflineTotal.WithLabelValues(o)) }
	sent0, suppressed0 := counter(wsmetrics.PresenceOfflineBroadcast), counter(wsmetrics.PresenceOfflineSuppressed)

	// Connected, then the socket closes: connection entry withdrawn at once.
	if err := st.AddPresence(ctx, user, "node", "c1"); err != nil {
		t.Fatal(err)
	}
	if _, err := st.AddOrgPresence(ctx, org, user); err != nil {
		t.Fatal(err)
	}
	if err := st.RemovePresence(ctx, user, "node", "c1"); err != nil {
		t.Fatal(err)
	}
	s.offlineAfterGrace(org, user)

	// Reconnect before the grace period ends. The org entry is still there, so
	// the new connection reports no online transition (nothing to announce).
	if err := st.AddPresence(ctx, user, "node", "c2"); err != nil {
		t.Fatal(err)
	}
	becameOnline, err := st.AddOrgPresence(ctx, org, user)
	if err != nil || becameOnline {
		t.Fatalf("reconnect inside grace: becameOnline=%v err=%v, want false/nil", becameOnline, err)
	}
	time.Sleep(400 * time.Millisecond)
	ids, _ := st.OnlineUserIDs(ctx, org)
	if len(ids) != 1 || ids[0] != user {
		t.Fatalf("user must still be online after the grace period, got %v", ids)
	}
	if counter(wsmetrics.PresenceOfflineBroadcast) != sent0 || counter(wsmetrics.PresenceOfflineSuppressed) != suppressed0+1 {
		t.Fatal("expected exactly one suppressed offline and no broadcast")
	}

	// Now they really leave: after the grace period they go offline, once.
	if err := st.RemovePresence(ctx, user, "node", "c2"); err != nil {
		t.Fatal(err)
	}
	s.offlineAfterGrace(org, user)
	time.Sleep(400 * time.Millisecond)
	if ids, _ := st.OnlineUserIDs(ctx, org); len(ids) != 0 {
		t.Fatalf("user must be offline after the grace period, got %v", ids)
	}
	if counter(wsmetrics.PresenceOfflineBroadcast) != sent0+1 {
		t.Fatal("expected exactly one offline broadcast")
	}
}
