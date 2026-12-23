package events

// Kafka topics (canonical contract).
const (
	TopicTask         = "task.events.v1"
	TopicNotification = "notification.events.v1"
	// TopicNotificationDLQ receives malformed (unparseable) messages so a poison
	// pill cannot block its partition. Mirrors the notification.events.v1 stream.
	TopicNotificationDLQ = "notification.events.v1.dlq"
	// TopicAuth is read for org.deleted only. Notifications carry task titles
	// and message previews, so an erased workspace has to take them with it.
	TopicAuth = "auth.events"
	// TopicMessaging is read for channel.member.joined and message-created
	// events, which notification-svc projects into persisted channel/DM alerts.
	//
	// This means the consumer group receives every chat message on the platform.
	// Irrelevant event types are discarded by a type check before database work.
	TopicMessaging = "messaging.events.v1"
	// TopicBilling is read for the low-credit notification kinds
	// billing-svc's outbox poller publishes (membership.grace_started,
	// membership.suspended, membership.low_balance). See BillingEvent.
	TopicBilling = "billing.events.v1"
)

// Event type discriminants.
const (
	TypeTaskAssigned          = "task.assigned"
	TypeTaskAcknowledged      = "task.acknowledged"
	TypeTaskCompleted         = "task.completed"
	TypeTaskIgnored           = "task.ignored"
	TypeTaskLeft              = "task.left"
	TypeTaskWithdrawn         = "task.withdrawn"
	TypeNotificationCreated   = "notification.created"
	TypeNotificationRead      = "notification.read"
	TypeOrgDeleted            = "org.deleted"
	// TypeUserAnonymised: the person deleted their account (auth-svc, one per membership).
	TypeUserAnonymised = "user.anonymised"
	// The Owner is told about their organization's scheduled deletion (auth-svc
	// app/org_delete_notices.py). Read-only here: these events never change
	// ownership or the deletion itself.
	TypeOrgDeleteRequested = "org.delete_requested"
	TypeOrgDeleteCancelled = "org.delete_cancelled"
	// A subscription notice for ONE recipient (auth-svc app/billing/notify.py).
	TypeBillingNotice = "billing.notice"
	TypeOrgDeleteExpiring  = "org.delete_expiring"
	TypeChannelMemberJoined   = "channel.member.joined"
	TypeChannelRenamed        = "channel.renamed"
	TypeMessageCreated        = "message.created"
	TypeChannelMessageCreated = "channel.message.created"
	TypeCallScheduled         = "call.scheduled"
	TypeCallRing              = "call.ring"
	TypeCallStarted           = "call.started"
	TypeCallEnded             = "call.ended"
	TypeCallParticipantAdded  = "call.participant_added"
	// TypeCallMissed is the one call.* event with a bell counterpart — see
	// KindCallMissed. TypeCallDeclined and TypeCallNoAnswer are deliberately
	// absent here: both are realtime-only (no notification row), so this
	// consumer has no reason to decode them.
	TypeCallMissed = "call.missed"
)

// Notification kinds.
const (
	KindTaskAssigned     = "TASK_ASSIGNED"
	KindTaskAcknowledged = "TASK_ACKNOWLEDGED"
	KindTaskCompleted    = "TASK_COMPLETED"
	KindTaskIgnored      = "TASK_IGNORED"
	KindTaskLeft         = "TASK_LEFT"
	KindTaskWithdrawn    = "TASK_WITHDRAWN"
	KindChannelAdded     = "CHANNEL_ADDED"
	KindChannelCreated   = "CHANNEL_CREATED"
	// KindChannelRenamed exists only on the PUSH path. It is deliberately never stored or sent to
	// clients as a notification row: the client's notification kind is a closed enum, so persisting a
	// kind older app builds do not know would break their notification list.
	KindChannelRenamed   = "CHANNEL_RENAMED"
	KindDMMessage        = "DM_MESSAGE"
	KindChannelMessage   = "CHANNEL_MESSAGE"
	KindMeetingScheduled = "MEETING_SCHEDULED"
	KindMeetingInvite    = "MEETING_INVITATION"
	KindMeetingUpdated   = "MEETING_UPDATED"
	KindMeetingStarted   = "MEETING_STARTED"
	KindMeetingCancelled = "MEETING_CANCELLED"
	// KindCallAdded is a person being rung into an ad-hoc call (a conference): a
	// call, not a meeting, so it is not a MEETING_* kind.
	KindCallAdded = "CALL_ADDED"
	// KindCallMissed is the one call.* notification with a bell counterpart —
	// see messaging-svc's events.TypeCallMissed doc comment for why: its
	// recipient may not have been looking at a screen when the ring expired.
	KindCallMissed = "CALL_MISSED"
	// KindMembershipGraceStarted / KindMembershipSuspended tell a recipient
	// (the affected member, and now also the org's admins — see billing.go's
	// doc comment) that a membership's billing lapsed or was suspended.
	KindMembershipGraceStarted = "MEMBERSHIP_GRACE_STARTED"
	KindMembershipSuspended    = "MEMBERSHIP_SUSPENDED"
	// KindMembershipLowBalance tells an org admin the org's credit balance is
	// below its configured threshold. Admin-only: there is no "affected
	// member" for an org-wide balance.
	KindMembershipLowBalance = "MEMBERSHIP_LOW_BALANCE"

	// Organization deletion notices, addressed to the Owner.
	KindOrgDeleteRequested = "ORG_DELETE_REQUESTED"
	KindOrgDeleteCancelled = "ORG_DELETE_CANCELLED"
	KindOrgDeleteExpiring  = "ORG_DELETE_EXPIRING"

	// KindSubscriptionNotice is every subscription notice for an owner/admin
	// (trial, renewal, payment, suspension, deletion warning...). ONE kind with
	// the specifics in the text, because the client's notification kind is a
	// closed enum: each extra kind is one more thing older app builds must know.
	KindSubscriptionNotice = "SUBSCRIPTION_NOTICE"
)

