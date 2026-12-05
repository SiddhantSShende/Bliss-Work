package workermetrics

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/testutil"
)

func gather(t *testing.T, reg *prometheus.Registry) map[string]float64 {
	t.Helper()
	mfs, err := reg.Gather()
	if err != nil {
		t.Fatal(err)
	}
	out := map[string]float64{}
	for _, mf := range mfs {
		for _, m := range mf.Metric {
			var v float64
			switch {
			case m.Gauge != nil:
				v = m.Gauge.GetValue()
			case m.Counter != nil:
				v = m.Counter.GetValue()
			}
			key := mf.GetName()
			for _, l := range m.Label {
				key += "|" + l.GetName() + "=" + l.GetValue()
			}
			out[key] = v
		}
	}
	return out
}

func TestRegistersThreeMetricsWithBoundedLabels(t *testing.T) {
	reg := prometheus.NewRegistry()
	r, err := install(reg, "svc", func() float64 { return 2.5 }, func() (float64, bool) { return 8192, true })
	if err != nil {
		t.Fatal(err)
	}
	r.Queue("outbox").Set(3)
	g := gather(t, reg)
	for key, want := range map[string]float64{
		"worker_queue_depth|runtime=go|service=svc|worker=outbox":      3,
		"worker_cpu_seconds_total|runtime=go|service=svc|worker=process": 2.5,
		"worker_rss_bytes|runtime=go|service=svc|worker=process":         8192,
	} {
		if g[key] != want {
			t.Errorf("%s = %v, want %v (all: %v)", key, g[key], want, g)
		}
	}
	mfs, _ := reg.Gather()
	for _, mf := range mfs {
		for _, m := range mf.Metric {
			for _, l := range m.Label {
				switch l.GetName() {
				case "service", "worker", "runtime":
				default:
					t.Errorf("unbounded label %q on %s", l.GetName(), mf.GetName())
				}
			}
		}
	}
}

func TestQueueDepthRisesFallsAndReturnsToZero(t *testing.T) {
	reg := prometheus.NewRegistry()
	r, _ := install(reg, "svc", CPUSeconds, func() (float64, bool) { return 0, false })
	q := r.Queue("outbox")
	for _, v := range []int64{5, 9, 2, 0} {
		q.Set(v)
		if got := gather(t, reg)["worker_queue_depth|runtime=go|service=svc|worker=outbox"]; got != float64(v) {
			t.Fatalf("depth = %v, want %d", got, v)
		}
	}
	q.Set(-7)
	if got := gather(t, reg)["worker_queue_depth|runtime=go|service=svc|worker=outbox"]; got != 0 {
		t.Fatalf("negative depth not clamped: %v", got)
	}
}

func TestInstallIsIdempotentNoDuplicateRegistrationPanic(t *testing.T) {
	reg := prometheus.NewRegistry()
	a, err := install(reg, "svc", CPUSeconds, func() (float64, bool) { return 1, true })
	if err != nil {
		t.Fatal(err)
	}
	b, err := install(reg, "svc", CPUSeconds, func() (float64, bool) { return 1, true })
	if err != nil || a != b {
		t.Fatalf("second install: %v same=%v", err, a == b)
	}
	if a.Queue("outbox") != a.Queue("outbox") {
		t.Fatal("Queue not memoised")
	}
}

func TestCPUIsRealCPUNotWallClockAndMonotonic(t *testing.T) {
	a := CPUSeconds()
	time.Sleep(200 * time.Millisecond) // wall time, no CPU
	b := CPUSeconds()
	if b < a || b-a > 0.1 {
		t.Fatalf("idle sleep consumed CPU? delta=%v", b-a)
	}
	end := time.Now().Add(250 * time.Millisecond)
	x := 0
	for time.Now().Before(end) {
		x++
	}
	_ = x
	if c := CPUSeconds(); c-b < 0.1 {
		t.Fatalf("busy loop did not register CPU: delta=%v", c-b)
	}
}

func TestRSSIsRealAndOmittedWhenUnsupported(t *testing.T) {
	if v, ok := RSSBytes("/proc/self/statm"); ok && v < 1e6 {
		t.Fatalf("implausible RSS %v", v)
	}
	if _, ok := RSSBytes("/nonexistent/statm"); ok {
		t.Fatal("expected !ok for missing file")
	}
	bad := filepath.Join(t.TempDir(), "statm")
	_ = os.WriteFile(bad, []byte("garbage"), 0o600)
	if _, ok := RSSBytes(bad); ok {
		t.Fatal("expected !ok for malformed file")
	}
	reg := prometheus.NewRegistry()
	_, _ = install(reg, "svc", CPUSeconds, func() (float64, bool) { return 0, false })
	if _, present := gather(t, reg)["worker_rss_bytes|runtime=go|service=svc|worker=process"]; present {
		t.Fatal("rss series must be omitted when unmeasurable")
	}
}

func TestConcurrentUpdatesAndScrapesAreRaceFree(t *testing.T) {
	reg := prometheus.NewRegistry()
	r, _ := install(reg, "svc", CPUSeconds, func() (float64, bool) { return 1, true })
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			q := r.Queue("outbox")
			for j := 0; j < 2000; j++ {
				q.Set(int64(i*10000 + j))
			}
		}(i)
	}
	for i := 0; i < 50; i++ {
		if _, err := reg.Gather(); err != nil {
			t.Fatal(err)
		}
	}
	wg.Wait()
}

func TestPendingSamplerRateLimitsAndKeepsValueOnError(t *testing.T) {
	reg := prometheus.NewRegistry()
	r, _ := install(reg, "svc", CPUSeconds, func() (float64, bool) { return 0, false })
	now := time.Unix(1000, 0)
	s := NewPendingSampler(r.Queue("outbox"), 5*time.Second)
	s.now = func() time.Time { return now }
	calls := 0
	count := func() (int64, error) { calls++; return 7, nil }
	_ = s.Maybe(count)
	_ = s.Maybe(count) // within window
	now = now.Add(5100 * time.Millisecond)
	_ = s.Maybe(count)
	now = now.Add(5100 * time.Millisecond)
	if err := s.Maybe(func() (int64, error) { return 0, errors.New("db down") }); err == nil {
		t.Fatal("expected the error to be returned")
	}
	if calls != 2 {
		t.Fatalf("count called %d times, want 2", calls)
	}
	if got := testutil.ToFloat64(r.depth.WithLabelValues("outbox")); got != 7 {
		t.Fatalf("depth = %v, want 7 (kept after failure)", got)
	}
	if !strings.Contains(CPUName, "_total") {
		t.Fatal("counter sample name must end in _total")
	}
}
