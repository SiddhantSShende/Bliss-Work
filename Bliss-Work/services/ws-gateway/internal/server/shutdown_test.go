package server

import (
	"context"
	"testing"
	"time"

	"github.com/google/uuid"
)

// A stopping process must not leave connected users shown online. Cleanup
// (presence withdrawal) runs in each connection's own goroutine after its socket
// closes; the process used to exit without waiting for it, so users stayed
// "online" until the 120 s stale cutoff.
func TestGracefulShutdown_WaitsForPresenceToBeWithdrawn(t *testing.T) {
	ts := newTestServer(t, context.Background())
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()

	var users, orgs []string
	for i := 0; i < 5; i++ {
		u, o := uuid.NewString(), uuid.NewString()
		users, orgs = append(users, u), append(orgs, o)
		c := ts.dial(t, ctx, ts.auth.mint(t, u, o, uuid.NewString(), time.Minute))
		defer c.CloseNow()
	}
	waitFor(t, "all five registered online", func() bool {
		for i := range users {
			on, err := ts.srv.store.IsOnlineInOrg(ctx, orgs[i], users[i])
			if err != nil || !on {
				return false
			}
		}
		return true
	})

	sctx, sc := context.WithTimeout(ctx, 8*time.Second)
	defer sc()
	ts.srv.GracefulShutdown(sctx)

	// Immediately, with no waiting: shutdown returned only after cleanup finished.
	if n := ts.hub.Count(); n != 0 {
		t.Fatalf("%d connections still registered after shutdown returned", n)
	}
	for i := range users {
		on, err := ts.srv.store.IsOnlineInOrg(ctx, orgs[i], users[i])
		if err != nil || on {
			t.Fatalf("user %d still shown online after shutdown returned (err=%v)", i, err)
		}
	}
}