// Billing event kind discriminants (billing-svc's outbox payload `kind`
// field — a distinct field name from `type` used by every other producer
// here, because it predates this consumer; see billing-svc/app/renewal.py
// and app/ledger.py, which this consumer's shape must match exactly).
const (
	BillingKindGraceStarted = "membership.grace_started"
	BillingKindSuspended    = "membership.suspended"
	BillingKindLowBalance   = "membership.low_balance"
)

// BillingEvent is the shape consumed off billing.events.v1. All three kinds
// share this struct; fields irrelevant to a given kind are simply empty.
//
// Deliberately minimal (org_id, user_id, timestamps, numbers) — see
// billing-svc/app/renewal.py and app/ledger.py, which enqueue only these
// fields, no PII beyond the ids already in play.
//
// No `eventId` field: billing-svc's outbox payload doesn't carry one (see
// enqueue_outbox call sites), unlike every other producer's envelope here.
// This consumer's dedup therefore hashes the raw message bytes instead of an
// eventId — see billing.go's dedup comment.
type BillingEvent struct {
	Kind             string `json:"kind"`
	OrgID            string `json:"orgId"`
	UserID           string `json:"userId,omitempty"`
	PeriodStart      string `json:"periodStart,omitempty"`
	Balance          int64  `json:"balance,omitempty"`
	ThresholdCredits int64  `json:"thresholdCredits,omitempty"`
	OccurredAt       string `json:"occurredAt,omitempty"`
}

// TaskEvent is the shape consumed off task.events.v1. It is a superset that
// captures every field used by acknowledged/completed events; the discriminant
// is `type`.
type TaskEvent struct {
	Type             string `json:"type"`
	EventID          string `json:"eventId"`
	OrgID            string `json:"orgId"`
	OccurredAt       string `json:"occurredAt"`
	TaskID           string `json:"taskId"`
	AssigneeID       string `json:"assigneeId"`
	SenderID         string `json:"senderId"`
	StatusVersion    int    `json:"statusVersion"`
	AssigneeUsername string `json:"assigneeUsername"`
	SenderUsername   string `json:"senderUsername"`
	Title            string `json:"title"`
}

// ChannelMemberJoined is the shape consumed off messaging.events.v1.
//
// Only the added-by-someone-else case becomes a notification: ActorID is the
// user who performed the add, so `ActorID == UserID` is an open-channel
// self-join and is ignored. An EMPTY ActorID is a producer that predates the
// field and is ignored too — a notification that might be telling someone about
// their own click is worse than one that is missing, and the ambiguity resolves
// itself as soon as messaging-svc is deployed.
type ChannelMemberJoined struct {
	Type             string `json:"type"`
	EventID          string `json:"eventId"`
	OrgID            string `json:"orgId"`
	OccurredAt       string `json:"occurredAt"`
	ChannelID        string `json:"channelId"`
	ChannelName      string `json:"channelName"`
	UserID           string `json:"userId"`
	ActorID          string `json:"actorId"`
	ActorDisplayName string `json:"actorDisplayName"`
}

