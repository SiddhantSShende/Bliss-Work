package server

// BROKER + REDIS END-TO-END. Skipped unless a scratch Kafka broker is reachable
// at WS_GATEWAY_TEST_KAFKA_BROKERS (and a scratch Redis, as for the other server
// tests). Real Kafka producer → real fan-out consumer (real group, real commits) →
// real Redis outbox → real websocket clients → real replay, with the failures
// injected at the Redis connection and by stopping the consumer.
//
// What this does NOT cover is the business database and its outbox poller
// (messaging-svc, Postgres): those are exercised by that service's own tests and
// by the staging checklist in docs/architecture/WEBSOCKET_ARCHITECTURE.md (Runbook) §8.

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"
	"github.com/redis/go-redis/v9"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/ws-gateway/internal/contract"
	"github.com/task-board/ws-gateway/internal/delivery"
	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/fanout"
	"github.com/task-board/ws-gateway/internal/hydrate"
	"github.com/task-board/ws-gateway/internal/store"
)

func e2eBrokers(t *testing.T) []string {
	t.Helper()
	b := os.Getenv("WS_GATEWAY_TEST_KAFKA_BROKERS")
	if b == "" {
		t.Skip("WS_GATEWAY_TEST_KAFKA_BROKERS not set")
	}
	brokers := strings.Split(b, ",")
	c, err := kafka.Dial("tcp", brokers[0])
	if err != nil {
		t.Skipf("broker unreachable: %v", err)
	}
	_ = c.Close()
	return brokers
}

// ensureTopics creates the topics (1 partition each, so offsets are easy to reason
// about); existing ones are left alone.
func ensureTopics(t *testing.T, brokers []string, topics ...string) {
	t.Helper()
	conn, err := kafka.Dial("tcp", brokers[0])
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	ctrl, err := conn.Controller()
	if err != nil {
		t.Fatal(err)
	}
	cc, err := kafka.Dial("tcp", net.JoinHostPort(ctrl.Host, fmt.Sprint(ctrl.Port)))
	if err != nil {
		t.Fatal(err)
	}
	defer cc.Close()
	var cfgs []kafka.TopicConfig
	for _, tp := range topics {
		cfgs = append(cfgs, kafka.TopicConfig{Topic: tp, NumPartitions: 1, ReplicationFactor: 1})
	}
	if err := cc.CreateTopics(cfgs...); err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(15 * time.Second)
	for _, tp := range topics {
		for time.Now().Before(deadline) {
			if ps, err := conn.ReadPartitions(tp); err == nil && len(ps) == 1 {
				break
			}
			time.Sleep(100 * time.Millisecond)
		}
	}
}

const e2eTopic = "messaging.events.v1"

