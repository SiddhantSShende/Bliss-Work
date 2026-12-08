// Package workermetrics exposes worker_queue_depth, worker_cpu_seconds and
// worker_rss_bytes. Definitions match the Python (outbox_dlq/worker_metrics.py)
// and Rust (bliss-worker-metrics) implementations — see docs/OBSERVABILITY-ALERTS.md (Worker metrics section).
//
//	worker_queue_depth{service,worker,runtime}            gauge   last value the worker reported
//	worker_cpu_seconds_total{service,worker="process",..} counter user+system CPU of the PROCESS (getrusage)
//	worker_rss_bytes{service,worker="process",..}         gauge   resident set of the PROCESS (/proc/self/statm)
//
// CPU and RSS are computed at scrape time (CounterFunc/GaugeFunc): no goroutine,
// no timer, no work between scrapes. RSS is Linux-only; where /proc is missing
// the series is omitted rather than substituted with a different quantity (Go's
// MemStats are heap numbers, not RSS). Labels are bounded: service and worker
// are fixed strings chosen in code.
package workermetrics

import (
	"errors"
	"os"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/prometheus/client_golang/prometheus"
)

const (
	// Runtime is the value of the runtime label.
	Runtime = "go"

	QueueDepthName = "worker_queue_depth"
	CPUName        = "worker_cpu_seconds_total"
	RSSName        = "worker_rss_bytes"
)

var pageSize = float64(os.Getpagesize())

// CPUSeconds returns cumulative user+system CPU seconds of this process.
func CPUSeconds() float64 {
	var ru syscall.Rusage
	if err := syscall.Getrusage(syscall.RUSAGE_SELF, &ru); err != nil {
		return 0
	}
	return tv(ru.Utime) + tv(ru.Stime)
}

func tv(t syscall.Timeval) float64 { return float64(t.Sec) + float64(t.Usec)/1e6 }

// RSSBytes returns the resident set size from statmPath (normally
// /proc/self/statm) and false when it cannot be read.
func RSSBytes(statmPath string) (float64, bool) {
	b, err := os.ReadFile(statmPath)
	if err != nil {
		return 0, false
	}
	f := strings.Fields(string(b))
	if len(f) < 2 {
		return 0, false
	}
	pages, err := strconv.ParseFloat(f[1], 64)
	if err != nil {
		return 0, false
	}
	return pages * pageSize, true
}

// Registry owns one service's worker metrics.
type Registry struct {
	service string
	depth   *prometheus.GaugeVec
	mu      sync.Mutex
	queues  map[string]*Queue
}

var (
	installMu sync.Mutex
	installed = map[prometheus.Registerer]map[string]*Registry{}
)

// Install registers the metrics for service on reg. It is idempotent per
// (registry, service): a second call returns the first Registry instead of
// panicking on duplicate registration.
func Install(reg prometheus.Registerer, service string) (*Registry, error) {
	return install(reg, service, CPUSeconds, func() (float64, bool) { return RSSBytes("/proc/self/statm") })
}

func install(reg prometheus.Registerer, service string, cpu func() float64, rss func() (float64, bool)) (*Registry, error) {
	installMu.Lock()
	defer installMu.Unlock()
	if r, ok := installed[reg][service]; ok {
		return r, nil
	}
	proc := prometheus.Labels{"service": service, "worker": "process", "runtime": Runtime}
	r := &Registry{
		service: service,
		queues:  map[string]*Queue{},
		depth: prometheus.NewGaugeVec(prometheus.GaugeOpts{
			Name:        QueueDepthName,
			Help:        "Items waiting for a worker (bounded, last value reported by the worker).",
			ConstLabels: prometheus.Labels{"service": service, "runtime": Runtime},
		}, []string{"worker"}),
	}
	cs := []prometheus.Collector{
		r.depth,
		prometheus.NewCounterFunc(prometheus.CounterOpts{
			Name: CPUName, Help: "Cumulative user+system CPU seconds of the worker process.", ConstLabels: proc,
		}, cpu),
		&rssCollector{desc: prometheus.NewDesc(RSSName, "Resident set size of the worker process in bytes.", nil, proc), rss: rss},
	}
	for _, c := range cs {
		if err := reg.Register(c); err != nil {
			var are prometheus.AlreadyRegisteredError
			if !errors.As(err, &are) {
				return nil, err
			}
		}
	}
	if installed[reg] == nil {
		installed[reg] = map[string]*Registry{}
	}
	installed[reg][service] = r
	return r, nil
}

// rssCollector omits the series when RSS cannot be measured.
type rssCollector struct {
	desc *prometheus.Desc
	rss  func() (float64, bool)
}

func (c *rssCollector) Describe(ch chan<- *prometheus.Desc) { ch <- c.desc }
func (c *rssCollector) Collect(ch chan<- prometheus.Metric) {
	if v, ok := c.rss(); ok {
		ch <- prometheus.MustNewConstMetric(c.desc, prometheus.GaugeValue, v)
	}
}

// Queue is one worker's depth gauge. Safe for concurrent use.
type Queue struct{ g prometheus.Gauge }

// Queue returns the depth handle for a worker (created on first use).
func (r *Registry) Queue(worker string) *Queue {
	r.mu.Lock()
	defer r.mu.Unlock()
	if q, ok := r.queues[worker]; ok {
		return q
	}
	q := &Queue{g: r.depth.WithLabelValues(worker)}
	r.queues[worker] = q
	return q
}

// Set records the current depth (negative values are clamped to zero).
func (q *Queue) Set(n int64) {
	if n < 0 {
		n = 0
	}
	q.g.Set(float64(n))
}

// PendingSampler rate-limits a bounded backlog count so a poll loop can call
// Maybe on every tick without a query per tick.
type PendingSampler struct {
	q           *Queue
	minInterval time.Duration
	now         func() time.Time
	mu          sync.Mutex
	last        time.Time
}

// NewPendingSampler samples at most once per minInterval.
func NewPendingSampler(q *Queue, minInterval time.Duration) *PendingSampler {
	return &PendingSampler{q: q, minInterval: minInterval, now: time.Now}
}

// Maybe runs count when due. A failed count keeps the previous value and is
// returned so the caller may log it; it never blocks the worker.
func (s *PendingSampler) Maybe(count func() (int64, error)) error {
	s.mu.Lock()
	if !s.last.IsZero() && s.now().Sub(s.last) < s.minInterval {
		s.mu.Unlock()
		return nil
	}
	s.last = s.now()
	s.mu.Unlock()
	n, err := count()
	if err != nil {
		return err
	}
	s.q.Set(n)
	return nil
}
