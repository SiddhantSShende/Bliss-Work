// Call-level observability.
//
// ── Why these exist ──────────────────────────────────────────────────────────
// Every signal this service had before this file was infrastructure-shaped:
// is LiveKit's HTTP listener up, is Prometheus scraping it, is the container
// healthy. None of that says whether a person trying to join a call actually
// could. A healthy SFU serving a 40% call-failure rate looks identical to a
// healthy SFU serving zero calls on every dashboard that stops at "is it up".
//
// ── Where each signal comes from, and why THAT source and not another ───────
//
//   - CallAttemptTotal / CallFailedTotal are recorded here, in the token
//     endpoint (calls.go's callToken), because that is the one place a join
//     either becomes possible (a token is minted) or definitively cannot (an
//     authorization or LiveKit error). The waiting room is NOT an attempt —
//     see callToken — a lobby is polled every 30s and counting each poll
//     would make "attempts" mostly measure how long people wait, not how
//     often they try to connect.
//
//   - CallConnectedTotal is recorded in store/calls_lifecycle.go's
//     MarkJoinedFromSFU, from LiveKit's own participant_joined webhook — NOT
//     from callToken returning 200. A minted token proves authorization, not
//     that the browser ever reached the SFU across the open internet; TURN
//     failures and dead networks happen strictly after that point. Counting
//     API success as call success would hide exactly the failures this
//     metric exists to catch.
//
//   - CallDroppedTotal is recorded in MarkLeftFromSFU, and ONLY when the SFU
//     is the FIRST party to report the departure (its own `recorded` return
//     value) — LeaveCall and EndCall both close call_participants.left_at
//     synchronously on an explicit request, before the client ever
//     disconnects from LiveKit, so an intentional hangup's webhook always
//     arrives second and is correctly not double-counted. Only a departure
//     nobody announced reaches this counter.
//
//   - CallReconnectTotal and CallSetupDurationSeconds are the first two facts only
//     the CLIENT can observe: a short ICE/media reconnect is usually
//     transparent to the SFU (same participant session throughout, no new
//     webhook), and the token-issued and SFU-confirmed timestamps can land on
//     different service replicas with no shared clock between them, so
//     reconstructing setup latency server-side would mean adding a new
//     unbounded per-call timer store — exactly what CODING_PRACTICES.md and
//     this task's own instructions say not to do. Both are reported by the
//     client via POST /calls/{id}/telemetry (see calls.go's callTelemetry)
//     and are deliberately the ONLY two things that endpoint accepts: it
//     cannot report "connected" or "dropped", because a compromised or
//     merely buggy client cannot be trusted to grade its own connection —
//     that stays server-derived, from the SFU webhook, above.
package metrics

import "github.com/prometheus/client_golang/prometheus"