func produce(t *testing.T, brokers []string, topic string, values ...[]byte) {
	t.Helper()
	w := &kafka.Writer{Addr: kafka.TCP(brokers...), Topic: topic, RequiredAcks: kafka.RequireAll, BatchTimeout: 5 * time.Millisecond}
	defer w.Close()
	var msgs []kafka.Message
	for _, v := range values {
		msgs = append(msgs, kafka.Message{Key: []byte("k"), Value: v})
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	if err := w.WriteMessages(ctx, msgs...); err != nil {
		t.Fatalf("produce: %v", err)
	}
}

// committed is the group's committed offset on the topic's only partition, -1 if none.
func committed(t *testing.T, brokers []string, group, topic string) int64 {
	t.Helper()
	cl := &kafka.Client{Addr: kafka.TCP(brokers...), Timeout: 10 * time.Second}
	resp, err := cl.OffsetFetch(context.Background(), &kafka.OffsetFetchRequest{GroupID: group, Topics: map[string][]int{topic: {0}}})
	if err != nil {
		t.Fatalf("offset fetch: %v", err)
	}
	for _, p := range resp.Topics[topic] {
		if p.Partition == 0 {
			return p.CommittedOffset
		}
	}
	return -1
}

// endOffset is the offset the next produced record would get.
func endOffset(t *testing.T, brokers []string, topic string) int64 {
	t.Helper()
	conn, err := kafka.DialLeader(context.Background(), "tcp", brokers[0], topic, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_, last, err := conn.ReadOffsets()
	if err != nil {
		t.Fatal(err)
	}
	return last
}

func msgCreated(user, sender string, at time.Time) (id, messageID string, raw []byte) {
	id, messageID = uuid.NewString(), uuid.NewString()
	raw, _ = json.Marshal(map[string]any{
		"type": "message.created", "eventId": id, "orgId": uuid.NewString(),
		"occurredAt": at.UTC().Format(time.RFC3339Nano), "conversationId": uuid.NewString(),
		"messageId": messageID, "seq": 1, "senderId": sender, "recipientId": user,
		"body": "hi", "clientMsgId": uuid.NewString(),
	})
	return
}

func chanMsg(id string, at time.Time, members ...string) []byte {
	raw, _ := json.Marshal(map[string]any{
		"type": "channel.message.created", "eventId": id, "occurredAt": at.UTC().Format(time.RFC3339Nano), "members": members,
	})
	return raw
}

// messagingStub plays messaging-svc: it hydrates compact references and counts
// delivery acknowledgements.
type messagingStub struct {
	srv  *httptest.Server
	mu   sync.Mutex
	acks map[string][]string // recipient → message ids
}

func newMessagingStub(t *testing.T) *messagingStub {
	m := &messagingStub{acks: map[string][]string{}}
	m.srv = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/internal/messages/hydrate":
			var req struct{ MessageIDs []string }
			_ = json.NewDecoder(r.Body).Decode(&req)
			out := map[string]map[string]any{}
			for _, id := range req.MessageIDs {
				out[id] = map[string]any{"messageId": id, "orgId": uuid.NewString(), "clientMsgId": uuid.NewString(),
					"conversationId": uuid.NewString(), "senderId": uuid.NewString(), "body": "hi", "seq": 1,
					"occurredAt": time.Now().UTC().Format(time.RFC3339Nano)}
			}
			_ = json.NewEncoder(w).Encode(out)
		case "/internal/messages/delivered":
			var req struct {
				RecipientID string   `json:"recipientId"`
				MessageIDs  []string `json:"messageIds"`
			}
			_ = json.NewDecoder(r.Body).Decode(&req)
			m.mu.Lock()
			m.acks[req.RecipientID] = append(m.acks[req.RecipientID], req.MessageIDs...)
			m.mu.Unlock()
			w.WriteHeader(http.StatusOK)
		default:
			http.NotFound(w, r)
		}
	}))
	t.Cleanup(m.srv.Close)
	return m
}

func (m *messagingStub) acked(recipient string) []string {
	m.mu.Lock()
	defer m.mu.Unlock()
	return append([]string(nil), m.acks[recipient]...)
}

// switchProxy forwards TCP to Redis and can drop it on demand: Kill closes every
// live connection and refuses new ones until Revive.
type switchProxy struct {
	ln    net.Listener
	mu    sync.Mutex
	conns []net.Conn
	down  atomic.Bool
}

func newSwitchProxy(t *testing.T, target string) *switchProxy {
	t.Helper()
	u, err := url.Parse(target)
	if err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	p := &switchProxy{ln: ln}
	t.Cleanup(func() { _ = ln.Close(); p.Kill() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			if p.down.Load() {
				_ = c.Close()
				continue
			}
			up, err := net.Dial("tcp", u.Host)
			if err != nil {
				_ = c.Close()
				continue
			}
			p.mu.Lock()
			p.conns = append(p.conns, c, up)
			p.mu.Unlock()
			go func() { _, _ = io.Copy(up, c); _ = up.Close() }()
			go func() { _, _ = io.Copy(c, up); _ = c.Close() }()
		}
	}()
	return p
}

func (p *switchProxy) url() string { return "redis://" + p.ln.Addr().String() + "/0" }

func (p *switchProxy) Kill() {
	p.down.Store(true)
	p.mu.Lock()
	for _, c := range p.conns {
		_ = c.Close()
	}
	p.conns = nil
	p.mu.Unlock()
}

func (p *switchProxy) Revive() { p.down.Store(false) }

type runningConsumer struct {
	cancel context.CancelFunc
	done   chan struct{}
}

func (r *runningConsumer) stop(t *testing.T) {
	t.Helper()
	r.cancel()
	select {
	case <-r.done:
	case <-time.After(10 * time.Second):
		t.Fatal("consumer did not stop")
	}
}

func startFanout(t *testing.T, brokers []string, group string, st *store.Store, ts *testServer, parker durable.Parker) *runningConsumer {
	t.Helper()
	c := fanout.New(brokers, group, st, ts.hub, quiet())
	if parker != nil {
		c.WithParker(parker, durable.ParkPolicy{RejectedAttempts: 3, After: time.Minute})
	}
	ctx, cancel := context.WithCancel(context.Background())
	rc := &runningConsumer{cancel: cancel, done: make(chan struct{})}
	go func() { defer close(rc.done); c.Run(ctx) }()
	t.Cleanup(func() { cancel(); <-rc.done })
	return rc
}

