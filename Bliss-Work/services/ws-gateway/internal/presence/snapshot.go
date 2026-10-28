package presence

import (
	"context"
	"sync"
	"time"

	"github.com/task-board/ws-gateway/internal/metrics"
)

// snapshotCache shares one read of an org's online set between hellos that arrive
// close together.
//
// Every hello used to read the whole set (O(online members), with a reap write)
// and encode it. A gateway restart or a morning rush makes N people hello within
// seconds: N full reads of the same set. Here concurrent callers share one
// in-flight read, and a result is reused for a short TTL.
//
// Staleness is bounded by the TTL AND cut short by any local transition
// (Broadcaster.publish invalidates the org), so the window in which a new
// connection could be handed a set that predates a change is a few hundred
// milliseconds at most, for changes made on another node. A client that does get
// a slightly old set is corrected by the transition events it receives after
// registering and by its own 20 s presence poll.
type snapshotCache struct {
	ttl   time.Duration
	fetch func(ctx context.Context, orgID string) ([]string, error)

	mu      sync.Mutex
	entries map[string]*snapshotEntry
}

type snapshotEntry struct {
	ids     []string
	fetched time.Time
	gen     uint64
	done    chan struct{} // closed when an in-flight fetch finishes; nil if none
	err     error
}

const maxSnapshotEntries = 1024

func newSnapshotCache(ttl time.Duration, fetch func(context.Context, string) ([]string, error)) *snapshotCache {
	return &snapshotCache{ttl: ttl, fetch: fetch, entries: make(map[string]*snapshotEntry)}
}

func (c *snapshotCache) invalidate(orgID string) {
	if c.ttl <= 0 {
		return
	}
	c.mu.Lock()
	if e := c.entries[orgID]; e != nil {
		e.gen++ // a fetch started before this must not be cached or reused
		e.fetched = time.Time{}
	}
	c.mu.Unlock()
}

func (c *snapshotCache) get(ctx context.Context, orgID string) ([]string, error) {
	if c.ttl <= 0 {
		metrics.PresenceSnapshotTotal.WithLabelValues("uncached").Inc()
		return c.fetch(ctx, orgID)
	}
	for {
		c.mu.Lock()
		e := c.entries[orgID]
		if e == nil {
			if len(c.entries) >= maxSnapshotEntries {
				c.entries = make(map[string]*snapshotEntry) // hard bound, like ttlcache
			}
			e = &snapshotEntry{}
			c.entries[orgID] = e
		}
		if !e.fetched.IsZero() && time.Since(e.fetched) < c.ttl {
			ids := e.ids
			c.mu.Unlock()
			metrics.PresenceSnapshotTotal.WithLabelValues("hit").Inc()
			return ids, nil
		}
		if e.done != nil { // someone is already reading it: share their result
			wait := e.done
			c.mu.Unlock()
			select {
			case <-wait:
			case <-ctx.Done():
				return nil, ctx.Err()
			}
			c.mu.Lock()
			ids, err, fresh := e.ids, e.err, !e.fetched.IsZero()
			c.mu.Unlock()
			if err == nil && fresh {
				metrics.PresenceSnapshotTotal.WithLabelValues("shared").Inc()
				return ids, nil
			}
			continue // the shared read failed or was invalidated: do our own
		}
		done := make(chan struct{})
		e.done = done
		gen := e.gen
		c.mu.Unlock()

		metrics.PresenceSnapshotTotal.WithLabelValues("miss").Inc()
		ids, err := c.fetch(ctx, orgID)

		c.mu.Lock()
		e.done, e.err = nil, err
		if err == nil && e.gen == gen {
			e.ids, e.fetched = ids, time.Now()
		}
		c.mu.Unlock()
		close(done)
		return ids, err
	}
}
