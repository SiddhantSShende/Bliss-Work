package consumer

import (
	"context"
	"encoding/json"

	"github.com/google/uuid"
	"github.com/segmentio/kafka-go"
	"github.com/task-board/notification-svc/internal/events"
	"strings"
	"testing"
)

// Text rendering is pure: no database needed. (DB-backed delivery/dedup is
// covered the same way as orgdelete_test.go, opt-in on
// NOTIFICATION_TEST_DATABASE_URL.)
func TestBillingNoticeText_EveryKindSaysSomethingSpecificAndNeverAPrice(t *testing.T) {
	kinds := []string{"TRIAL_STARTED", "TRIAL_FINAL_DAY", "TRIAL_EXPIRED", "PAYMENT_SUCCEEDED", "RENEWAL_REMINDER",
		"RENEWAL_DUE", "PAYMENT_FAILED", "SUSPENDED", "DELETION_WARNING", "REACTIVATED", "CANCELLATION_SCHEDULED",
		"REFUNDED", "OVER_LIMIT"}
	seen := map[string]bool{}
	for _, k := range kinds {
		txt := billingNoticeText(billingNoticeEvent{Kind: k, OrgName: "Acme", PeriodEnd: "2026-12-01T00:00:00Z",
			TrialEndsAt: "2026-11-19T09:00:00Z", SuspendAt: "2026-12-03T00:00:00Z", DeleteAt: "2026-12-08T00:00:00Z"})
		if txt == "" || strings.Contains(txt, "$") || strings.Contains(txt, "USD") || strings.Contains(txt, "₹") {
			t.Errorf("%s: bad text %q", k, txt)
		}
		if seen[txt] {
			t.Errorf("%s: duplicate text", k)
		}
		seen[txt] = true
	}
}

func TestBillingNoticeText_DatesAndRenewalFlag(t *testing.T) {
	got := billingNoticeText(billingNoticeEvent{Kind: "SUSPENDED", OrgName: "Acme", DeleteAt: "2026-12-08T00:00:00Z"})
	if !strings.Contains(got, "8 December 2026") {
		t.Errorf("suspension text lacks deletion date: %q", got)
	}
	if !strings.Contains(billingNoticeText(billingNoticeEvent{Kind: "PAYMENT_SUCCEEDED", Renewal: true, OrgName: "A"}), "Renewal") {
		t.Error("renewal flag ignored")
	}
	if billingNoticeText(billingNoticeEvent{Kind: "??"}) == "" {
		t.Error("unknown kind must still say something")
	}
}

// ── DB-backed delivery (opt-in, NOTIFICATION_TEST_DATABASE_URL) ──────────────
func noticeMsg(t *testing.T, ev map[string]any) kafka.Message {
	t.Helper()
	ev["type"] = events.TypeBillingNotice
	b, _ := json.Marshal(ev)
	return kafka.Message{Topic: events.TopicAuth, Value: b}
}

func TestBillingNotice_EachRecipientGetsOneBellNoticeAndRedeliveryAddsNothing(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	org, owner, admin := uuid.NewString(), uuid.NewString(), uuid.NewString()
	for _, r := range []string{owner, admin} {
		m := noticeMsg(t, map[string]any{"eventId": uuid.NewString(), "orgId": org, "orgName": "Acme", "kind": "SUSPENDED",
			"recipientUserId": r, "deleteAt": "2026-12-08T00:00:00.000Z"})
		for i := 0; i < 3; i++ { // at-least-once delivery
			if p, err := c.projectBatch(context.Background(), []kafka.Message{m}); err != nil || len(p) != 0 {
				t.Fatalf("poison=%d err=%v", len(p), err)
			}
		}
		kinds, texts := notices(t, c, org, r)
		if len(kinds) != 1 || kinds[0] != events.KindSubscriptionNotice || !strings.Contains(texts[0], "8 December 2026") {
			t.Fatalf("recipient %s: %v %v", r, kinds, texts)
		}
	}
}

func TestBillingNotice_PlatformAlertWritesNothingAndMalformedIsDeadLettered(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	org := uuid.NewString()
	p, err := c.projectBatch(context.Background(), []kafka.Message{noticeMsg(t, map[string]any{
		"eventId": uuid.NewString(), "orgId": org, "kind": "PLATFORM_CONFLICT"})})
	if err != nil || len(p) != 0 {
		t.Fatalf("platform alert: poison=%d err=%v", len(p), err)
	}
	p, err = c.projectBatch(context.Background(), []kafka.Message{noticeMsg(t, map[string]any{
		"eventId": "not-a-uuid", "orgId": org, "kind": "SUSPENDED", "recipientUserId": uuid.NewString()})})
	if err != nil || len(p) != 1 {
		t.Fatalf("malformed should be dead-lettered: poison=%d err=%v", len(p), err)
	}
}
