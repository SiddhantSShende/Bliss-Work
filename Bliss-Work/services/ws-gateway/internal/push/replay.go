package push

import (
	"errors"
	"sync"
	"time"
)

// DefaultReplayGuardSize bounds the ids a ReplayGuard remembers. A token lives
// at most pushJWTMaxLifetime plus skew, so this is ~3,000 accepted pushes per
// second sustained — far beyond what a gateway node receives (a batch carries
// many recipients) — at a few tens of MB.
const DefaultReplayGuardSize = 250_000

var (
	// ErrReplayed means this token id was already accepted.
	ErrReplayed = errors.New("push: token already used")
	// ErrReplayGuardFull means the guard cannot remember another id. It fails
	// closed: accepting a token it cannot record would make replay possible
	// exactly when something is flooding it.
	ErrReplayGuardFull = errors.New("push: replay guard saturated")
)

// ReplayGuard makes each push token single-use on this node.
//
// A token is already bound to one request body and lives seconds, so replay can
// only repeat that identical batch. For presence and signalling frames that is
// still a visible duplicate (a repeated call.invite), and it is the one thing a
// passive observer of the internal network could otherwise do with a captured
// request, so it is closed — on the node that saw it.
//
// LIMIT: state is per node and in memory. The token's audience is constant and not
// bound to a node, so a request captured on its way to node A can be replayed to
// node B (for the token's remaining life, ≤ the 60 s cap plus skew), and a restart
// forgets everything. Closing that needs a node-bound audience; it is not done, and
// it takes a valid signed request captured from the internal network to matter.
type ReplayGuard struct {
	mu   sync.Mutex
	seen map[string]time.Time
	max  int
	now  func() time.Time
}

// NewReplayGuard returns a guard remembering at most max ids.
func NewReplayGuard(max int) *ReplayGuard {
	return &ReplayGuard{seen: make(map[string]time.Time), max: max, now: time.Now}
}

// Admit records a token id until its expiry (plus skew) has passed, or reports
// that it was already used.
func (g *ReplayGuard) Admit(id string, expires time.Time) error {
	now := g.now()
	g.mu.Lock()
	defer g.mu.Unlock()
	if until, ok := g.seen[id]; ok && until.After(now) {
		return ErrReplayed
	}
	if len(g.seen) >= g.max {
		for k, until := range g.seen {
			if !until.After(now) {
				delete(g.seen, k)
			}
		}
		if len(g.seen) >= g.max {
			return ErrReplayGuardFull
		}
	}
	g.seen[id] = expires.Add(pushJWTSkew)
	return nil
}