// collector reads a client socket for its whole life and keeps what arrives. A
// timed-out Read closes a coder/websocket connection, so tests that need to look
// at a socket repeatedly must not read it with short deadlines.
type collector struct {
	mu     sync.Mutex
	frames []map[string]any
	got    chan struct{}
}

func collect(c *websocket.Conn) *collector {
	k := &collector{got: make(chan struct{}, 1)}
	go func() {
		for {
			_, data, err := c.Read(context.Background())
			if err != nil {
				return
			}
			var f map[string]any
			if json.Unmarshal(data, &f) != nil {
				continue
			}
			k.mu.Lock()
			k.frames = append(k.frames, f)
			k.mu.Unlock()
			select {
			case k.got <- struct{}{}:
			default:
			}
		}
	}()
	return k
}

// count is how many times an event id has arrived.
func (k *collector) count(eventID string) int {
	k.mu.Lock()
	defer k.mu.Unlock()
	n := 0
	for _, f := range k.frames {
		if f["eventId"] == eventID {
			n++
		}
	}
	return n
}

// waitConsuming produces probe events for a connected user until one arrives,
// which proves the consumer group has been assigned and is reading.
func waitConsuming(t *testing.T, brokers []string, probe *collector, probeUser string) {
	t.Helper()
	deadline := time.Now().Add(90 * time.Second)
	for time.Now().Before(deadline) {
		_, _, raw := msgCreated(probeUser, uuid.NewString(), time.Now())
		produce(t, brokers, e2eTopic, raw)
		select {
		case <-probe.got:
			return
		case <-time.After(2 * time.Second):
		}
	}
	t.Fatal("the consumer group never started reading")
}

// framesFor collects event frames of a type until the deadline.
func eventIDs(frames []map[string]any) []string {
	var out []string
	for _, f := range frames {
		if id, ok := f["eventId"].(string); ok {
			out = append(out, id)
		}
	}
	return out
}

func contains(ids []string, id string) int {
	n := 0
	for _, x := range ids {
		if x == id {
			n++
		}
	}
	return n
}

func e2eSetup(t *testing.T) ([]string, *testServer, *messagingStub, context.Context) {
	brokers := e2eBrokers(t)
	ensureTopics(t, brokers, contract.FanoutTopics...)
	ts := newTestServer(t, context.Background())
	stub := newMessagingStub(t)
	log := quiet()
	ts.srv.hydrator = hydrate.New(stub.srv.URL, "", log)
	disp := delivery.New(stub.srv.URL, "", log)
	ts.srv.dispatcher = disp
	dctx, dcancel := context.WithCancel(context.Background())
	go disp.Run(dctx)
	t.Cleanup(dcancel)
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Second)
	t.Cleanup(cancel)
	return brokers, ts, stub, ctx
}

// ── the lifecycle ────────────────────────────────────────────────────────────

