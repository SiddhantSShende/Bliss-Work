package api

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/entitle"
)

func TestMinutesForMapsTheBillingEntitlementToACap(t *testing.T) {
	cases := []struct {
		name string
		e    entitle.OrgEntitlement
		want int
	}{
		{"paid with access", entitle.OrgEntitlement{SubscriptionType: "PAID", Access: true}, 180},
		{"complimentary with access", entitle.OrgEntitlement{SubscriptionType: "COMPLIMENTARY", Access: true}, 180},
		{"trial is the free tier", entitle.OrgEntitlement{SubscriptionType: "TRIAL", Access: true}, 60},
		{"paid but lapsed (no access)", entitle.OrgEntitlement{SubscriptionType: "PAID", Access: false}, 60},
		{"paid but suspended", entitle.OrgEntitlement{SubscriptionType: "PAID", Access: true, Suspended: true}, 60},
		{"retired plan label never grants paid", entitle.OrgEntitlement{Plan: "enterprise", Access: true}, 60},
		{"an auth-svc that predates the field", entitle.OrgEntitlement{Plan: "free"}, 60},
	}
	for _, c := range cases {
		if got := minutesFor(c.e); got != c.want {
			t.Errorf("%s: got %d, want %d", c.name, got, c.want)
		}
	}
}

func TestLimitScheduleCapsEveryWayAMeetingGetsItsEnd(t *testing.T) {
	at := time.Now().UTC().Add(24 * time.Hour).Truncate(time.Second)
	start := at.Format(time.RFC3339)
	sched := func(req scheduleCallReq) schedule {
		sc, ok := parseSchedule(req)
		if !ok {
			t.Fatal("parseSchedule refused a valid request")
		}
		return sc
	}
	mins := func(sc schedule) int {
		if sc.EndsAt == nil {
			return -1
		}
		base := at
		if sc.At == nil {
			return int(time.Until(*sc.EndsAt).Round(time.Minute) / time.Minute)
		}
		return int(sc.EndsAt.Sub(base) / time.Minute)
	}
	cases := []struct {
		name   string
		max    int
		req    scheduleCallReq
		ok     bool
		wantMn int
	}{
		{"free: exactly 60 accepted", 60, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(60)}, true, 60},
		{"free: 61 refused", 60, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(61)}, false, 0},
		{"free: 180 refused", 60, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(180)}, false, 0},
		{"paid: exactly 180 accepted", 180, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(180)}, true, 180},
		{"paid: 181 refused", 180, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(181)}, false, 0},
		{"paid: the old 720 ceiling is gone", 180, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(720)}, false, 0},
		{"scheduled, no duration: the default hour fits", 60, scheduleCallReq{ScheduledAt: start}, true, 60},
		{"scheduled 'No end time' becomes the cap (free)", 60, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(0)}, true, 60},
		{"scheduled 'No end time' becomes the cap (paid)", 180, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(0)}, true, 180},
		{"shorter than the cap is untouched", 180, scheduleCallReq{ScheduledAt: start, DurationMinutes: intPtr(25)}, true, 25},
		{"meet now, no duration: ends at the cap", 60, scheduleCallReq{}, true, 60},
		{"meet now, no duration, paid", 180, scheduleCallReq{}, true, 180},
		{"meet now with an explicit 0 also gets the cap", 60, scheduleCallReq{DurationMinutes: intPtr(0)}, true, 60},
	}
	for _, c := range cases {
		got, ok := limitSchedule(c.max, c.req, sched(c.req))
		if ok != c.ok {
			t.Errorf("%s: ok=%v, want %v", c.name, ok, c.ok)
			continue
		}
		if ok && mins(got) != c.wantMn {
			t.Errorf("%s: ends after %d min, want %d", c.name, mins(got), c.wantMn)
		}
	}
}

func TestLimiterFailsClosedToFreeCachesAndRecovers(t *testing.T) {
	now := time.Now()
	calls := 0
	var reply entitle.OrgEntitlement
	var replyErr error
	l := newMeetingLimiter(func(ctx context.Context, org string) (entitle.OrgEntitlement, error) {
		calls++
		return reply, replyErr
	}, time.Minute)
	l.now = func() time.Time { return now }
	ctx := context.Background()

	replyErr = errors.New("auth-svc down")
	if got := l.maxMinutes(ctx, "org"); got != FreeMeetingMinutes {
		t.Fatalf("unreachable auth-svc must read as free, got %d", got)
	}
	// A failure is only remembered briefly, so a paid org is not stuck at 60.
	now = now.Add(16 * time.Second)
	reply, replyErr = entitle.OrgEntitlement{SubscriptionType: "PAID", Access: true}, nil
	if got := l.maxMinutes(ctx, "org"); got != PaidMeetingMinutes {
		t.Fatalf("recovered lookup should read as paid, got %d", got)
	}
	before := calls
	if l.maxMinutes(ctx, "org"); calls != before {
		t.Fatal("a fresh answer should be served from the cache")
	}
	// A downgrade is noticed once the cache expires.
	now = now.Add(61 * time.Second)
	reply = entitle.OrgEntitlement{SubscriptionType: "TRIAL", Access: true}
	if got := l.maxMinutes(ctx, "org"); got != FreeMeetingMinutes {
		t.Fatalf("expired subscription must drop to free, got %d", got)
	}
	// Orgs never share an answer.
	reply = entitle.OrgEntitlement{SubscriptionType: "PAID", Access: true}
	if got := l.maxMinutes(ctx, "other-org"); got != PaidMeetingMinutes {
		t.Fatalf("other org got %d", got)
	}
}

func TestLimitMessageNamesTheCap(t *testing.T) {
	if got := limitMessage(60); got != "Your current plan supports meetings up to 60 minutes." {
		t.Error(got)
	}
	if got := limitMessage(180); got != "Meetings can be scheduled for up to 180 minutes." {
		t.Error(got)
	}
}
