package push

import "strings"

// Android notification channel ids. A heads-up popup needs the channel's importance to be HIGH
// (messages, tasks-v2, meetings, general-v2). tasks is "-v2" because
// the first release created "tasks" at DEFAULT and Android never changes an existing channel's
// importance. They MUST match the channels the mobile app
// creates at start-up (apps/mobile/src/calls/pushChannels.ts and the existing
// message/task channel modules): FCM names a channel, it does not create one,
// and an unknown id silently falls back to a low-importance default channel.
const (
	ChannelMessages = "messages"
	ChannelTasks    = "tasks-v2"
	ChannelMeetings = "meetings"
	ChannelGeneral  = "general-v2"
)

// Notification is the part of a freshly created notification row that a push
// needs. IDs are the real ones from the event; nothing here is invented.
type Notification struct {
	ID             string
	RecipientID    string
	OrgID          string
	Kind           string
	Text           string
	TaskID         string
	ChannelID      string
	ConversationID string
	MessageID      string
	CallID         string

	// Not persisted on the notification row; carried from the source event so a
	// tap can open the right screen without a lookup on a cold start.
	SenderID    string
	SenderName  string
	ChannelName string
	// Preview is the message text alone (no "Sender:" prefix), for chat kinds. It lets the
	// push read like a chat app: sender as the title, the message as the body.
	Preview string
}

// Message is what FCM is asked to deliver.
type Message struct {
	Title     string
	Body      string
	ChannelID string
	// Tag makes a re-delivery of the same notification REPLACE the one already
	// in the tray instead of stacking a second.
	Tag  string
	Data map[string]string
}

// wire renders the FCM HTTP v1 message body.
//
// A `notification` block (not data-only) is used on purpose: Android's system
// shows it straight from the FCM SDK while the app is backgrounded or killed,
// with no app code running — the only path that is reliable when the process
// is dead. Priority HIGH wakes the device out of Doze for it.
func (m Message) wire(token string) map[string]any {
	android := map[string]any{
		"priority": "HIGH",
		"ttl":      "86400s",
		"notification": map[string]any{
			"channel_id":            m.ChannelID,
			"tag":                   m.Tag,
			"sound":                 "default",
			"notification_priority": "PRIORITY_HIGH",
		},
	}
	return map[string]any{
		"token":        token,
		"notification": map[string]string{"title": m.Title, "body": m.Body},
		"data":         m.Data,
		"android":      android,
	}
}

// Build maps a notification kind (events.Kind*) to what the phone shows. The kind
// strings are the ones notification-svc already stores and the web app already
// switches on; nothing new is invented.
func Build(n Notification) Message {
	title, channel, body := "BlissWork", ChannelGeneral, n.Text
	switch n.Kind {
	case "DM_MESSAGE":
		title, channel = "New message", ChannelMessages
		// Sender's name as the title and the message as the body; older events without the
		// pieces keep the combined "Sender: text" notification text.
		if n.SenderName != "" && n.Preview != "" {
			title, body = n.SenderName, n.Preview
		}
	case "CHANNEL_MESSAGE":
		title, channel = "New channel message", ChannelMessages
		if n.ChannelName != "" {
			title = "#" + n.ChannelName
		}
		if n.SenderName != "" && n.Preview != "" {
			body = n.SenderName + ": " + n.Preview
		}
	case "TASK_ASSIGNED":
		title, channel = "New task assigned", ChannelTasks
	case "TASK_ACKNOWLEDGED", "TASK_COMPLETED", "TASK_IGNORED", "TASK_LEFT", "TASK_WITHDRAWN":
		title, channel = "Task update", ChannelTasks
	case "MEETING_INVITATION":
		title, channel = "Meeting invitation", ChannelMeetings
	case "MEETING_SCHEDULED":
		title, channel = "Meeting scheduled", ChannelMeetings
	case "CHANNEL_RENAMED":
		// Push-only (never a stored notification). The tap opens the channel under its new name.
		title, channel = "Channel name updated", ChannelGeneral
	case "CHANNEL_ADDED", "CHANNEL_CREATED":
		title, channel = "Channels", ChannelGeneral
	}

	data := map[string]string{
		// `push` (not `message`/`task`) so the app's foreground handler does not
		// treat a push as one of its own locally-scheduled notifications and
		// show it twice. See apps/mobile/src/calls/notifications.ts.
		"type":           "push",
		"kind":           n.Kind,
		"notificationId": n.ID,
	}
	put := func(k, v string) {
		if v = strings.TrimSpace(v); v != "" {
			data[k] = v
		}
	}
	put("orgId", n.OrgID)
	put("taskId", n.TaskID)
	put("channelId", n.ChannelID)
	put("conversationId", n.ConversationID)
	put("messageId", n.MessageID)
	put("callId", n.CallID)
	put("senderId", n.SenderID)
	put("senderName", n.SenderName)
	put("channelName", n.ChannelName)

	return Message{Title: title, Body: body, ChannelID: channel, Tag: n.ID, Data: data}
}