const (
	// CallTypeDirect / CallTypeGroup mirror store.CallDirect / (store.CallChannel,
	// store.CallMeeting) — duplicated as plain strings rather than imported,
	// because store imports this package (to record CallConnectedTotal /
	// CallDroppedTotal) and this package must stay a leaf everyone can import
	// without a cycle, the same reasoning metrics.go documents for why HTTP
	// metrics and outbox metrics live in separate files.
	CallTypeDirect = "direct"
	CallTypeGroup  = "group"
	// CallTypeUnknown covers the rare case where a call attempt fails before
	// its kind could even be resolved (e.g. AuthorizeCallAccess itself erroring
	// out on a malformed or already-deleted call id).
	CallTypeUnknown = "unknown"

	// FailReasonPermissionDenied: the caller is not entitled to this call
	// (blocked, wrong org, not on the roster) — store.ErrForbidden.
	FailReasonPermissionDenied = "permission_denied"
	// FailReasonCallUnavailable: the call exists but is not in a joinable
	// state right now — store.ErrCallEnded / store.ErrCallNotStarted.
	FailReasonCallUnavailable = "call_unavailable"
	// FailReasonLiveKitConnection: this deployment could not mint a token at
	// all — livekit.ErrNotConfigured or Mint() itself erroring.
	FailReasonLiveKitConnection = "livekit_connection_failure"
	// FailReasonServerError: anything else — an unclassified/unexpected error,
	// almost always a database or programming fault.
	FailReasonServerError = "server_error"

	// ReconnectReasonMedia: LiveKit's own Room "Reconnected" event — a
	// transient ICE/signal disruption the SDK recovered from on its own.
	ReconnectReasonMedia = "media"
	// ReconnectReasonTokenRefresh: the client's own scheduled token refresh
	// (useCallRoom.ts's scheduleRefresh, ~80% into the ~15-minute room
	// token's life) — a deliberate Room.disconnect()+connect() the SDK does
	// NOT surface as a "Reconnected" event (that event is specific to its
	// own auto-recovery, not an app-initiated reconnect), so it would
	// otherwise never reach this counter at all. See the doc on
	// CallReconnectTotal below.
	ReconnectReasonTokenRefresh = "token_refresh"
	// ReconnectReasonPresenceRestored: the SFU confirmed a NEW connection for a
	// participant whose roster row had been closed, and the server re-opened it
	// (store.MarkJoinedFromSFUAt). Server-observed, unlike the two above — this
	// is the reconnect that used to be invisible AND fatal: a host whose token
	// refresh closed their own row looked gone to the hostless sweep.
	ReconnectReasonPresenceRestored = "presence_restored"

	// End reasons — the bounded taxonomy for MeetingTerminatedTotal. Each is one
	// rule in the lifecycle contract (docs/architecture/meeting-lifecycle.md).
	EndReasonHostEnded      = "host_ended"      // explicit End
	EndReasonHostLeft       = "host_left"       // explicit Leave by the host
	EndReasonDeclined       = "declined"        // the only ring was declined
	EndReasonScheduledEnd   = "scheduled_end"   // ends_at reached (max duration)
	EndReasonOneToOneGone   = "one_to_one_gone" // 1:1, the other side did not return
	EndReasonAbandoned      = "abandoned"       // nobody connected for the abandonment window
	EndReasonEmpty          = "empty"           // nobody connected for the reconnect grace
	EndReasonRoomFinished   = "room_finished"   // SFU room closed and roster agrees it is empty
	EndReasonRingUnanswered = "ring_unanswered" // the only ring timed out

	// Cleanup outcomes — MeetingCleanupOperationsTotal.
	CleanupEnded    = "ended"
	CleanupDeferred = "deferred"
	CleanupError    = "error"
	// Reconciliation outcomes (rule="reconcile"): see store/calls_reconcile.go.
	CleanupClosed    = "closed"    // a phantom roster row was closed
	CleanupMarked    = "marked"    // an absence was recorded for the first time
	CleanupConfirmed = "confirmed" // a pending absence was cleared: the SFU still has them
	CleanupSFUError  = "sfu_error" // the SFU could not be asked, so nothing was done
)

// ── The label sets of the meeting-lifecycle metrics ──────────────────────────
// Every label value is one of these bounded constants — never an id, a user, a
// call or an error string — so no series count can grow with traffic. They are
// exported so the Rust implementation's identical lists can be checked against
// them (scripts/check-meeting-lifecycle-contract.py) and so every series is
// registered at zero at start: a rate() over a series that does not exist yet
// is empty, and an alert on an empty result never fires.

// AllEndReasons is every value of the `reason` label on MeetingTerminatedTotal.
var AllEndReasons = []string{
	EndReasonHostEnded, EndReasonHostLeft, EndReasonDeclined, EndReasonScheduledEnd,
	EndReasonOneToOneGone, EndReasonAbandoned, EndReasonEmpty, EndReasonRoomFinished,
	EndReasonRingUnanswered,
}

// UnexpectedEndReasons are the reasons nobody asked for: a rule fired, rather
// than a host acting or the schedule running out. Only these are counted on
// MeetingTerminatedUnexpectedlyTotal.
var UnexpectedEndReasons = []string{
	EndReasonOneToOneGone, EndReasonAbandoned, EndReasonEmpty, EndReasonRoomFinished,
}

