package metrics

import (
	"sort"
	"strings"
	"testing"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/testutil"
	dto "github.com/prometheus/client_model/go"
)

// The seven metrics the meeting-lifecycle contract names, with their exact
// label sets. Dashboards, alerts and the Rust implementation all key on these;
// a rename or a new label here is a breaking change to all three.
var meetingMetrics = map[string][]string{
	"messaging_meetings_terminated_total":                   {"call_type", "reason"},
	"messaging_meetings_terminated_unexpectedly_total":      {"call_type", "reason"},
	"messaging_meeting_reconnections_total":                 {"call_type", "reason"},
	"messaging_meeting_heartbeat_timeouts_total":            {"call_type"},
	"messaging_active_meetings":                             nil,
	"messaging_meeting_cleanup_operations_total":            {"rule", "outcome"},
	"messaging_meeting_lifecycle_transition_failures_total": {"rule"},
}

func gatherMeeting(t *testing.T) map[string]*dto.MetricFamily {
	t.Helper()
	fams, err := prometheus.DefaultGatherer.Gather()
	if err != nil {
		t.Fatalf("Gather: %v (a duplicate or inconsistent registration)", err)
	}
	out := map[string]*dto.MetricFamily{}
	for _, f := range fams {
		if _, ok := meetingMetrics[f.GetName()]; ok {
			out[f.GetName()] = f
		}
	}
	return out
}

// Registration is valid (MustRegister did not panic at init, Gather is
// consistent) and every metric is present from process start — a series that
// does not exist yet makes rate() empty, and an alert on an empty result never fires.
func TestMeetingMetricsAreRegisteredAtZeroWithTheContractedNamesAndLabels(t *testing.T) {
	fams := gatherMeeting(t)
	for name, wantLabels := range meetingMetrics {
		f, ok := fams[name]
		if !ok {
			t.Errorf("%s is not exposed at start; pre-register its series", name)
			continue
		}
		for _, m := range f.GetMetric() {
			var got []string
			for _, l := range m.GetLabel() {
				got = append(got, l.GetName())
			}
			// Prometheus exposes labels sorted by name, so compare as sets.
			sort.Strings(got)
			want := append([]string{}, wantLabels...)
			sort.Strings(want)
			if strings.Join(got, ",") != strings.Join(want, ",") {
				t.Errorf("%s has labels %v, want %v", name, got, wantLabels)
				break
			}
		}
	}
}

// Prometheus naming conventions (counters end in _total, no unit suffix on a
// gauge, help text present) — the linter dashboards' authors would run.
func TestMeetingMetricsPassThePrometheusLinter(t *testing.T) {
	names := make([]string, 0, len(meetingMetrics))
	for n := range meetingMetrics {
		names = append(names, n)
	}
	problems, err := testutil.GatherAndLint(prometheus.DefaultGatherer, names...)
	if err != nil {
		t.Fatal(err)
	}
	for _, p := range problems {
		t.Errorf("lint: %s: %s", p.Metric, p.Text)
	}
}

// No label may take an unbounded value: every one is from the closed sets in
// calls.go. This is the guard against a call id, user id or error string ever
// becoming a label (cardinality that grows with traffic).
func TestMeetingMetricLabelValuesAreBounded(t *testing.T) {
	allowed := map[string]map[string]bool{
		"call_type": set(CallTypeDirect, CallTypeGroup, CallTypeUnknown),
		"reason":    set(append(append([]string{}, AllEndReasons...), ReconnectReasonPresenceRestored)...),
		"rule":      set(rules()...),
		"outcome":   set(outcomes()...),
	}
	total := 0
	for name, f := range gatherMeeting(t) {
		for _, m := range f.GetMetric() {
			total++
			for _, l := range m.GetLabel() {
				if !allowed[l.GetName()][l.GetValue()] {
					t.Errorf("%s{%s=%q} is outside the bounded label set", name, l.GetName(), l.GetValue())
				}
			}
		}
	}
	// A hard ceiling on the whole family: all combinations of the closed sets,
	// and no more. If this grows, a label has become unbounded.
	if total > 200 {
		t.Errorf("%d meeting series at start — expected well under 200", total)
	}
}

// Unexpected terminations are a strict subset of all terminations, by reason.
func TestUnexpectedEndReasonsAreASubsetOfAllEndReasons(t *testing.T) {
	all := set(AllEndReasons...)
	for _, r := range UnexpectedEndReasons {
		if !all[r] {
			t.Errorf("%q is counted as unexpected but is not a termination reason", r)
		}
	}
	// And the ones a person asked for are never "unexpected".
	for _, r := range []string{EndReasonHostEnded, EndReasonHostLeft, EndReasonDeclined, EndReasonScheduledEnd, EndReasonRingUnanswered} {
		for _, u := range UnexpectedEndReasons {
			if r == u {
				t.Errorf("%q is an explicit action or the schedule, not an unexpected ending", r)
			}
		}
	}
}

// The counters move when asked to (the vectors accept exactly these labels).
func TestMeetingCountersAcceptTheirContractedLabels(t *testing.T) {
	before := testutil.ToFloat64(MeetingTerminatedUnexpectedlyTotal.WithLabelValues(CallTypeGroup, EndReasonEmpty))
	MeetingTerminatedUnexpectedlyTotal.WithLabelValues(CallTypeGroup, EndReasonEmpty).Inc()
	if got := testutil.ToFloat64(MeetingTerminatedUnexpectedlyTotal.WithLabelValues(CallTypeGroup, EndReasonEmpty)); got != before+1 {
		t.Fatalf("counter did not move: %v → %v", before, got)
	}
}

func set(vs ...string) map[string]bool {
	m := make(map[string]bool, len(vs))
	for _, v := range vs {
		m[v] = true
	}
	return m
}

func rules() []string {
	out := append([]string{}, FailureRules...)
	for _, p := range CleanupSeries {
		out = append(out, p[0])
	}
	return out
}

func outcomes() []string {
	var out []string
	for _, p := range CleanupSeries {
		out = append(out, p[1])
	}
	return out
}
