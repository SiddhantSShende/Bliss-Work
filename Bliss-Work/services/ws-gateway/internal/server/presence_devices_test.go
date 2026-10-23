package server

import (
	"context"
	"encoding/json"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/presence"
)

// Presence behaviour end to end with the real batching, the offline grace and
// real Redis: several devices for one person, reconnects, expiry, concurrent
// transitions and shutdown. An observer in the same org records what org members
// are told about the subject.

const (
	testGrace = 200 * time.Millisecond
	testBatch = 20 * time.Millisecond
	settle    = testGrace + 400*time.Millisecond
)

type presenceRig struct {
	ts    *testServer
	org   string
	obs   *presenceObserver
	subj  string
	token func() string
}

type presenceObserver struct {
	mu     sync.Mutex
	events []string // "online"/"offline" for the subject, in arrival order
	subj   string
}

func newPresenceRig(t *testing.T) *presenceRig {
	return newPresenceRigWith(t, presence.Options{BatchWindow: testBatch})
}

func newPresenceRigWith(t *testing.T, opt presence.Options) *presenceRig {
	t.Helper()
	ts := newTestServer(t, context.Background())
	ts.srv.presence = presence.NewWithOptions(ts.hub, ts.srv.store, nil, quiet(), opt)
	ts.srv.offline = newOfflineGrace(testGrace)

	r := &presenceRig{ts: ts, org: uuid.NewString(), subj: uuid.NewString()}
	r.token = func() string { return ts.auth.mint(t, r.subj, r.org, uuid.NewString(), time.Minute) }

	// The observer: a different person in the same org, reading continuously.
	obsUser := uuid.NewString()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	oc := ts.dial(t, ctx, ts.auth.mint(t, obsUser, r.org, uuid.NewString(), time.Minute))
	t.Cleanup(func() { _ = oc.CloseNow() })
	r.obs = &presenceObserver{subj: r.subj}
	go func() {
		for {
			_, data, err := oc.Read(ctx)
			if err != nil {
				return
			}
			var f struct{ Type, UserID string }
			if json.Unmarshal(data, &f) != nil || f.UserID != r.subj {
				continue
			}
			r.obs.mu.Lock()
			switch f.Type {
			case "presence.online":
				r.obs.events = append(r.obs.events, "online")
			case "presence.offline":
				r.obs.events = append(r.obs.events, "offline")
			}
			r.obs.mu.Unlock()
		}
	}()
	time.Sleep(100 * time.Millisecond) // observer registered
	return r
}

func (o *presenceObserver) seen() []string {
	o.mu.Lock()
	defer o.mu.Unlock()
	return append([]string(nil), o.events...)
}

func (r *presenceRig) device(t *testing.T) *websocket.Conn {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	c := r.ts.dial(t, ctx, r.token())
	t.Cleanup(func() { _ = c.CloseNow() })
	go func() { // a real client always reads
		for {
			if _, _, err := c.Read(ctx); err != nil {
				return
			}
		}
	}()
	return c
}

func (r *presenceRig) subjectOnline(t *testing.T) bool {
	t.Helper()
	ids, err := r.ts.srv.store.OnlineUserIDs(context.Background(), r.org)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range ids {
		if id == r.subj {
			return true
		}
	}
	return false
}

func expectSeen(t *testing.T, o *presenceObserver, want ...string) {
	t.Helper()
	got := o.seen()
	if len(got) != len(want) {
		t.Fatalf("observer saw %v, want %v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("observer saw %v, want %v", got, want)
		}
	}
}

func TestPresence_TwoDevices_OnlyTheLastCloseMarksTheUserOffline(t *testing.T) {
	r := newPresenceRig(t)
	d1 := r.device(t)
	time.Sleep(testBatch + 100*time.Millisecond)
	d2 := r.device(t)
	time.Sleep(testBatch + 100*time.Millisecond)
	expectSeen(t, r.obs, "online") // the second device is not a transition

	_ = d1.Close(websocket.StatusNormalClosure, "")
	time.Sleep(settle)
	expectSeen(t, r.obs, "online") // still has a device: no offline
	if !r.subjectOnline(t) {
		t.Fatal("user with a remaining device was removed from the online set")
	}

	_ = d2.Close(websocket.StatusNormalClosure, "")
	time.Sleep(settle)
	expectSeen(t, r.obs, "online", "offline")
	if r.subjectOnline(t) {
		t.Fatal("user with no devices is still in the online set")
	}
}