// CleanupSeries are the (rule, outcome) pairs MeetingCleanupOperationsTotal can carry.
var CleanupSeries = [][2]string{
	{"overdue", CleanupEnded}, {"overdue", CleanupError},
	{"hostless", CleanupEnded}, {"hostless", CleanupError},
	{"abandoned", CleanupEnded}, {"abandoned", CleanupError},
	{"empty", CleanupEnded}, {"empty", CleanupError},
	{"room_finished", CleanupEnded}, {"room_finished", CleanupDeferred}, {"room_finished", CleanupError},
	{"reconcile", CleanupClosed}, {"reconcile", CleanupMarked}, {"reconcile", CleanupConfirmed},
	{"reconcile", CleanupSFUError}, {"reconcile", CleanupError},
}

// FailureRules are the values of the `rule` label on MeetingLifecycleTransitionFailuresTotal.
var FailureRules = []string{
	"overdue", "hostless", "abandoned", "empty", "room_finished", "reconcile",
	"participant_joined", "participant_left",
}

// CallTypeFor maps a store call kind (store.CallDirect / CallChannel /
// CallMeeting) to the bounded label used on every call metric. Group covers
// both CHANNEL and MEETING: the failure/success question this label exists to
// answer ("was this a 1:1 or a room with more than two people") does not
// distinguish the two further, and a third value here would only fragment an
// already-small sample without changing what anyone would do about it.
func CallTypeFor(kind string) string {
	if kind == "DIRECT" {
		return CallTypeDirect
	}
	return CallTypeGroup
}

var (
	// CallAttemptTotal counts call joins that reached signaling initiation: a
	// LiveKit token was either successfully minted or definitively refused.
	// Compare its rate against CallConnectedTotal for the success rate, and
	// against CallFailedTotal broken out by reason for where attempts go to
	// die.
	CallAttemptTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_call_attempt_total",
		Help: "Call join attempts that reached signaling initiation (a LiveKit token was minted or definitively refused). Excludes waiting-room polling.",
	}, []string{"call_type"})

	// CallConnectedTotal counts calls the SFU itself confirmed a participant
	// joined. See the package doc comment for why this, and not a 200 from
	// callToken, is what "connected" means here.
	CallConnectedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_call_connected_total",
		Help: "Calls where LiveKit's participant_joined webhook confirmed an actual SFU connection, not merely that a token was issued.",
	}, []string{"call_type"})

	// CallFailedTotal counts attempts that terminated before a successful
	// connection, by a small, bounded reason taxonomy (see the FailReason*
	// constants). Every increment here is paired with one on
	// CallAttemptTotal, so (attempt - connected - failed) is never negative
	// and the gap between attempts and (connected + failed) is exactly the
	// set of tokens issued to a client that then never reached the SFU at
	// all — a real, currently-uninstrumented failure mode (see docs).
	CallFailedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_call_failed_total",
		Help: "Call attempts that terminated before a successful connection, labeled by a bounded failure reason.",
	}, []string{"call_type", "reason"})

	// CallDroppedTotal counts previously-connected calls the SFU reported as
	// unexpectedly disconnected — a participant_left that no prior
	// LeaveCall/EndCall request already explained. A user pressing "Leave" is
	// never counted here.
	CallDroppedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_call_dropped_total",
		Help: "Previously-connected calls the SFU reported as unexpectedly disconnected, excluding explicit leave/end requests.",
	}, []string{"call_type"})

	// CallReconnectTotal counts client-reported successful reconnects, by a
	// bounded reason (see the ReconnectReason* constants): "media" is
	// LiveKit's own Room "Reconnected" event after a transient ICE/signal
	// disruption; "token_refresh" is the client's own scheduled
	// disconnect()+connect() cycle to hand LiveKit a fresh room token before
	// the ~15-minute one expires — a DELIBERATE reconnect the SDK does not
	// emit "Reconnected" for, so without this label it was invisible here
	// even though it is the single most frequent reconnect a long call sees.
	// Self-reported — see the package doc comment.
	CallReconnectTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_call_reconnect_total",
		Help: "Client-reported successful reconnects, labeled by a bounded reason (media disruption vs. scheduled token refresh).",
	}, []string{"call_type", "reason"})

	// CallSetupDurationSeconds is the client-measured time from requesting a
	// LiveKit token to the Room reporting Connected. Client-reported — see
	// the package doc comment for why this cannot be reconstructed
	// server-side without a new per-call timer store.
	CallSetupDurationSeconds = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "messaging_call_setup_duration_seconds",
		Help:    "Client-measured time from requesting a LiveKit token to the LiveKit Room reporting Connected.",
		Buckets: []float64{0.5, 1, 2, 3, 5, 10, 20, 30},
	}, []string{"call_type"})

	// The four below are what this client RECEIVED, sampled every ~15 s from
	// WebRTC stats and reported via POST /calls/{id}/telemetry
	// ("media_quality"). Self-reported and observational only — like the two
	// above they time/measure things only the client can see, and none of them
	// can mark a call connected or dropped. Seconds and ratios, per Prometheus
	// convention; the client sends ms and percent and callTelemetry converts.
	//
	// CallAVSyncOffsetSeconds is |audio playout time - video playout time| taken
	// from RTCP-mapped RTP timestamps (RTCRtpReceiver estimatedPlayoutTimestamp),
	// NOT from UI paint times. Target: p95 within 0.04s.
	CallAVSyncOffsetSeconds = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "messaging_call_av_sync_offset_seconds",
		Help:    "Absolute audio/video playout offset measured by a receiving client from RTCP-mapped media timestamps.",
		Buckets: []float64{0.01, 0.02, 0.04, 0.08, 0.12, 0.2, 0.4, 1, 5},
	}, []string{"call_type"})

	// CallJitterBufferSeconds is the receiver's average jitter-buffer delay
	// (jitterBufferDelay / jitterBufferEmittedCount): latency the receiver adds
	// on purpose to absorb jitter. media is "audio" or "video".
	CallJitterBufferSeconds = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "messaging_call_jitter_buffer_seconds",
		Help:    "Receiver-side average jitter-buffer delay, by media kind.",
		Buckets: []float64{0.02, 0.05, 0.1, 0.2, 0.3, 0.5, 1, 2, 10},
	}, []string{"call_type", "media"})

	// CallMediaRTTSeconds is the ICE candidate pair's current round-trip time —
	// the NETWORK share of media latency, kept separate from application delay.
	CallMediaRTTSeconds = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "messaging_call_media_rtt_seconds",
		Help:    "Client-measured ICE round-trip time to the SFU.",
		Buckets: []float64{0.02, 0.05, 0.1, 0.2, 0.4, 0.8, 2, 30},
	}, []string{"call_type"})

	// CallMediaLossRatio is packets lost / expected over one sampling interval.
	CallMediaLossRatio = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "messaging_call_media_loss_ratio",
		Help:    "Receiver-observed packet loss over one sampling interval, by media kind.",
		Buckets: []float64{0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1},
	}, []string{"call_type", "media"})
)

