package consumer

// The Owner's deletion notices (orgdelete.go). DB-backed tests are opt-in on
// NOTIFICATION_TEST_DATABASE_URL, same convention as billing_test.go.

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"testing"

	"github.com/google/uuid"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/notification-svc/internal/events"
)

func delMsg(t *testing.T, ev map[string]any) kafka.Message {
	t.Helper()
	b, _ := json.Marshal(ev)
	return kafka.Message{Topic: events.TopicAuth, Value: b}
}

func delEvent(typ, orgID, owner string) map[string]any {
	ev := map[string]any{
		"type": typ, "eventId": uuid.NewString(), "orgId": orgID, "orgName": "Acme",
		"purgeAfter": "2026-12-12T05:00:00.000Z",
	}
	if owner != "" {
		ev["ownerUserId"] = owner
	}
	return ev
}

func notices(t *testing.T, c *Consumer, org, recipient string) (kinds []string, texts []string) {
	t.Helper()
	rows, err := c.pool.Query(context.Background(),
		`SELECT kind, text FROM notifications WHERE org_id = $1 AND recipient_id = $2 ORDER BY created_at`, org, recipient)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	for rows.Next() {
		var k, x string
		if err := rows.Scan(&k, &x); err != nil {
			t.Fatal(err)
		}
		kinds, texts = append(kinds, k), append(texts, x)
	}
	return
}

func TestOrgDeleteNotice_OwnerGetsEachKindWithTheDate(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	org, owner := uuid.NewString(), uuid.NewString()
	for _, typ := range []string{events.TypeOrgDeleteRequested, events.TypeOrgDeleteExpiring, events.TypeOrgDeleteCancelled} {
		if p, err := c.projectBatch(context.Background(), []kafka.Message{delMsg(t, delEvent(typ, org, owner))}); err != nil || len(p) != 0 {
			t.Fatalf("%s: poison=%d err=%v", typ, len(p), err)
		}
	}
	kinds, texts := notices(t, c, org, owner)
	want := map[string]bool{events.KindOrgDeleteRequested: true, events.KindOrgDeleteExpiring: true, events.KindOrgDeleteCancelled: true}
	if len(kinds) != 3 {
		t.Fatalf("kinds = %v", kinds)
	}
	for _, k := range kinds {
		delete(want, k)
	}
	if len(want) != 0 {
		t.Fatalf("missing kinds %v", want)
	}
	joined := strings.Join(texts, "|")
	if !strings.Contains(joined, "12 December 2026 at 05:00 UTC") || !strings.Contains(joined, "Acme") {
		t.Fatalf("texts = %q", joined)
	}
}

func TestOrgDeleteNotice_DuplicateDeliveryCreatesOneNotice(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	org, owner := uuid.NewString(), uuid.NewString()
	m := delMsg(t, delEvent(events.TypeOrgDeleteRequested, org, owner))
	for i := 0; i < 3; i++ {
		if _, err := c.projectBatch(context.Background(), []kafka.Message{m}); err != nil {
			t.Fatal(err)
		}
	}
	if kinds, _ := notices(t, c, org, owner); len(kinds) != 1 {
		t.Fatalf("notices after 3 deliveries = %d, want 1", len(kinds))
	}
}

func TestOrgDeleteNotice_MissingOwnerFallsBackToAdmins(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	org, a1, a2 := uuid.NewString(), uuid.NewString(), uuid.NewString()
	c.orgAdmins = &stubAdminsLookup{ids: []string{a1, a2}}
	if _, err := c.projectBatch(context.Background(), []kafka.Message{delMsg(t, delEvent(events.TypeOrgDeleteExpiring, org, ""))}); err != nil {
		t.Fatal(err)
	}
	for _, a := range []string{a1, a2} {
		kinds, texts := notices(t, c, org, a)
		if len(kinds) != 1 || !strings.Contains(texts[0], "no owner on record") {
			t.Fatalf("admin %s: %v %v", a, kinds, texts)
		}
	}
}

func TestOrgDeleteNotice_MissingOwnerAndNoAdminsIsNotAnError(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	c.orgAdmins = &stubAdminsLookup{ids: nil}
	p, err := c.projectBatch(context.Background(), []kafka.Message{delMsg(t, delEvent(events.TypeOrgDeleteRequested, uuid.NewString(), ""))})
	if err != nil || len(p) != 0 {
		t.Fatalf("poison=%d err=%v", len(p), err)
	}
}

func TestOrgDeleteNotice_AdminLookupFailureIsRetriedNotDeadLettered(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	c.orgAdmins = &stubAdminsLookup{err: errors.New("auth-svc down")}
	p, err := c.projectBatch(context.Background(), []kafka.Message{delMsg(t, delEvent(events.TypeOrgDeleteRequested, uuid.NewString(), ""))})
	if err == nil || len(p) != 0 {
		t.Fatalf("a transient lookup failure must abandon the batch for redelivery: poison=%d err=%v", len(p), err)
	}
}

func TestOrgDeleteNotice_MalformedIsDeadLettered(t *testing.T) {
	pool := poisonTestPool(t)
	c := quietConsumer(pool)
	bad := delEvent(events.TypeOrgDeleteRequested, uuid.NewString(), uuid.NewString())
	bad["eventId"] = "not-a-uuid"
	p, err := c.projectBatch(context.Background(), []kafka.Message{delMsg(t, bad)})
	if err != nil || len(p) != 1 {
		t.Fatalf("poison=%d err=%v, want the bad event dead-lettered", len(p), err)
	}
}

func TestOrgDeleteText_NeverPromisesWhatTheEventDoesNotSay(t *testing.T) {
	k, x := orgDeleteText(orgDeleteEvent{Type: events.TypeOrgDeleteRequested}, false)
	if k != events.KindOrgDeleteRequested || !strings.Contains(x, "the end of the grace period") {
		t.Fatalf("%s / %s", k, x)
	}
}