// ChannelRenamed is consumed off messaging.events.v1 (published by RenameChannel).
type ChannelRenamed struct {
	Type             string   `json:"type"`
	EventID          string   `json:"eventId"`
	OrgID            string   `json:"orgId"`
	ChannelID        string   `json:"channelId"`
	OldName          string   `json:"oldName"`
	NewName          string   `json:"newName"`
	ActorID          string   `json:"actorId"`
	ActorDisplayName string   `json:"actorDisplayName"`
	Members          []string `json:"members"`
}

type MessageCreated struct {
	Type              string `json:"type"`
	EventID           string `json:"eventId"`
	OrgID             string `json:"orgId"`
	ConversationID    string `json:"conversationId"`
	MessageID         string `json:"messageId"`
	SenderID          string `json:"senderId"`
	RecipientID       string `json:"recipientId"`
	Body              string `json:"body"`
	Kind              string `json:"kind,omitempty"`
	Origin            string `json:"origin,omitempty"`
	SenderDisplayName string `json:"senderDisplayName,omitempty"`
	SenderUsername    string `json:"senderUsername,omitempty"`
}

type ChannelMessageCreated struct {
	Type              string   `json:"type"`
	EventID           string   `json:"eventId"`
	OrgID             string   `json:"orgId"`
	ChannelID         string   `json:"channelId"`
	MessageID         string   `json:"messageId"`
	SenderID          string   `json:"senderId"`
	SenderUsername    string   `json:"senderUsername"`
	SenderDisplayName string   `json:"senderDisplayName,omitempty"`
	ChannelName       string   `json:"channelName,omitempty"`
	Body              string   `json:"body"`
	Kind              string   `json:"kind,omitempty"`
	Members           []string `json:"members"`
}

type CallLifecycle struct {
	Type        string `json:"type"`
	EventID     string `json:"eventId"`
	OrgID       string `json:"orgId"`
	OccurredAt  string `json:"occurredAt"`
	CallID      string `json:"callId"`
	Kind        string `json:"kind"`
	Title       string `json:"title"`
	ScheduledAt string `json:"scheduledAt"`
	ActorID     string `json:"actorId"`
	// ActorName is the actor's display name, set by messaging-svc on call.ring.
	ActorName string `json:"actorName"`
	// ParticipantCount is the call's roster size, set by messaging-svc on
	// call.ring. 0 means the producer did not say (an event from before it
	// existed), not an empty call.
	ParticipantCount int      `json:"participantCount"`
	Members          []string `json:"members"`
	// Status is the call's status when the event was emitted: LIVE on a start,
	// CANCELLED on the call.ended that withdraws a meeting that never happened
	// (as opposed to ENDED, a meeting that did).
	Status string `json:"status"`
	// Change is "updated" on a call.scheduled that re-announces an edited meeting.
	Change string `json:"change"`
}

// CallChangeUpdated is CallLifecycle.Change for an edited meeting (messaging-svc
// events.ChangeUpdated).
const CallChangeUpdated = "updated"

// Call statuses this service distinguishes (messaging-svc store.CallLive / CallCancelled).
const (
	CallStatusLive      = "LIVE"
	CallStatusCancelled = "CANCELLED"
)

// NotificationCreated is the event written to the outbox / produced to
// notification.events.v1. Field order/names match the canonical contract.
type NotificationCreated struct {
	Type           string  `json:"type"`
	EventID        string  `json:"eventId"`
	OrgID          string  `json:"orgId"`
	OccurredAt     string  `json:"occurredAt"`
	NotificationID string  `json:"notificationId"`
	RecipientID    string  `json:"recipientId"`
	Kind           string  `json:"kind"`
	Text           string  `json:"text"`
	TaskID         *string `json:"taskId,omitempty"`
	ChannelID      *string `json:"channelId,omitempty"`
	ConversationID *string `json:"conversationId,omitempty"`
	MessageID      *string `json:"messageId,omitempty"`
	CallID         *string `json:"callId,omitempty"`
}

// NotificationRead is emitted by the HTTP API after a notification (or the
// caller's whole unread set) is marked read, so every other active session
// for the same recipient — another browser tab, another device, the desktop
// app — drops the bell badge without a manual refresh. NotificationID is set
// for a single mark-read and omitted for mark-all, matching how TaskID is
// optional on NotificationCreated above. Only emitted when a row actually
// flipped from unread to read — a re-click on an already-read row, or an
// empty mark-all, produces no event.
type NotificationRead struct {
	Type           string  `json:"type"`
	EventID        string  `json:"eventId"`
	OrgID          string  `json:"orgId"`
	OccurredAt     string  `json:"occurredAt"`
	RecipientID    string  `json:"recipientId"`
	NotificationID *string `json:"notificationId,omitempty"`
}