// Kafka → consumer → live push → durable outbox → committed offset; the client
// acknowledges; it disconnects, misses an event, reconnects, and the replay
// delivers exactly what it missed (hydrated), after which it acknowledges that.
func TestLifecycle_ProduceConsumePushAckDisconnectReplay(t *testing.T) {
	brokers, ts, stub, ctx := e2eSetup(t)
	group := "p4-e2e-" + uuid.NewString()
	user, probeUser, peer := uuid.NewString(), uuid.NewString(), uuid.NewString()

	probe := dialUser(t, ts, ctx, probeUser)
	defer probe.CloseNow()
	send(t, ctx, probe, hello(capable, nil))
	readUntilAny(t, ctx, probe, "replay.done")
	pk := collect(probe)
	c1 := dialUser(t, ts, ctx, user)
	defer c1.CloseNow()
	send(t, ctx, c1, hello(capable, nil))
	readUntilAny(t, ctx, c1, "replay.done")

	startFanout(t, brokers, group, ts.srv.store, ts, nil)
	waitConsuming(t, brokers, pk, probeUser)

	// 1. Live delivery, then durability and the commit.
	t1 := time.Now()
	e1, m1, raw1 := msgCreated(user, peer, t1)
	produce(t, brokers, e2eTopic, raw1)
	got := readUntilAny(t, ctx, c1, "message.created")
	if got[len(got)-1]["eventId"] != e1 {
		t.Fatalf("live frame = %v", got[len(got)-1])
	}
	end := endOffset(t, brokers, e2eTopic)
	waitFor(t, "offset committed past e1", func() bool { return committed(t, brokers, group, e2eTopic) >= end })
	if n, _, _ := ts.srv.store.Replay(ctx, user, 0); len(n) != 1 {
		t.Fatalf("outbox has %d entries for the user, want 1", len(n))
	}

	// 2. The client acknowledges what it received.
	send(t, ctx, c1, map[string]any{"type": "message.ack", "messageIds": []string{m1}})
	waitFor(t, "ack reached messaging-svc", func() bool { return contains(stub.acked(user), m1) == 1 })

	// 3. It drops; an event arrives while it is away.
	_ = c1.Close(websocket.StatusGoingAway, "offline")
	waitForHubCount(t, ts.hub, 1, 5*time.Second) // only the probe remains
	e2, m2, raw2 := msgCreated(user, peer, t1.Add(time.Second))
	produce(t, brokers, e2eTopic, raw2)
	end = endOffset(t, brokers, e2eTopic)
	waitFor(t, "e2 committed", func() bool { return committed(t, brokers, group, e2eTopic) >= end })

	// 4. It reconnects with its cursor and is caught up from the outbox.
	c2 := dialUser(t, ts, ctx, user)
	defer c2.CloseNow()
	cursor := t1.UnixMilli()
	send(t, ctx, c2, hello(capable, &cursor))
	frames := readUntilAny(t, ctx, c2, "replay.done", "replay.failed")
	if frames[len(frames)-1]["type"] != "replay.done" {
		t.Fatalf("replay ended in %v", frames[len(frames)-1])
	}
	ids := eventIDs(frames)
	if contains(ids, e2) != 1 {
		t.Fatalf("e2 was delivered %d times in the replay (events %v)", contains(ids, e2), ids)
	}
	// The cursor is inclusive of its own millisecond, so e1 may repeat; the client's
	// eventId dedup absorbs that. It must not be missing something else.
	if contains(ids, e1) > 1 {
		t.Fatalf("e1 repeated %d times", contains(ids, e1))
	}
	send(t, ctx, c2, map[string]any{"type": "message.ack", "messageIds": []string{m2}})
	waitFor(t, "second ack reached messaging-svc", func() bool { return contains(stub.acked(user), m2) == 1 })
}

// Redis goes away mid-stream: live delivery continues, nothing is committed, the
// process is restarted, and the restarted consumer (same group) re-reads exactly
// the uncommitted events and makes them durable. Duplicates reach the socket;
// nothing is missing from the outbox.
func TestLifecycle_RedisOutageThenProcessRestart(t *testing.T) {
	brokers, ts, _, ctx := e2eSetup(t)
	group := "p4-e2e-" + uuid.NewString()
	user, probeUser, peer := uuid.NewString(), uuid.NewString(), uuid.NewString()
	proxy := newSwitchProxy(t, testRedisURL())
	st, err := store.New(proxy.url())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = st.Close() })

	probe := dialUser(t, ts, ctx, probeUser)
	defer probe.CloseNow()
	send(t, ctx, probe, hello(capable, nil))
	readUntilAny(t, ctx, probe, "replay.done")
	pk := collect(probe)
	c1 := dialUser(t, ts, ctx, user)
	defer c1.CloseNow()
	send(t, ctx, c1, hello(capable, nil))
	readUntilAny(t, ctx, c1, "replay.done")
	k1 := collect(c1)

	first := startFanout(t, brokers, group, st, ts, nil)
	waitConsuming(t, brokers, pk, probeUser)
	baseline := endOffset(t, brokers, e2eTopic)
	waitFor(t, "probe offsets committed", func() bool { return committed(t, brokers, group, e2eTopic) >= baseline })

	// Redis drops. Three events arrive.
	proxy.Kill()
	var ids []string
	for i := 0; i < 3; i++ {
		id, _, raw := msgCreated(user, peer, time.Now().Add(time.Duration(i)*time.Millisecond))
		ids = append(ids, id)
		produce(t, brokers, e2eTopic, raw)
	}
	waitFor(t, "live delivery continues with Redis down", func() bool {
		return k1.count(ids[0]) >= 1 && k1.count(ids[1]) >= 1 && k1.count(ids[2]) >= 1
	})
	time.Sleep(2500 * time.Millisecond) // longer than the commit interval
	if got := committed(t, brokers, group, e2eTopic); got != baseline {
		t.Fatalf("committed offset moved to %d (from %d) with the events not durable", got, baseline)
	}
	if n, _, _ := ts.srv.store.Replay(ctx, user, 0); len(n) != 0 {
		t.Fatalf("outbox has %d entries although Redis was down", len(n))
	}

	// The process dies and is restarted after Redis is back.
	first.stop(t)
	proxy.Revive()
	startFanout(t, brokers, group, st, ts, nil)

	end := endOffset(t, brokers, e2eTopic)
	waitFor(t, "restarted consumer commits", func() bool { return committed(t, brokers, group, e2eTopic) >= end })
	n, _, _ := ts.srv.store.Replay(ctx, user, 0)
	if len(n) != 3 {
		t.Fatalf("outbox has %d entries after recovery, want 3", len(n))
	}
	// At-least-once: the re-read events are pushed again (the client's eventId
	// dedup absorbs them). Not asserted as an exact count — only that nothing is
	// missing and duplicates are possible.
	waitFor(t, "uncommitted events were re-pushed after the restart", func() bool {
		return k1.count(ids[0]) >= 2 && k1.count(ids[1]) >= 2 && k1.count(ids[2]) >= 2
	})
}

