package metrics

import "github.com/prometheus/client_golang/prometheus"

const (
	ReconnectReasonPresenceRestored = "presence_restored"

	EndReasonHostEnded      = "host_ended"
	EndReasonHostLeft       = "host_left"
	EndReasonDeclined       = "declined"
	EndReasonScheduledEnd   = "scheduled_end"
	EndReasonOneToOneGone   = "one_to_one_gone"
	EndReasonAbandoned      = "abandoned"
	EndReasonEmpty          = "empty"
	EndReasonRoomFinished   = "room_finished"
	EndReasonRingUnanswered = "ring_unanswered"

	CleanupEnded     = "ended"
	CleanupDeferred  = "deferred"
	CleanupError     = "error"
	CleanupClosed    = "closed"
	CleanupMarked    = "marked"
	CleanupConfirmed = "confirmed"
	CleanupSFUError  = "sfu_error"
)

var (
	AllEndReasons = []string{
		EndReasonHostEnded, EndReasonHostLeft, EndReasonDeclined, EndReasonScheduledEnd,
		EndReasonOneToOneGone, EndReasonAbandoned, EndReasonEmpty, EndReasonRoomFinished,
		EndReasonRingUnanswered,
	}

	UnexpectedEndReasons = []string{
		EndReasonOneToOneGone, EndReasonAbandoned, EndReasonEmpty, EndReasonRoomFinished,
	}

	CleanupSeries = [][2]string{
		{"overdue", CleanupEnded}, {"overdue", CleanupError},
		{"hostless", CleanupEnded}, {"hostless", CleanupError},
		{"abandoned", CleanupEnded}, {"abandoned", CleanupError},
		{"empty", CleanupEnded}, {"empty", CleanupError},
		{"room_finished", CleanupEnded}, {"room_finished", CleanupDeferred}, {"room_finished", CleanupError},
		{"reconcile", CleanupClosed}, {"reconcile", CleanupMarked}, {"reconcile", CleanupConfirmed},
		{"reconcile", CleanupSFUError}, {"reconcile", CleanupError},
	}

	FailureRules = []string{
		"overdue", "hostless", "abandoned", "empty", "room_finished", "reconcile",
		"participant_joined", "participant_left",
	}

	MeetingTerminatedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meetings_terminated_total",
		Help: "Calls moved to ENDED, by call type and the lifecycle rule that ended them.",
	}, []string{"call_type", "reason"})

	MeetingTerminatedUnexpectedlyTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meetings_terminated_unexpectedly_total",
		Help: "Calls ended by an automatic rule rather than an explicit host action or their scheduled end.",
	}, []string{"call_type", "reason"})

	MeetingReconnectionsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_reconnections_total",
		Help: "Participants whose roster presence was restored after the SFU confirmed a new connection.",
	}, []string{"call_type", "reason"})

	MeetingHeartbeatTimeoutsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_heartbeat_timeouts_total",
		Help: "Unannounced participant departures reported by the SFU after its keepalive expired.",
	}, []string{"call_type"})

	ActiveMeetings = prometheus.NewGauge(prometheus.GaugeOpts{
		Name: "messaging_active_meetings",
		Help: "Calls currently LIVE, sampled by the sweeper.",
	})

	MeetingCleanupOperationsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_cleanup_operations_total",
		Help: "Decisions made by the call cleanup rules, by rule and outcome.",
	}, []string{"rule", "outcome"})

	MeetingLifecycleTransitionFailuresTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_meeting_lifecycle_transition_failures_total",
		Help: "Call lifecycle transitions that failed with an error, by rule.",
	}, []string{"rule"})
)

func init() {
	prometheus.MustRegister(
		MeetingTerminatedTotal,
		MeetingTerminatedUnexpectedlyTotal,
		MeetingReconnectionsTotal,
		MeetingHeartbeatTimeoutsTotal,
		ActiveMeetings,
		MeetingCleanupOperationsTotal,
		MeetingLifecycleTransitionFailuresTotal,
	)

	callTypes := []string{CallTypeDirect, CallTypeGroup, CallTypeUnknown}
	for _, callType := range callTypes {
		MeetingHeartbeatTimeoutsTotal.WithLabelValues(callType)
		MeetingReconnectionsTotal.WithLabelValues(callType, ReconnectReasonPresenceRestored)
		for _, reason := range AllEndReasons {
			MeetingTerminatedTotal.WithLabelValues(callType, reason)
		}
		for _, reason := range UnexpectedEndReasons {
			MeetingTerminatedUnexpectedlyTotal.WithLabelValues(callType, reason)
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
