package api

// The client-reported "reconnected" telemetry event, through the real router
// — see meeting_series_http_db_test.go's header for how to run this
// (MESSAGING_API_TEST_DATABASE_URL, same non-superuser requirement) and for
// why this package's own httpFixture is reused rather than a new harness.
//
// What this locks in: CallReconnectTotal now carries a bounded `reason`
// label (metrics.ReconnectReason*) instead of just `call_type`, because the
// client's scheduled token-refresh reconnect (useCallRoom.ts's
// scheduleRefresh) does a real Room.disconnect()+connect() that LiveKit does
// NOT surface as a "Reconnected" room event — that event is specific to the
// SDK's own auto-recovery from a transient disruption. Without a distinct
// reason, the single most frequent reconnect a long call sees was invisible
// on this counter. A request with no `reason` at all must still record
// exactly what it always did ("media"), so an older client is unaffected.

import (
	"testing"

	"github.com/google/uuid"
	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/testutil"
	dto "github.com/prometheus/client_model/go"

	"github.com/task-board/messaging-svc/internal/metrics"
)

// newCall seeds a minimal LIVE call+roster, mirroring internal/store's
// seedLiveCall shape closely enough for callTelemetry's own needs (it only
// reads the call's kind and confirms the caller is on the roster).
func (f *httpFixture) newCall(org, host, guest string) string {
	f.t.Helper()
	callID := uuid.NewString()
	f.exec(`
		INSERT INTO calls (id, org_id, kind, title, created_by, started_at, status)
		VALUES ($1, $2, 'MEETING', 'telemetry test', $3, now() - interval '1 hour', 'LIVE')`,
		callID, org, host)
	for _, p := range []struct{ user, role string }{{host, "HOST"}, {guest, "PARTICIPANT"}} {
		f.exec(`
			INSERT INTO call_participants (call_id, user_id, org_id, role, joined_at)
			VALUES ($1, $2, $3, $4, now() - interval '1 hour')`,
			callID, p.user, org, p.role)
	}
	return callID
}

func TestCallTelemetryReconnectedDefaultsToMediaReason(t *testing.T) {
	f := newHTTPFixture(t)
	callID := f.newCall(f.org, f.host, f.ada)
	before := testutil.ToFloat64(metrics.CallReconnectTotal.WithLabelValues(metrics.CallTypeGroup, metrics.ReconnectReasonMedia))

	code, body := f.as(f.ada, f.org)("POST", "/api/v1/calls/"+callID+"/telemetry", map[string]any{"event": "reconnected"})

	if code != 204 {
		t.Fatalf("status = %d, want 204 (body: %s)", code, body)
	}
	if got := testutil.ToFloat64(metrics.CallReconnectTotal.WithLabelValues(metrics.CallTypeGroup, metrics.ReconnectReasonMedia)); got != before+1 {
		t.Errorf("messaging_call_reconnect_total{reason=media} = %v, want %v (a reason-less request must default to media)", got, before+1)
	}
}

func TestCallTelemetryReconnectedTokenRefreshReason(t *testing.T) {
	f := newHTTPFixture(t)
	callID := f.newCall(f.org, f.host, f.ada)
	beforeRefresh := testutil.ToFloat64(metrics.CallReconnectTotal.WithLabelValues(metrics.CallTypeGroup, metrics.ReconnectReasonTokenRefresh))
	beforeMedia := testutil.ToFloat64(metrics.CallReconnectTotal.WithLabelValues(metrics.CallTypeGroup, metrics.ReconnectReasonMedia))

	code, body := f.as(f.ada, f.org)("POST", "/api/v1/calls/"+callID+"/telemetry",
		map[string]any{"event": "reconnected", "reason": "token_refresh"})

	if code != 204 {
		t.Fatalf("status = %d, want 204 (body: %s)", code, body)
	}
	if got := testutil.ToFloat64(metrics.CallReconnectTotal.WithLabelValues(metrics.CallTypeGroup, metrics.ReconnectReasonTokenRefresh)); got != beforeRefresh+1 {
		t.Errorf("messaging_call_reconnect_total{reason=token_refresh} = %v, want %v", got, beforeRefresh+1)
	}
	if got := testutil.ToFloat64(metrics.CallReconnectTotal.WithLabelValues(metrics.CallTypeGroup, metrics.ReconnectReasonMedia)); got != beforeMedia {
		t.Errorf("messaging_call_reconnect_total{reason=media} = %v, want %v unchanged (a token_refresh report must not also count as media)", got, beforeMedia)
	}
}

func TestCallTelemetryReconnectedRejectsUnknownReason(t *testing.T) {
	f := newHTTPFixture(t)
	callID := f.newCall(f.org, f.host, f.ada)

	code, body := f.as(f.ada, f.org)("POST", "/api/v1/calls/"+callID+"/telemetry",
		map[string]any{"event": "reconnected", "reason": "bogus"})

	if code != 400 {
		t.Fatalf("status = %d, want 400 for an unbounded reason (body: %s)", code, body)
	}
}

