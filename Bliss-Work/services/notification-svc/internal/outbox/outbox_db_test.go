package outbox

// Outbox publisher against a REAL Postgres with a stand-in broker (Phase 6B, notification-svc had no outbox tests):
//   - cancellation mid-publish releases the lease and charges no attempt (a restarted publisher is not stalled for 30 s);
//   - two replicas sharing one key never publish it out of order (the claim lock; see publishBatch);
//   - the worker metrics, scraped from the real promhttp handler while the real publishBatch runs.
//
// Opt-in: NOTIFICATION_TEST_DATABASE_URL (a throwaway database; the migrations are applied to it).

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/promhttp"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/notification-svc/internal/db"
	"github.com/task-board/shared-workermetrics"
)

type fakeWriter struct {
	mu    sync.Mutex
	order []string
	fail  func(ctx context.Context, msgs []kafka.Message) error
}

func (w *fakeWriter) WriteMessages(ctx context.Context, msgs ...kafka.Message) error {
	if w.fail != nil {
		if err := w.fail(ctx, msgs); err != nil {
			return err
		}
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	for _, m := range msgs {
		w.order = append(w.order, string(m.Value))
	}
	return nil
}
func (w *fakeWriter) Close() error { return nil }
func (w *fakeWriter) count() int   { w.mu.Lock(); defer w.mu.Unlock(); return len(w.order) }

func testPool(t *testing.T) *pgxpool.Pool {
	t.Helper()
	dsn := os.Getenv("NOTIFICATION_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("NOTIFICATION_TEST_DATABASE_URL not set")
	}
	ctx := context.Background()
	pool, err := db.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}
	// start every test from an empty queue (rows are marked published rather than deleted: the table keeps its history)
	if _, err := pool.Exec(ctx, `UPDATE outbox SET published_at = now(), lease_owner = NULL, lease_until = NULL WHERE published_at IS NULL`); err != nil {
		t.Fatal(err)
	}
	return pool
}

func newTestPublisher(pool *pgxpool.Pool, w messageWriter) *Publisher {
	p := NewPublisher(pool, []string{"unused:9092"}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	p.writer = w // never talk to a real broker
	return p
}

func enqueue(t *testing.T, pool *pgxpool.Pool, key, marker string) {
	t.Helper()
	if _, err := pool.Exec(context.Background(),
		`INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, 'notifications.events.v1', $2, $3::jsonb)`,
		uuid.Must(uuid.NewV7()), key, fmt.Sprintf(`{"marker":%q}`, marker)); err != nil {
		t.Fatalf("enqueue: %v", err)
	}
}

type rowState struct {
	published bool
	owner     *string
	attempts  int
}

func stateOf(t *testing.T, pool *pgxpool.Pool, marker string) rowState {
	t.Helper()
	var r rowState
	if err := pool.QueryRow(context.Background(),
		`SELECT published_at IS NOT NULL, lease_owner, publish_attempts FROM outbox WHERE payload->>'marker' = $1`, marker).
		Scan(&r.published, &r.owner, &r.attempts); err != nil {
		t.Fatalf("state: %v", err)
	}
	return r
}

// A publisher cancelled while a batch is in flight must hand its leases back immediately and must not charge an attempt.
func TestPublishBatch_CancelledMidPublishReleasesTheLeaseAndChargesNothing(t *testing.T) {
	pool := testPool(t)
	marker := "cancel-" + uuid.NewString()
	enqueue(t, pool, "k-cancel", marker)

	inFlight := make(chan struct{})
	hang := &fakeWriter{fail: func(ctx context.Context, _ []kafka.Message) error {
		close(inFlight)
		<-ctx.Done() // the broker never answers; only cancellation ends the write
		return ctx.Err()
	}}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- newTestPublisher(pool, hang).publishBatch(ctx) }()
	<-inFlight
	// the row is leased to the in-flight publisher
	if st := stateOf(t, pool, marker); st.owner == nil || st.published {
		t.Fatalf("expected a live lease while the publish is in flight, got %+v", st)
	}
	cancel()
	if err := <-done; err == nil {
		t.Fatal("a cancelled publish must report an error")
	}
	st := stateOf(t, pool, marker)
	if st.owner != nil || st.published || st.attempts != 0 {
		t.Fatalf("after cancellation the row must be unleased, unpublished and uncharged; got owner=%v published=%v attempts=%d", st.owner, st.published, st.attempts)
	}
	// and a replacement publishes it at once (not after the 30 s lease)
	ok := &fakeWriter{}
	start := time.Now()
	if err := newTestPublisher(pool, ok).publishBatch(context.Background()); err != nil {
		t.Fatal(err)
	}
	if ok.count() != 1 || time.Since(start) > 2*time.Second {
		t.Fatalf("replacement should publish the row immediately; published=%d after %v", ok.count(), time.Since(start))
	}
	if st := stateOf(t, pool, marker); !st.published || st.owner != nil {
		t.Fatalf("row not completed by the replacement: %+v", st)
	}
}