func TestPresence_ReconnectWithinGrace_SendsNothing(t *testing.T) {
	r := newPresenceRig(t)
	d1 := r.device(t)
	time.Sleep(testBatch + 100*time.Millisecond)
	expectSeen(t, r.obs, "online")

	_ = d1.Close(websocket.StatusNormalClosure, "")
	time.Sleep(testGrace / 4)
	r.device(t) // back well inside the grace period
	time.Sleep(settle)
	expectSeen(t, r.obs, "online") // no offline, and no second online
	if !r.subjectOnline(t) {
		t.Fatal("user is not online after reconnecting")
	}
}

func TestPresence_GraceExpiry_AnnouncesOfflineExactlyOnce(t *testing.T) {
	r := newPresenceRig(t)
	d1 := r.device(t)
	time.Sleep(testBatch + 100*time.Millisecond)
	_ = d1.Close(websocket.StatusNormalClosure, "")

	time.Sleep(testGrace / 2)
	expectSeen(t, r.obs, "online") // not yet: inside the grace period
	time.Sleep(settle)
	expectSeen(t, r.obs, "online", "offline")
	time.Sleep(settle)
	expectSeen(t, r.obs, "online", "offline") // and not repeated
}

// Connections opening and closing concurrently must never leave the user marked
// offline while one is open, nor online with none.
func TestPresence_ConcurrentConnectsAndCloses_EndConsistent(t *testing.T) {
	r := newPresenceRig(t)
	var wg sync.WaitGroup
	for g := 0; g < 6; g++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 4; i++ {
				ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
				c, _, err := websocket.Dial(ctx, r.ts.wsURL()+"?token="+r.token(), &websocket.DialOptions{
					HTTPHeader: map[string][]string{"Origin": {"http://localhost:5173"}},
				})
				cancel()
				if err != nil {
					return
				}
				time.Sleep(time.Duration(5+i*3) * time.Millisecond)
				_ = c.Close(websocket.StatusNormalClosure, "")
			}
		}()
	}
	wg.Wait()
	time.Sleep(settle)
	if r.subjectOnline(t) {
		t.Fatal("every connection closed, but the user is still in the online set")
	}
	seen := r.obs.seen()
	if len(seen) == 0 || seen[len(seen)-1] != "offline" {
		t.Fatalf("observer's last word on the subject = %v, want offline", seen)
	}
	// Alternation: never two onlines (or two offlines) in a row.
	for i := 1; i < len(seen); i++ {
		if seen[i] == seen[i-1] {
			t.Fatalf("duplicate transition %q at %d: %v", seen[i], i, seen)
		}
	}

	// And a single connection afterwards is online again.
	r.device(t)
	time.Sleep(testBatch + 200*time.Millisecond)
	if !r.subjectOnline(t) {
		t.Fatal("user not online after a fresh connection")
	}
}

func TestPresence_Shutdown_SettlesPendingOfflineImmediately(t *testing.T) {
	r := newPresenceRig(t)
	d1 := r.device(t)
	time.Sleep(testBatch + 100*time.Millisecond)
	_ = d1.Close(websocket.StatusNormalClosure, "")
	time.Sleep(50 * time.Millisecond) // closed, inside the grace period

	r.ts.srv.BeginShutdown()
	time.Sleep(testBatch + 150*time.Millisecond) // far less than the grace period
	expectSeen(t, r.obs, "online", "offline")
	if r.subjectOnline(t) {
		t.Fatal("shutdown left the user in the online set")
	}
}

// A hello's snapshot must include the connection making it, even though presence
// is now registered beside the read loop and the snapshot set may be shared with
// other hellos in the same instant.
func TestPresence_HelloSnapshotIncludesTheCallerAndIsFreshPerHello(t *testing.T) {
	r := newPresenceRigWith(t, presence.Options{BatchWindow: testBatch, SnapshotTTL: 300 * time.Millisecond})

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	snapshot := func() map[string]any {
		c := r.ts.dial(t, ctx, r.token())
		defer c.CloseNow()
		send(t, ctx, c, map[string]any{"type": "hello"})
		return readUntil(t, ctx, c, "presence.snapshot")
	}
	contains := func(f map[string]any, id string) bool {
		list, _ := f["online"].([]any)
		for _, v := range list {
			if v == id {
				return true
			}
		}
		return false
	}
	a, b := snapshot(), snapshot()
	if !contains(a, r.subj) || !contains(b, r.subj) {
		t.Fatalf("a snapshot omitted the connecting user: %v / %v", a["online"], b["online"])
	}
	if a["eventId"] == b["eventId"] {
		t.Fatal("two snapshots share an eventId; the client would discard the second as a duplicate")
	}
}
