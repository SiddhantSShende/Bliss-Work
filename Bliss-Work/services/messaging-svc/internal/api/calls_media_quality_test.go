package api

// Contract tests for the "media_quality" telemetry event. The cases live in
// testdata/media_quality_contract.json and are shared with the Rust
// messaging-svc and the client (packages/app/src/lib/rtcTuning.contract.test.ts):
// all three must accept and reject exactly the same bodies and record exactly
// the same values in the same units. No database needed — the handler's
// roster/tenant check is covered by calls_telemetry_http_db_test.go.

import (
	"bytes"
	"encoding/json"
	"math"
	"os"
	"sort"
	"testing"

	"github.com/prometheus/client_golang/prometheus"
	dto "github.com/prometheus/client_model/go"

	"github.com/task-board/messaging-svc/internal/metrics"
)

type contractCase struct {
	Name         string             `json:"name"`
	Valid        bool               `json:"valid"`
	Body         json.RawMessage    `json:"body"`
	Raw          string             `json:"raw"`
	Observations map[string]float64 `json:"observations"`
}

type contractMetric struct {
	Name    string    `json:"name"`
	Labels  []string  `json:"labels"`
	Buckets []float64 `json:"buckets"`
}

type contractFile struct {
	Limits      map[string]float64  `json:"limits"`
	Metrics     []contractMetric    `json:"metrics"`
	LabelValues map[string][]string `json:"labelValues"`
	Cases       []contractCase      `json:"cases"`
}

func loadContract(t *testing.T) contractFile {
	t.Helper()
	raw, err := os.ReadFile("../../testdata/media_quality_contract.json")
	if err != nil {
		t.Fatal(err)
	}
	var c contractFile
	if err := json.Unmarshal(raw, &c); err != nil {
		t.Fatal(err)
	}
	if len(c.Cases) == 0 {
		t.Fatal("contract has no cases")
	}
	return c
}

// decodeLikeHandler is callTelemetry's own decode: json.NewDecoder(r.Body).Decode.
func decodeLikeHandler(body []byte) (callTelemetryReq, error) {
	var req callTelemetryReq
	err := json.NewDecoder(bytes.NewReader(body)).Decode(&req)
	return req, err
}

func obsAsMap(o mediaQualityObs) map[string]float64 {
	m := map[string]float64{}
	put := func(k string, v *float64) {
		if v != nil {
			m[k] = *v
		}
	}
	put("avSyncSeconds", o.AVSyncSeconds)
	put("audioJitterBufferSeconds", o.AudioJitterBufferSeconds)
	put("videoJitterBufferSeconds", o.VideoJitterBufferSeconds)
	put("rttSeconds", o.RTTSeconds)
	put("audioLossRatio", o.AudioLossRatio)
	put("videoLossRatio", o.VideoLossRatio)
	return m
}

func TestMediaQualityContract_Cases(t *testing.T) {
	c := loadContract(t)
	for _, tc := range c.Cases {
		t.Run(tc.Name, func(t *testing.T) {
			body := []byte(tc.Raw)
			if tc.Raw == "" {
				body = tc.Body
			}
			req, decodeErr := decodeLikeHandler(body)
			var obs mediaQualityObs
			ok := false
			if decodeErr == nil {
				obs, ok = mediaQualityObservations(&req)
			}
			// A body that does not decode is a 400, the same outcome as a
			// sample that decodes but fails validation.
			if ok != tc.Valid {
				t.Fatalf("accepted = %v, contract says %v (decode err: %v)", ok, tc.Valid, decodeErr)
			}
			if !tc.Valid {
				return
			}
			got := obsAsMap(obs)
			if len(got) != len(tc.Observations) {
				t.Fatalf("observations = %v, want %v", got, tc.Observations)
			}
			for k, want := range tc.Observations {
				g, present := got[k]
				if !present || math.Abs(g-want) > 1e-9 {
					t.Errorf("%s = %v (present=%v), want %v", k, g, present, want)
				}
			}
		})
	}
}

func TestMediaQualityContract_Limits(t *testing.T) {
	c := loadContract(t)
	want := map[string]float64{
		"avSyncAbsMs":    maxAVSyncAbsMs,
		"jitterBufferMs": maxJitterBufferMs,
		"rttMs":          maxMediaRTTMs,
		"lossPct":        maxLossPct,
	}
	for k, v := range want {
		if c.Limits[k] != v {
			t.Errorf("limit %s = %v in code, %v in the contract", k, v, c.Limits[k])
		}
	}
}