// A caller not on the call's roster must not be able to write telemetry for
// it — same authorization bar as every other call route (GetCall's RLS scope).
func TestCallTelemetryReconnectedRequiresRosterMembership(t *testing.T) {
	f := newHTTPFixture(t)
	callID := f.newCall(f.org, f.host, f.ada)

	code, _ := f.as(f.stranger, f.other)("POST", "/api/v1/calls/"+callID+"/telemetry", map[string]any{"event": "reconnected"})

	if code == 204 {
		t.Fatalf("status = %d, a non-roster caller from another org must not be able to record telemetry for this call", code)
	}
}

// ── media_quality ────────────────────────────────────────────────────────────
// What a RECEIVING client measures (A/V sync, jitter buffer, RTT, loss). Same
// authorization bar as every other telemetry event — an organisation's call is
// invisible to another organisation (RLS via GetCall) — and an invalid sample
// records nothing at all. The wire/units/metric-shape contract is in
// calls_media_quality_test.go; this is the part that needs the real router.

func histSamples(t *testing.T, o prometheus.Observer) uint64 {
	t.Helper()
	var m dto.Metric
	if err := o.(prometheus.Metric).Write(&m); err != nil {
		t.Fatal(err)
	}
	return m.GetHistogram().GetSampleCount()
}

func TestCallTelemetryMediaQualityRecordsForARosterMember(t *testing.T) {
	f := newHTTPFixture(t)
	callID := f.newCall(f.org, f.host, f.ada)
	syncBefore := histSamples(t, metrics.CallAVSyncOffsetSeconds.WithLabelValues(metrics.CallTypeGroup))
	lossBefore := histSamples(t, metrics.CallMediaLossRatio.WithLabelValues(metrics.CallTypeGroup, "audio"))

	code, body := f.as(f.ada, f.org)("POST", "/api/v1/calls/"+callID+"/telemetry",
		map[string]any{"event": "media_quality", "avSyncMs": -35.5, "audioLossPct": 0.4, "timestamp": 12345})

	if code != 204 {
		t.Fatalf("status = %d, want 204 (body: %s)", code, body)
	}
	if got := histSamples(t, metrics.CallAVSyncOffsetSeconds.WithLabelValues(metrics.CallTypeGroup)); got != syncBefore+1 {
		t.Errorf("av sync samples = %d, want %d", got, syncBefore+1)
	}
	if got := histSamples(t, metrics.CallMediaLossRatio.WithLabelValues(metrics.CallTypeGroup, "audio")); got != lossBefore+1 {
		t.Errorf("audio loss samples = %d, want %d", got, lossBefore+1)
	}
}

// Tenant isolation: another organisation's user cannot write telemetry for this
// call, and nothing is recorded as a side effect of the attempt.
func TestCallTelemetryMediaQualityIsTenantIsolated(t *testing.T) {
	f := newHTTPFixture(t)
	callID := f.newCall(f.org, f.host, f.ada)
	before := histSamples(t, metrics.CallAVSyncOffsetSeconds.WithLabelValues(metrics.CallTypeGroup))

	code, _ := f.as(f.stranger, f.other)("POST", "/api/v1/calls/"+callID+"/telemetry",
		map[string]any{"event": "media_quality", "avSyncMs": 10})

	if code == 204 {
		t.Fatalf("status = %d, a caller from another organisation must not record telemetry for this call", code)
	}
	if got := histSamples(t, metrics.CallAVSyncOffsetSeconds.WithLabelValues(metrics.CallTypeGroup)); got != before {
		t.Errorf("av sync samples changed (%d -> %d) on a refused request", before, got)
	}
}

func TestCallTelemetryMediaQualityRejectsInvalidSamplesWithoutRecording(t *testing.T) {
	f := newHTTPFixture(t)
	callID := f.newCall(f.org, f.host, f.ada)
	before := histSamples(t, metrics.CallAVSyncOffsetSeconds.WithLabelValues(metrics.CallTypeGroup))

	for name, sample := range map[string]map[string]any{
		"empty":          {"event": "media_quality"},
		"out of range":   {"event": "media_quality", "avSyncMs": 99999},
		"half valid":     {"event": "media_quality", "avSyncMs": 10, "audioLossPct": 250},
		"wrong type":     {"event": "media_quality", "avSyncMs": "10"},
		"percent as 150": {"event": "media_quality", "videoLossPct": 150},
	} {
		code, _ := f.as(f.ada, f.org)("POST", "/api/v1/calls/"+callID+"/telemetry", sample)
		if code != 400 {
			t.Errorf("%s: status = %d, want 400", name, code)
		}
	}
	if got := histSamples(t, metrics.CallAVSyncOffsetSeconds.WithLabelValues(metrics.CallTypeGroup)); got != before {
		t.Errorf("a rejected sample recorded something (%d -> %d)", before, got)
	}
}