// A recipient Redis refuses is parked on a real topic, the offset moves past the
// event, everyone else is unaffected — and once the key is fixed, a redrive
// delivers the event to the parked recipient on their next reconnect.
func TestLifecycle_ParkedRecipientIsRedriven(t *testing.T) {
	brokers, ts, _, ctx := e2eSetup(t)
	group := "p4-e2e-" + uuid.NewString()
	parkedTopic := "p4-parked-" + uuid.NewString()
	ensureTopics(t, brokers, parkedTopic)
	user, probeUser, bad := uuid.NewString(), uuid.NewString(), uuid.NewString()

	rdbOpt, err := redis.ParseURL(testRedisURL())
	if err != nil {
		t.Fatal(err)
	}
	rdb := redis.NewClient(rdbOpt)
	t.Cleanup(func() { _ = rdb.Close() })
	key := "outbox:user:" + bad
	if err := rdb.Set(ctx, key, "not a zset", time.Minute).Err(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { rdb.Del(context.Background(), key) })

	probe := dialUser(t, ts, ctx, probeUser)
	defer probe.CloseNow()
	send(t, ctx, probe, hello(capable, nil))
	readUntilAny(t, ctx, probe, "replay.done")
	pk := collect(probe)

	parker := durable.NewKafkaParker(brokers, parkedTopic)
	defer parker.Close()
	startFanout(t, brokers, group, ts.srv.store, ts, parker)
	waitConsuming(t, brokers, pk, probeUser)

	evID := uuid.NewString()
	produce(t, brokers, e2eTopic, chanMsg(evID, time.Now(), bad, user))
	end := endOffset(t, brokers, e2eTopic)
	waitFor(t, "offset moves past the event with one recipient unwritable", func() bool {
		return committed(t, brokers, group, e2eTopic) >= end
	})
	if n, _, _ := ts.srv.store.Replay(ctx, user, 0); len(n) != 1 {
		t.Fatalf("the healthy recipient has %d entries, want 1", len(n))
	}

	// Parked, with provenance, on the real topic.
	src, err := durable.OpenKafkaSource(ctx, brokers, parkedTopic)
	if err != nil {
		t.Fatal(err)
	}
	m, err := src.Next(ctx)
	if err != nil {
		t.Fatalf("nothing parked: %v", err)
	}
	rec, err := durable.Decode(m.Value)
	_ = src.Close()
	if err != nil || rec.EventID != evID || len(rec.Recipients) != 1 || rec.Recipients[0] != bad || rec.Reason != durable.ReasonRejected {
		t.Fatalf("parked record = %+v (%v)", rec, err)
	}

	// The cause is fixed; redrive.
	if err := rdb.Del(ctx, key).Err(); err != nil {
		t.Fatal(err)
	}
	src, err = durable.OpenKafkaSource(ctx, brokers, parkedTopic)
	if err != nil {
		t.Fatal(err)
	}
	stats, err := durable.Redrive(ctx, src, ts.srv.store, durable.RedriveOptions{Apply: true})
	_ = src.Close()
	if err != nil || stats.Written != 1 {
		t.Fatalf("redrive: %+v %v", stats, err)
	}

	// The parked recipient reconnects and gets the event.
	c := dialUser(t, ts, ctx, bad)
	defer c.CloseNow()
	send(t, ctx, c, hello(capable, nil))
	frames := readUntilAny(t, ctx, c, "replay.done", "replay.failed")
	if frames[len(frames)-1]["type"] != "replay.done" || contains(eventIDs(frames), evID) != 1 {
		t.Fatalf("replay for the redriven recipient: %v", frames)
	}
}
