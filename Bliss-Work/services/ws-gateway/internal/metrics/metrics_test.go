package metrics

import (
	"context"
	"errors"
	"fmt"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/testutil"
)

type timeoutErr struct{}

func (timeoutErr) Error() string   { return "i/o timeout" }
func (timeoutErr) Timeout() bool   { return true }
func (timeoutErr) Temporary() bool { return true }

var _ net.Error = timeoutErr{}

func TestStageError_ClassifiesTimeoutsSeparately(t *testing.T) {
	read := func(kind string) float64 { return testutil.ToFloat64(StageErrorsTotal.WithLabelValues("probe", kind)) }
	t0, e0 := read("timeout"), read("error")

	StageError("probe", context.DeadlineExceeded)
	StageError("probe", fmt.Errorf("wrapped: %w", context.DeadlineExceeded))
	StageError("probe", timeoutErr{})
	StageError("probe", errors.New("connection refused"))
	StageError("probe", nil) // not an error: counts nothing

	if got := read("timeout") - t0; got != 3 {
		t.Fatalf("timeouts = %v, want 3 (deadline, wrapped deadline, net timeout)", got)
	}
	if got := read("error") - e0; got != 1 {
		t.Fatalf("errors = %v, want 1", got)
	}
}

// The persist-backlog gauges are read at scrape time from the installed probe, so
// an idle persister can never leave a stale number — and with no probe installed
// they report zero rather than panicking.
func TestPersistBacklogGauges_ReadTheProbeAtScrapeTime(t *testing.T) {
	SetFanoutPersistProbe(func() (int, time.Duration) { return 0, 0 })
	reg := prometheus.NewPedanticRegistry()
	reg.MustRegister(fanoutPersistBacklog, fanoutPersistOldest)

	SetFanoutPersistProbe(func() (int, time.Duration) { return 7, 90 * time.Second })
	want := `
# HELP ws_fanout_persist_backlog Events consumed and pushed live but not yet durably written to the replay outbox (their Kafka offsets are uncommitted).
# TYPE ws_fanout_persist_backlog gauge
ws_fanout_persist_backlog 7
# HELP ws_fanout_persist_oldest_age_seconds Age of the oldest event still waiting for a durable replay-outbox write (0 when none).
# TYPE ws_fanout_persist_oldest_age_seconds gauge
ws_fanout_persist_oldest_age_seconds 90
`
	if err := testutil.GatherAndCompare(reg, strings.NewReader(want)); err != nil {
		t.Fatal(err)
	}
}

// Label cardinality guard: no gateway metric may carry an identifier as a label.
// A user, org, message, event, connection or token as a label is a time series
// per user — those belong in logs. Checked against every registered ws_ family
// that has series, so a metric added later is covered without editing this test.
func TestNoGatewayMetricCarriesAnIdentifierLabel(t *testing.T) {
	// Make sure the families under test have at least one series.
	StageError(StageAckPost, errors.New("x"))
	FanoutEventAgeSeconds.WithLabelValues("t").Observe(1)

	fams, err := prometheus.DefaultGatherer.Gather()
	if err != nil {
		t.Fatal(err)
	}
	banned := []string{"user", "org", "message", "msg", "event", "conn", "token", "session", "recipient", "email"}
	checked := 0
	for _, f := range fams {
		if !strings.HasPrefix(f.GetName(), "ws_") {
			continue
		}
		for _, m := range f.GetMetric() {
			for _, l := range m.GetLabel() {
				for _, b := range banned {
					if strings.Contains(strings.ToLower(l.GetName()), b) {
						t.Errorf("%s has label %q", f.GetName(), l.GetName())
					}
				}
				checked++
			}
		}
	}
	if checked == 0 {
		t.Fatal("found no labelled ws_ series to check; the guard is not testing anything")
	}
}