// ── Meeting lifecycle ────────────────────────────────────────────────────────
// What ended a call, how often the system ended one nobody asked it to, and
// whether the machinery that decides that is itself healthy. These exist
// because "meetings end by themselves" was only visible through user reports.
var (
	// MeetingTerminatedTotal counts every call that moved to ENDED, by the rule
	// that ended it. Counted by the replica that actually performed the
	// transition (endCallTx reports exactly one), so it is not double-counted
	// across replicas.
	MeetingTerminatedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meetings_terminated_total",
		Help: "Calls moved to ENDED, by call type and the lifecycle rule that ended them.",
	}, []string{"call_type", "reason"})

	// MeetingTerminatedUnexpectedlyTotal is the subset of terminations that no
	// person asked for — a rule fired, rather than a host pressing End/Leave or
	// the schedule running out. Alert on its RATE against active meetings: a
	// healthy deployment ends these only for calls that really are empty.
	MeetingTerminatedUnexpectedlyTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meetings_terminated_unexpectedly_total",
		Help: "Calls ended by an automatic rule rather than an explicit host action or their scheduled end.",
	}, []string{"call_type", "reason"})

	// MeetingReconnectionsTotal counts server-confirmed returns of a participant
	// the roster had marked as gone. Complements CallReconnectTotal, which is
	// client-reported.
	MeetingReconnectionsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_reconnections_total",
		Help: "Participants whose roster presence was restored after the SFU confirmed a new connection.",
	}, []string{"call_type", "reason"})

	// MeetingHeartbeatTimeoutsTotal counts participants the SFU declared gone
	// because their client stopped answering — LiveKit's signal ping/pong is
	// this platform's heartbeat; there is no application-level one. Incremented
	// with CallDroppedTotal, under the name the lifecycle contract uses.
	MeetingHeartbeatTimeoutsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_heartbeat_timeouts_total",
		Help: "Unannounced participant departures reported by the SFU after its keepalive expired.",
	}, []string{"call_type"})

	// ActiveMeetings is the number of calls currently LIVE, sampled each sweep.
	ActiveMeetings = prometheus.NewGauge(prometheus.GaugeOpts{
		Name: "messaging_active_meetings",
		Help: "Calls currently LIVE, sampled by the sweeper.",
	})

	// MeetingCleanupOperationsTotal counts what each cleanup rule decided on a
	// pass: ended a call, deferred one (the SFU said empty but the roster did
	// not agree, or the grace had not passed), or failed.
	MeetingCleanupOperationsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_cleanup_operations_total",
		Help: "Decisions made by the call cleanup rules, by rule and outcome.",
	}, []string{"rule", "outcome"})

	// MeetingLifecycleTransitionFailuresTotal counts lifecycle transitions that
	// failed with an error (database, not a lost race). Any sustained rate here
	// means calls are not ending when they should.
	MeetingLifecycleTransitionFailuresTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_lifecycle_transition_failures_total",
		Help: "Call lifecycle transitions that failed with an error, by rule.",
	}, []string{"rule"})
)

