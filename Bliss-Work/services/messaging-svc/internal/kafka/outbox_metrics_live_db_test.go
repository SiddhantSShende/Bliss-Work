package kafka

// Live scrape of the worker metrics (Phase 6B): the REAL outbox poller (real claim/lease SQL on a real Postgres; only the broker is a
// stand-in) is run as a goroutine, and its metrics are read through the real promhttp handler over a socket — the same handler the
// service mounts on /metrics. Opt-in like the other *_db_test.go files (MESSAGING_TEST_DATABASE_URL).
//
// One deliberate difference from production wiring: the depth sampler interval is 100 ms instead of 5 s so the test can observe
// several states in seconds. The rate limiting itself is covered by the workermetrics unit tests.

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/promhttp"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/shared-workermetrics"
)

// scrapeWorkerSeries returns every worker_* sample from url keyed by its full series text (name{labels}).
func scrapeWorkerSeries(t *testing.T, url string) map[string]float64 {
	t.Helper()
	resp, err := http.Get(url)
	if err != nil {
		t.Fatalf("scrape: %v", err)
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	out := map[string]float64{}
	for _, line := range strings.Split(string(b), "\n") {
		if !strings.HasPrefix(line, "worker_") {
			continue
		}
		i := strings.LastIndex(line, " ")
		v, err := strconv.ParseFloat(line[i+1:], 64)
		if err != nil {
			t.Fatalf("unparseable sample %q", line)
		}
		out[line[:i]] = v
	}
	return out
}

func seriesWith(m map[string]float64, name, worker string) (string, float64, bool) {
	for k, v := range m {
		if strings.HasPrefix(k, name+"{") && strings.Contains(k, `worker="`+worker+`"`) {
			return k, v, true
		}
	}
	return "", 0, false
}

func waitDepth(t *testing.T, url string, want float64, within time.Duration) map[string]float64 {
	t.Helper()
	deadline := time.Now().Add(within)
	var last map[string]float64
	for time.Now().Before(deadline) {
		last = scrapeWorkerSeries(t, url)
		if _, v, ok := seriesWith(last, "worker_queue_depth", "outbox"); ok && v == want {
			return last
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatalf("worker_queue_depth{worker=\"outbox\"} never reached %v within %v; last scrape: %v", want, within, last)
	return nil
}

func TestWorkerMetrics_LiveScrapeOfARunningOutboxPoller(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	broker := newFakeBroker()
	var mu sync.Mutex
	down := false
	broker.fail = func([]kafka.Message) error {
		mu.Lock()
		defer mu.Unlock()
		if down {
			return errors.New("broker unavailable (injected)")
		}
		return nil
	}

	p := newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: 40 * time.Millisecond, Listen: false})
	wm, err := workermetrics.Install(prometheus.DefaultRegisterer, "messaging-svc")
	if err != nil {
		t.Fatal(err)
	}
	p.depth = workermetrics.NewPendingSampler(wm.Queue("outbox"), 100*time.Millisecond) // see the header comment
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)

	srv := httptest.NewServer(promhttp.Handler())
	defer srv.Close()

	// 1. idle: empty outbox
	idle := waitDepth(t, srv.URL, 0, 5*time.Second)
	_, cpu0, okCPU := seriesWith(idle, "worker_cpu_seconds_total", "process")
	_, rss0, okRSS := seriesWith(idle, "worker_rss_bytes", "process")
	if !okCPU || !okRSS || cpu0 <= 0 || rss0 < 1<<20 {
		t.Fatalf("idle scrape lacks real process series: cpu=%v ok=%v rss=%v ok=%v", cpu0, okCPU, rss0, okRSS)
	}

	// 2. backlog: broker down, 40 events enqueued, none can be published
	mu.Lock()
	down = true
	mu.Unlock()
	for i := 0; i < 40; i++ {
		insertEvent(t, verify, fmt.Sprintf("metrics-backlog-%d-%d", i, time.Now().UnixNano()))
	}
	backlog := waitDepth(t, srv.URL, 40, 10*time.Second)
	time.Sleep(500 * time.Millisecond)
	still := scrapeWorkerSeries(t, srv.URL)
	if _, v, _ := seriesWith(still, "worker_queue_depth", "outbox"); v != 40 {
		t.Fatalf("backlog must persist while the broker is down, got %v", v)
	}

	// 3. recovery: broker back, queue drains to zero
	mu.Lock()
	down = false
	mu.Unlock()
	recovered := waitDepth(t, srv.URL, 0, 10*time.Second)

	// 4. CPU counter advances when the process burns CPU, never goes backwards
	end := time.Now().Add(400 * time.Millisecond)
	for x := 0; time.Now().Before(end); x++ {
		_ = x * x
	}
	after := scrapeWorkerSeries(t, srv.URL)
	_, cpu1, _ := seriesWith(after, "worker_cpu_seconds_total", "process")
	if cpu1 < cpu0 {
		t.Fatalf("CPU counter went backwards: %v -> %v", cpu0, cpu1)
	}
	if cpu1-cpu0 < 0.3 {
		t.Fatalf("CPU counter did not advance by the ~0.4 s just burned: %v -> %v", cpu0, cpu1)
	}

	// 5. label hygiene: only service/worker/runtime
	for _, m := range []map[string]float64{idle, backlog, recovered, after} {
		for series := range m {
			l := series[strings.Index(series, "{")+1 : strings.LastIndex(series, "}")]
			for _, kv := range strings.Split(l, ",") {
				switch strings.SplitN(kv, "=", 2)[0] {
				case "service", "worker", "runtime":
				default:
					t.Fatalf("unexpected label in %q", series)
				}
			}
		}
	}

	var lines []string
	for _, st := range []struct {
		n string
		m map[string]float64
	}{{"idle", idle}, {"backlog(40, broker down)", backlog}, {"recovered", recovered}, {"after 0.4s CPU burn", after}} {
		_, d, _ := seriesWith(st.m, "worker_queue_depth", "outbox")
		_, c, _ := seriesWith(st.m, "worker_cpu_seconds_total", "process")
		_, r, _ := seriesWith(st.m, "worker_rss_bytes", "process")
		lines = append(lines, fmt.Sprintf("%-26s depth=%v cpu_s=%.3f rss_MB=%.1f", st.n, d, c, r/1e6))
	}
	t.Logf("live scrape (go, messaging-svc outbox poller):\n  %s", strings.Join(lines, "\n  "))
}
