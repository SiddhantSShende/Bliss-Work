package consumer

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"os"
	"sync"
	"testing"

	"github.com/google/uuid"
	"github.com/task-board/notification-svc/internal/db"
	"github.com/task-board/notification-svc/internal/events"
	"github.com/task-board/notification-svc/internal/push"
)

type recordingPusher struct {
	mu  sync.Mutex
	got []push.Notification
}

func (r *recordingPusher) Notify(ns []push.Notification) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.got = append(r.got, ns...)
}

func TestNewNotificationsReachThePusherWithRealIDs_AndRedeliveryDoesNotRepeatThem(t *testing.T) {
	dsn := os.Getenv("NOTIFICATION_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("NOTIFICATION_TEST_DATABASE_URL not set")
	}
	ctx := context.Background()
	pool, err := db.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}

	rp := &recordingPusher{}
	c := &Consumer{pool: pool, log: slog.New(slog.NewTextHandler(io.Discard, nil))}
	c.SetPusher(rp)

	dm := events.MessageCreated{
		Type: events.TypeMessageCreated, EventID: uuid.NewString(), OrgID: uuid.NewString(),
		ConversationID: uuid.NewString(), MessageID: uuid.NewString(),
		SenderID: uuid.NewString(), RecipientID: uuid.NewString(), Body: "hello there", SenderDisplayName: "Rahul",
	}
	payload, _ := json.Marshal(dm)

	// Same event delivered twice, as a Kafka redelivery would.
	for range 2 {
		tx, err := pool.Begin(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if err := c.messageCreated(ctx, tx, payload); err != nil {
			t.Fatal(err)
		}
		if err := tx.Commit(ctx); err != nil {
			t.Fatal(err)
		}
		// What runBatch does after a successful commit.
		if len(c.pending) > 0 {
			c.pusher.Notify(append([]push.Notification(nil), c.pending...))
		}
		c.pending = c.pending[:0]
	}

	if len(rp.got) != 1 {
		t.Fatalf("pusher received %d notifications for one event delivered twice, want exactly 1", len(rp.got))
	}
	n := rp.got[0]
	if n.RecipientID != dm.RecipientID || n.Kind != events.KindDMMessage || n.ConversationID != dm.ConversationID ||
		n.MessageID != dm.MessageID || n.SenderID != dm.SenderID || n.SenderName != "Rahul" || n.Text != "Rahul: hello there" || n.Preview != "hello there" {
		t.Fatalf("push payload carried wrong data: %+v", n)
	}
	var stored string
	if err := pool.QueryRow(ctx, `SELECT id::text FROM notifications WHERE recipient_id = $1`, dm.RecipientID).Scan(&stored); err != nil {
		t.Fatal(err)
	}
	if n.ID != stored {
		t.Fatalf("push notificationId %s != stored notification id %s", n.ID, stored)
	}
}

func TestChannelMessagePushesToEveryMemberExceptTheSender(t *testing.T) {
	dsn := os.Getenv("NOTIFICATION_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("NOTIFICATION_TEST_DATABASE_URL not set")
	}
	ctx := context.Background()
	pool, err := db.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}
	rp := &recordingPusher{}
	c := &Consumer{pool: pool, log: slog.New(slog.NewTextHandler(io.Discard, nil))}
	c.SetPusher(rp)

	sender, a, b := uuid.NewString(), uuid.NewString(), uuid.NewString()
	ev := events.ChannelMessageCreated{
		Type: events.TypeChannelMessageCreated, EventID: uuid.NewString(), OrgID: uuid.NewString(),
		ChannelID: uuid.NewString(), MessageID: uuid.NewString(), SenderID: sender, SenderUsername: "sam",
		SenderDisplayName: "Sam", ChannelName: "general", Body: "standup now", Members: []string{sender, a, b},
	}
	payload, _ := json.Marshal(ev)
	tx, _ := pool.Begin(ctx)
	if err := c.channelMessageCreated(ctx, tx, payload); err != nil {
		t.Fatal(err)
	}
	_ = tx.Commit(ctx)

	got := map[string]push.Notification{}
	for _, n := range c.pending {
		got[n.RecipientID] = n
	}
	if len(got) != 2 || got[sender].ID != "" {
		t.Fatalf("recipients = %v, want exactly the two non-sender members", got)
	}
	if n := got[a]; n.ChannelID != ev.ChannelID || n.ChannelName != "general" || n.Kind != events.KindChannelMessage {
		t.Fatalf("channel push data wrong: %+v", n)
	}
}

func TestNothingIsRecordedForPushWhenPushIsDisabled(t *testing.T) {
	dsn := os.Getenv("NOTIFICATION_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("NOTIFICATION_TEST_DATABASE_URL not set")
	}
	ctx := context.Background()
	pool, err := db.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}
	c := &Consumer{pool: pool, log: slog.New(slog.NewTextHandler(io.Discard, nil))}
	dm := events.MessageCreated{
		Type: events.TypeMessageCreated, EventID: uuid.NewString(), OrgID: uuid.NewString(), ConversationID: uuid.NewString(),
		MessageID: uuid.NewString(), SenderID: uuid.NewString(), RecipientID: uuid.NewString(), Body: "x",
	}
	payload, _ := json.Marshal(dm)
	tx, _ := pool.Begin(ctx)
	if err := c.messageCreated(ctx, tx, payload); err != nil {
		t.Fatal(err)
	}
	_ = tx.Commit(ctx)
	if len(c.pending) != 0 {
		t.Fatalf("pending grew to %d with no pusher; it would leak memory forever", len(c.pending))
	}
}