// Two replicas, one key: every event reaches the broker, once, and in insertion order.
func TestPublishBatch_TwoReplicasNeverPublishAKeyOutOfOrder(t *testing.T) {
	pool := testPool(t)
	w := &fakeWriter{} // both replicas share the broker
	ctx, cancel := context.WithCancel(context.Background())
	var wg sync.WaitGroup
	for i := 0; i < 2; i++ {
		p := newTestPublisher(pool, w)
		wg.Add(1)
		go func() {
			defer wg.Done()
			for ctx.Err() == nil {
				_ = p.publishBatch(ctx) // Run() ticks every 500 ms; spin faster so the claim race is exercised
				time.Sleep(2 * time.Millisecond)
			}
		}()
	}
	const n = 200
	want := make(map[string]int, n)
	for i := 0; i < n; i++ {
		m := fmt.Sprintf("order-%03d", i)
		want[fmt.Sprintf(`{"marker": %q}`, m)] = i
		enqueue(t, pool, "k-order", m)
		time.Sleep(time.Millisecond)
	}
	deadline := time.Now().Add(20 * time.Second)
	for w.count() < n && time.Now().Before(deadline) {
		time.Sleep(20 * time.Millisecond)
	}
	time.Sleep(200 * time.Millisecond)
	cancel()
	wg.Wait()
	w.mu.Lock()
	defer w.mu.Unlock()
	if len(w.order) != n {
		t.Fatalf("published %d events, want exactly %d (no loss, no duplicate)", len(w.order), n)
	}
	for pos, v := range w.order {
		if want[v] != pos {
			t.Fatalf("key published out of order: position %d carried event %d (%s)", pos, want[v], v)
		}
	}
}

func scrape(t *testing.T, url string) map[string]float64 {
	t.Helper()
	resp, err := http.Get(url)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	out := map[string]float64{}
	for _, line := range strings.Split(string(b), "\n") {
		if strings.HasPrefix(line, "worker_") {
			i := strings.LastIndex(line, " ")
			v, err := strconv.ParseFloat(line[i+1:], 64)
			if err != nil {
				t.Fatalf("bad sample %q", line)
			}
			out[line[:i]] = v
		}
	}
	return out
}

func find(m map[string]float64, name, worker string) (float64, bool) {
	for k, v := range m {
		if strings.HasPrefix(k, name+"{") && strings.Contains(k, `worker="`+worker+`"`) && strings.Contains(k, `service="notification-svc"`) {
			return v, true
		}
	}
	return 0, false
}

