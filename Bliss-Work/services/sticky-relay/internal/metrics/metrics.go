// Package metrics renders this process's counters as Prometheus text
// exposition format, hand-rolled rather than via client_golang.
//
// sticky-relay serves no request traffic (see cmd/sticky-relay/main.go's
// package doc) — it is a single-replica background sweeper — so there is no
// http_requests_total/http_request_duration_seconds here to match the
// request-serving services' convention. What's worth exposing is sweep-loop
// health: whether sweeps are completing, how many nudges go out, and how
// often fetch/publish fail.
package metrics

import (
	"fmt"
	"strings"
	"sync/atomic"
	"time"
)

var (
	sweepsTotal          atomic.Int64
	fetchFailuresTotal   atomic.Int64
	publishFailuresTotal atomic.Int64
	nudgesPublishedTotal atomic.Int64
	pinsClaimedTotal     atomic.Int64
	lastSuccessUnix      atomic.Int64

	startedAt = time.Now()
)

func RecordSweep() {
	sweepsTotal.Add(1)
}

func RecordFetchFailure() {
	fetchFailuresTotal.Add(1)
}

func RecordPublishFailure() {
	publishFailuresTotal.Add(1)
}

func RecordNudgesPublished(n int) {
	if n <= 0 {
		return
	}
	nudgesPublishedTotal.Add(int64(n))
}

func RecordPinsClaimed(n int) {
	if n <= 0 {
		return
	}
	pinsClaimedTotal.Add(int64(n))
}

// RecordSuccess marks a sweep tick that reached the end without a fetch or
// publish failure (including a no-op tick with nothing to do).
func RecordSuccess() {
	lastSuccessUnix.Store(time.Now().Unix())
}

// Render returns the current counters in Prometheus text exposition format
// 0.0.4.
func Render() []byte {
	var b strings.Builder

	writeMetric(&b, "sticky_relay_sweeps_total", "counter",
		"Total sweep ticks run.", sweepsTotal.Load())
	writeMetric(&b, "sticky_relay_fetch_failures_total", "counter",
		"Sweep ticks that failed fetching undelivered pins from sticky-svc.", fetchFailuresTotal.Load())
	writeMetric(&b, "sticky_relay_publish_failures_total", "counter",
		"Sweep ticks that failed publishing refresh nudges to Kafka.", publishFailuresTotal.Load())
	writeMetric(&b, "sticky_relay_nudges_published_total", "counter",
		"Total refresh nudges successfully published.", nudgesPublishedTotal.Load())
	writeMetric(&b, "sticky_relay_pins_claimed_total", "counter",
		"Total undelivered pins claimed from sticky-svc (one delivery attempt spent each).", pinsClaimedTotal.Load())

	last := lastSuccessUnix.Load()
	writeGaugeHelp(&b, "sticky_relay_last_successful_sweep_timestamp_seconds",
		"Unix timestamp of the last sweep tick that completed without a fetch or publish failure. 0 if none yet.")
	fmt.Fprintf(&b, "sticky_relay_last_successful_sweep_timestamp_seconds %d\n", last)

	writeGaugeHelp(&b, "sticky_relay_uptime_seconds", "Seconds since this process started.")
	fmt.Fprintf(&b, "sticky_relay_uptime_seconds %.3f\n", time.Since(startedAt).Seconds())

	return []byte(b.String())
}

func writeMetric(b *strings.Builder, name, typ, help string, value int64) {
	fmt.Fprintf(b, "# HELP %s %s\n# TYPE %s %s\n%s %d\n", name, help, name, typ, name, value)
}

func writeGaugeHelp(b *strings.Builder, name, help string) {
	fmt.Fprintf(b, "# HELP %s %s\n# TYPE %s gauge\n", name, help, name)
}