func init() {
	prometheus.MustRegister(
		CallAttemptTotal, CallConnectedTotal, CallFailedTotal,
		CallDroppedTotal, CallReconnectTotal, CallSetupDurationSeconds,
		CallAVSyncOffsetSeconds, CallJitterBufferSeconds, CallMediaRTTSeconds, CallMediaLossRatio,
		MeetingTerminatedTotal, MeetingTerminatedUnexpectedlyTotal,
		MeetingReconnectionsTotal, MeetingHeartbeatTimeoutsTotal,
		ActiveMeetings, MeetingCleanupOperationsTotal,
		MeetingLifecycleTransitionFailuresTotal,
	)
	// Pre-create every known label combination so a panel reads a flat 0
	// instead of "no data" before first occurrence, and so an alert querying
	// e.g. messaging_call_failed_total{reason="turn_failure"} does not
	// silently never fire just because that reason hasn't happened yet on
	// this deployment — same reasoning ws-gateway's metrics.go documents.
	for _, ct := range []string{CallTypeDirect, CallTypeGroup, CallTypeUnknown} {
		CallAttemptTotal.WithLabelValues(ct)
		CallConnectedTotal.WithLabelValues(ct)
		CallDroppedTotal.WithLabelValues(ct)
		CallSetupDurationSeconds.WithLabelValues(ct)
		CallAVSyncOffsetSeconds.WithLabelValues(ct)
		CallMediaRTTSeconds.WithLabelValues(ct)
		for _, media := range []string{"audio", "video"} {
			CallJitterBufferSeconds.WithLabelValues(ct, media)
			CallMediaLossRatio.WithLabelValues(ct, media)
		}
		for _, reason := range []string{
			FailReasonPermissionDenied, FailReasonCallUnavailable,
			FailReasonLiveKitConnection, FailReasonServerError,
		} {
			CallFailedTotal.WithLabelValues(ct, reason)
		}
		for _, reason := range []string{ReconnectReasonMedia, ReconnectReasonTokenRefresh} {
			CallReconnectTotal.WithLabelValues(ct, reason)
		}

		// Meeting lifecycle: every bounded label combination, at zero.
		MeetingHeartbeatTimeoutsTotal.WithLabelValues(ct)
		MeetingReconnectionsTotal.WithLabelValues(ct, ReconnectReasonPresenceRestored)
		for _, reason := range AllEndReasons {
			MeetingTerminatedTotal.WithLabelValues(ct, reason)
		}
		for _, reason := range UnexpectedEndReasons {
			MeetingTerminatedUnexpectedlyTotal.WithLabelValues(ct, reason)
		}
	}
	for _, pair := range CleanupSeries {
		MeetingCleanupOperationsTotal.WithLabelValues(pair[0], pair[1])
	}
	for _, rule := range FailureRules {
		MeetingLifecycleTransitionFailuresTotal.WithLabelValues(rule)
	}
	ActiveMeetings.Set(0)
}