func TestWorkerMetrics_LiveScrapeOfTheNotificationPublisher(t *testing.T) {
	pool := testPool(t)
	var mu sync.Mutex
	down := false
	w := &fakeWriter{fail: func(context.Context, []kafka.Message) error {
		mu.Lock()
		defer mu.Unlock()
		if down {
			return errors.New("broker unavailable (injected)")
		}
		return nil
	}}
	p := newTestPublisher(pool, w)
	wm, err := workermetrics.Install(prometheus.DefaultRegisterer, "notification-svc")
	if err != nil {
		t.Fatal(err)
	}
	p.depth = workermetrics.NewPendingSampler(wm.Queue("outbox"), 0) // sample on every tick (production: every 5 s)
	srv := httptest.NewServer(promhttp.Handler())
	defer srv.Close()
	ctx := context.Background()
	tickAndRead := func() map[string]float64 { p.tick(ctx); return scrape(t, srv.URL) }

	idle := tickAndRead()
	if d, ok := find(idle, "worker_queue_depth", "outbox"); !ok || d != 0 {
		t.Fatalf("idle depth = %v (present=%v), want 0", d, ok)
	}
	cpu0, okC := find(idle, "worker_cpu_seconds_total", "process")
	rss0, okR := find(idle, "worker_rss_bytes", "process")
	if !okC || !okR || cpu0 <= 0 || rss0 < 1<<20 {
		t.Fatalf("idle scrape lacks real process series: cpu=%v rss=%v", cpu0, rss0)
	}

	mu.Lock()
	down = true
	mu.Unlock()
	for i := 0; i < 30; i++ {
		enqueue(t, pool, "k-metrics", fmt.Sprintf("metrics-%d-%d", i, time.Now().UnixNano()))
	}
	backlog := tickAndRead()
	if d, _ := find(backlog, "worker_queue_depth", "outbox"); d != 30 {
		t.Fatalf("backlog depth = %v, want 30 (broker down: rows stay pending)", d)
	}

	mu.Lock()
	down = false
	mu.Unlock()
	if err := p.publishBatch(ctx); err != nil { // drains the batch
		t.Fatalf("publishBatch after recovery: %v", err)
	}
	recovered := tickAndRead() // re-samples
	if d, _ := find(recovered, "worker_queue_depth", "outbox"); d != 0 {
		t.Fatalf("recovered depth = %v, want 0", d)
	}
	end := time.Now().Add(400 * time.Millisecond)
	for x := 0; time.Now().Before(end); x++ {
		_ = x * x
	}
	after := scrape(t, srv.URL)
	cpu1, _ := find(after, "worker_cpu_seconds_total", "process")
	if cpu1-cpu0 < 0.3 {
		t.Fatalf("CPU counter did not advance by the ~0.4 s burned: %v -> %v", cpu0, cpu1)
	}
	for series := range after {
		l := series[strings.Index(series, "{")+1 : strings.LastIndex(series, "}")]
		for _, kv := range strings.Split(l, ",") {
			switch strings.SplitN(kv, "=", 2)[0] {
			case "service", "worker", "runtime":
			default:
				t.Fatalf("unexpected label in %q", series)
			}
		}
	}
	d0, _ := find(idle, "worker_queue_depth", "outbox")
	d1, _ := find(backlog, "worker_queue_depth", "outbox")
	d2, _ := find(recovered, "worker_queue_depth", "outbox")
	rss1, _ := find(after, "worker_rss_bytes", "process")
	t.Logf("live scrape (go, notification-svc publisher): idle depth=%v | backlog (broker down) depth=%v | recovered depth=%v | cpu %.3f -> %.3f s | rss %.1f -> %.1f MB",
		d0, d1, d2, cpu0, cpu1, rss0/1e6, rss1/1e6)
}

// ── Lease renewal (Phase 6B criterion 9) ─────────────────────────────────────────────────────────────────────────
func leaseLeft(t *testing.T, pool *pgxpool.Pool, marker string) (owner *string, left float64) {
	t.Helper()
	if err := pool.QueryRow(context.Background(),
		`SELECT lease_owner, coalesce(extract(epoch FROM (lease_until - now())), -1)::float8 FROM outbox WHERE payload->>'marker' = $1`, marker).Scan(&owner, &left); err != nil {
		t.Fatal(err)
	}
	return
}

