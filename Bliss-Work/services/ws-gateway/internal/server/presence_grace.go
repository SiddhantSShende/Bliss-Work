package server

import (
	"sync"
	"time"
)

// offlineGrace defers the "last connection closed" presence decision.
//
// A token refresh, a Wi-Fi blip or a gateway restart closes a socket that is
// back within a second or two. Announcing presence.offline and then
// presence.online for that costs every member of the org two frames and a
// roster redraw, and the avatar flickers. The connection itself is withdrawn at
// once; only the org-level "this person is gone" decision waits. When it runs it
// asks the store whether the user is STILL without a connection (an atomic
// check-and-remove), so a user who came back in the meantime is simply left
// alone, and their reconnect — which saw the org entry still present — announced
// nothing either.
//
// A second close for the same user restarts the wait. Shutdown flushes every
// pending decision immediately, since nothing would run them afterwards.
type offlineGrace struct {
	grace time.Duration

	mu      sync.Mutex
	pending map[string]*pendingOffline
	stopped bool
}

type pendingOffline struct {
	timer *time.Timer
	fn    func()
}

func newOfflineGrace(grace time.Duration) *offlineGrace {
	return &offlineGrace{grace: grace, pending: make(map[string]*pendingOffline)}
}

// run executes fn after the grace period, or now when there is none (grace 0,
// no grace configured, or the server is shutting down).
func (g *offlineGrace) run(key string, fn func()) {
	if g == nil { // a Server built without New has no grace
		fn()
		return
	}
	g.mu.Lock()
	if g.grace <= 0 || g.stopped {
		g.mu.Unlock()
		fn()
		return
	}
	if old := g.pending[key]; old != nil {
		old.timer.Stop()
	}
	p := &pendingOffline{fn: fn}
	p.timer = time.AfterFunc(g.grace, func() { g.fire(key, p) })
	g.pending[key] = p
	g.mu.Unlock()
}

// fire runs p unless it was replaced or flushed first.
func (g *offlineGrace) fire(key string, p *pendingOffline) {
	g.mu.Lock()
	if g.pending[key] != p {
		g.mu.Unlock()
		return
	}
	delete(g.pending, key)
	g.mu.Unlock()
	p.fn()
}

// stop makes every later run immediate and runs everything still waiting.
func (g *offlineGrace) stop() {
	if g == nil {
		return
	}
	g.mu.Lock()
	g.stopped = true
	waiting := g.pending
	g.pending = make(map[string]*pendingOffline)
	g.mu.Unlock()
	for _, p := range waiting {
		p.timer.Stop()
		p.fn()
	}
}