// Metric names, label NAMES and bucket boundaries as actually registered.
func TestMediaQualityContract_RegisteredMetrics(t *testing.T) {
	c := loadContract(t)
	families, err := prometheus.DefaultGatherer.Gather()
	if err != nil {
		t.Fatal(err)
	}
	byName := map[string]*dto.MetricFamily{}
	for _, f := range families {
		byName[f.GetName()] = f
	}
	for _, m := range c.Metrics {
		f := byName[m.Name]
		if f == nil {
			t.Errorf("%s is not registered (or has no pre-created series)", m.Name)
			continue
		}
		if f.GetType() != dto.MetricType_HISTOGRAM {
			t.Errorf("%s is %v, want a histogram", m.Name, f.GetType())
		}
		for _, series := range f.GetMetric() {
			var names []string
			for _, l := range series.GetLabel() {
				names = append(names, l.GetName())
			}
			sort.Strings(names)
			want := append([]string(nil), m.Labels...)
			sort.Strings(want)
			if len(names) != len(want) {
				t.Fatalf("%s labels = %v, want %v", m.Name, names, want)
			}
			for i := range names {
				if names[i] != want[i] {
					t.Fatalf("%s labels = %v, want %v", m.Name, names, want)
				}
			}
			var bounds []float64
			for _, b := range series.GetHistogram().GetBucket() {
				if !math.IsInf(b.GetUpperBound(), 1) {
					bounds = append(bounds, b.GetUpperBound())
				}
			}
			if len(bounds) != len(m.Buckets) {
				t.Fatalf("%s buckets = %v, want %v", m.Name, bounds, m.Buckets)
			}
			for i := range bounds {
				if math.Abs(bounds[i]-m.Buckets[i]) > 1e-12 {
					t.Fatalf("%s buckets = %v, want %v", m.Name, bounds, m.Buckets)
				}
			}
		}
	}
}

// Cardinality: however many differently-shaped samples arrive, the label VALUES
// stay inside the contract's fixed sets — no per-call, per-user or per-org series.
func TestMediaQualityContract_LabelCardinalityIsBounded(t *testing.T) {
	c := loadContract(t)
	for i := 0; i < 500; i++ {
		x := float64(i % 97)
		req := callTelemetryReq{AVSyncMs: &x, AudioJitterBufferMs: &x, VideoJitterBufferMs: &x, RTTMs: &x, AudioLossPct: &x, VideoLossPct: &x}
		if obs, ok := mediaQualityObservations(&req); ok {
			obs.record([]string{"direct", "group", "unknown"}[i%3])
		}
	}
	allowed := func(label, v string) bool {
		for _, a := range c.LabelValues[label] {
			if a == v {
				return true
			}
		}
		return false
	}
	families, _ := prometheus.DefaultGatherer.Gather()
	wantNames := map[string]bool{}
	for _, m := range c.Metrics {
		wantNames[m.Name] = true
	}
	for _, f := range families {
		if !wantNames[f.GetName()] {
			continue
		}
		// 3 call types x (1 or 2 media values) is the ceiling; a leak would exceed it.
		if n := len(f.GetMetric()); n > 6 {
			t.Errorf("%s has %d series, want <= 6", f.GetName(), n)
		}
		for _, series := range f.GetMetric() {
			for _, l := range series.GetLabel() {
				if !allowed(l.GetName(), l.GetValue()) {
					t.Errorf("%s: label %s=%q is outside the contract's value set", f.GetName(), l.GetName(), l.GetValue())
				}
			}
		}
	}
}

// Recording is what the histograms see: SECONDS and a 0-1 RATIO, never ms/percent.
func TestMediaQualityRecordedUnitsAreSecondsAndRatios(t *testing.T) {
	f := func(v float64) *float64 { return &v }
	req := callTelemetryReq{AVSyncMs: f(-60), RTTMs: f(40), AudioLossPct: f(2)}
	obs, ok := mediaQualityObservations(&req)
	if !ok {
		t.Fatal("rejected")
	}
	var m dto.Metric
	h := metrics.CallAVSyncOffsetSeconds.WithLabelValues("direct")
	before := func() float64 {
		_ = h.(prometheus.Metric).Write(&m)
		return m.GetHistogram().GetSampleSum()
	}
	sumBefore := before()
	obs.record("direct")
	if got := before() - sumBefore; math.Abs(got-0.06) > 1e-9 {
		t.Fatalf("av sync recorded %v, want 0.06 seconds (magnitude of -60 ms)", got)
	}
}