func TestPublishBatch_LeaseIsRenewedWhileBlockedAndRenewalStopsAtCompletion(t *testing.T) {
	pool := testPool(t)
	old := leaseRenewInterval
	leaseRenewInterval = 200 * time.Millisecond
	defer func() { leaseRenewInterval = old }()
	marker := "renew-" + uuid.NewString()
	enqueue(t, pool, "k-renew", marker)

	started, release := make(chan struct{}), make(chan struct{})
	w := &fakeWriter{fail: func(ctx context.Context, _ []kafka.Message) error {
		close(started)
		select {
		case <-release:
			return nil
		case <-ctx.Done():
			return ctx.Err()
		}
	}}
	done := make(chan error, 1)
	go func() { done <- newTestPublisher(pool, w).publishBatch(context.Background()) }()
	<-started

	// a claimed row has a lease token and an expiry
	owner, left := leaseLeft(t, pool, marker)
	if owner == nil || left < 25 || left > 31 {
		t.Fatalf("claimed row must carry a lease token and ~30 s expiry; owner=%v left=%.1f", owner, left)
	}
	// shorten the live lease to 1 s (as if the publish had been blocked ~29 s): renewal must extend it again while blocked
	if _, err := pool.Exec(context.Background(), `UPDATE outbox SET lease_until = now() + interval '1 second' WHERE payload->>'marker' = $1`, marker); err != nil {
		t.Fatal(err)
	}
	time.Sleep(900 * time.Millisecond)
	owner2, left2 := leaseLeft(t, pool, marker)
	if owner2 == nil || *owner2 != *owner || left2 < 25 {
		t.Fatalf("lease not renewed while the publish is blocked: owner=%v (was %v) left=%.1f", owner2, *owner, left2)
	}
	// no transaction is held open across the blocked broker call
	var idleInTx int
	if err := pool.QueryRow(context.Background(), `SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND state LIKE 'idle in transaction%'`).Scan(&idleInTx); err != nil {
		t.Fatal(err)
	}
	if idleInTx != 0 {
		t.Fatalf("%d sessions are 'idle in transaction' while the broker call is blocked", idleInTx)
	}
	close(release)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	// completion ends the claim and stops renewal: nothing re-leases the row afterwards
	time.Sleep(600 * time.Millisecond)
	if st := stateOf(t, pool, marker); !st.published || st.owner != nil {
		t.Fatalf("row must be published with no lease after completion: %+v", st)
	}
}

func TestRenewLease_StaleWorkerCannotRenewAReclaimedClaim(t *testing.T) {
	pool := testPool(t)
	old := leaseRenewInterval
	leaseRenewInterval = 50 * time.Millisecond
	defer func() { leaseRenewInterval = old }()
	marker := "stale-" + uuid.NewString()
	enqueue(t, pool, "k-stale", marker)
	// worker B holds the (re)claimed row; worker A (stale token) tries to keep "its" lease alive
	if _, err := pool.Exec(context.Background(), `UPDATE outbox SET lease_owner = 'worker-B', lease_until = now() + interval '3 seconds' WHERE payload->>'marker' = $1`, marker); err != nil {
		t.Fatal(err)
	}
	p := newTestPublisher(pool, &fakeWriter{})
	stopped := make(chan struct{})
	go func() { p.renewLease(context.Background(), "worker-A"); close(stopped) }()
	select {
	case <-stopped:
	case <-time.After(3 * time.Second):
		t.Fatal("renewal by a stale token must stop (0 rows matched)")
	}
	owner, left := leaseLeft(t, pool, marker)
	if owner == nil || *owner != "worker-B" || left > 3.5 {
		t.Fatalf("stale renewal touched B's lease: owner=%v left=%.1f", owner, left)
	}
	// B can still complete it
	if _, err := pool.Exec(context.Background(), `UPDATE outbox SET published_at = now(), lease_owner = NULL, lease_until = NULL WHERE payload->>'marker' = $1 AND lease_owner = 'worker-B'`, marker); err != nil {
		t.Fatal(err)
	}
	if st := stateOf(t, pool, marker); !st.published || st.owner != nil {
		t.Fatalf("B could not complete: %+v", st)
	}
}
