package authzver

import (
	"context"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/redis/go-redis/v9"
)

func testRedis(t *testing.T) *redis.Client {
	t.Helper()
	url := os.Getenv("AUTHZ_TEST_REDIS_URL")
	if url == "" {
		url = "redis://127.0.0.1:55445/0"
	}
	opt, _ := redis.ParseURL(url)
	opt.ReadTimeout, opt.DialTimeout, opt.MaxRetries = 300*time.Millisecond, 300*time.Millisecond, 0
	c := redis.NewClient(opt)
	if err := c.FlushDB(context.Background()).Err(); err != nil {
		t.Skipf("no test redis: %v", err)
	}
	t.Cleanup(func() { c.FlushDB(context.Background()); c.Close() })
	return c
}

func ready(t *testing.T, c *redis.Client) { t.Helper(); c.Set(context.Background(), SentinelKey, "1", 90*time.Second) }

func claims(av int64, roles ...string) Claims {
	if len(roles) == 0 {
		roles = []string{"member"}
	}
	return Claims{Sub: "u1", AV: av, Roles: roles}
}

func TestCurrentAndStale(t *testing.T) {
	c := testRedis(t)
	ready(t, c)
	c.Set(context.Background(), KeyPrefix+"u1", 3, 0)
	g := New(c, "test")
	for _, m := range []string{"GET", "POST"} {
		if err := g.Check(context.Background(), claims(3), m); err != nil {
			t.Fatalf("current %s: %v", m, err)
		}
		for _, roles := range [][]string{{"member"}, {"org_admin"}} {
			if err := g.Check(context.Background(), claims(2, roles...), m); !errors.Is(err, ErrStale) {
				t.Fatalf("stale %s %v: %v", m, roles, err)
			}
		}
	}
}

func TestUnchangedUserWithSentinelPasses(t *testing.T) {
	c := testRedis(t)
	ready(t, c)
	if err := New(c, "test").Check(context.Background(), claims(1), "POST"); err != nil {
		t.Fatal(err)
	}
}

func TestMissingClaimIsRejected(t *testing.T) {
	c := testRedis(t)
	ready(t, c)
	if err := New(c, "test").Check(context.Background(), Claims{Sub: "u1", Roles: []string{"member"}}, "GET"); !errors.Is(err, ErrStale) {
		t.Fatalf("got %v", err)
	}
}

func TestSuperAdminHasNoVersion(t *testing.T) {
	c := testRedis(t)
	if err := New(c, "test").Check(context.Background(), Claims{Sub: "x", Roles: []string{"super_admin"}}, "POST"); err != nil {
		t.Fatal(err)
	}
}

func TestFlushedRedisFailsClosedForAdminsAndWritesNotMemberReads(t *testing.T) {
	c := testRedis(t) // no sentinel
	g := New(c, "test")
	if err := g.Check(context.Background(), claims(1, "org_admin"), "GET"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("admin GET: %v", err)
	}
	if err := g.Check(context.Background(), claims(1), "POST"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("member POST: %v", err)
	}
	if err := g.Check(context.Background(), claims(1), "GET"); err != nil {
		t.Fatalf("member GET fallback: %v", err)
	}
}

func TestStaleKeyIsNeverTrustedWithoutSentinel(t *testing.T) {
	c := testRedis(t)
	c.Set(context.Background(), KeyPrefix+"u1", 9, 0)
	if err := New(c, "test").Check(context.Background(), claims(1, "org_admin"), "GET"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("got %v", err)
	}
}

func TestOutageFailsClosedThenRecovers(t *testing.T) {
	dead := redis.NewClient(&redis.Options{Addr: "127.0.0.1:1", DialTimeout: 150 * time.Millisecond, ReadTimeout: 150 * time.Millisecond, MaxRetries: 0})
	now := time.Now()
	g := New(dead, "test")
	g.now = func() time.Time { return now }
	if err := g.Check(context.Background(), claims(1, "org_admin"), "GET"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("admin during outage: %v", err)
	}
	if err := g.Check(context.Background(), claims(1), "PATCH"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("write during outage: %v", err)
	}
	if err := g.Check(context.Background(), claims(1), "GET"); err != nil {
		t.Fatalf("member read fallback: %v", err)
	}
	live := testRedis(t)
	ready(t, live)
	live.Set(context.Background(), KeyPrefix+"u1", 5, 0)
	g.rdb, now = live, now.Add(10*time.Second)
	if err := g.Check(context.Background(), claims(2, "org_admin"), "GET"); !errors.Is(err, ErrStale) {
		t.Fatalf("after recovery: %v", err)
	}
	if err := g.Check(context.Background(), claims(5, "org_admin"), "POST"); err != nil {
		t.Fatalf("current after recovery: %v", err)
	}
}

func TestProductionWithoutRedisRefusesToStart(t *testing.T) {
	t.Setenv("AUTHZ_REDIS_URL", "")
	t.Setenv("REDIS_URL", "")
	t.Setenv("TB_ENV", "production")
	if _, err := FromEnv("x"); err == nil {
		t.Fatal("expected an error")
	}
	t.Setenv("TB_ENV", "development")
	g, err := FromEnv("x")
	if err != nil || g.Enabled() {
		t.Fatalf("dev without redis should be a disabled guard: %v %v", g, err)
	}
}

func TestCorruptVersionIsUnavailableForPrivileged(t *testing.T) {
	c := testRedis(t)
	ready(t, c)
	c.Set(context.Background(), KeyPrefix+"u1", "nope", 0)
	if err := New(c, "test").Check(context.Background(), claims(1, "org_admin"), "GET"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("got %v", err)
	}
}

func TestParseAnnouncement(t *testing.T) {
	if u, v, ok := ParseAnnouncement("0b1f-uuid:42"); !ok || u != "0b1f-uuid" || v != 42 {
		t.Fatalf("%v %v %v", u, v, ok)
	}
	for _, bad := range []string{"", "nouser", ":5", "u:", "u:x", "u:0", "u:-1"} {
		if _, _, ok := ParseAnnouncement(bad); ok {
			t.Fatalf("accepted %q", bad)
		}
	}
}

func TestWatchDeliversAnnouncements(t *testing.T) {
	c := testRedis(t)
	g := New(c, "test")
	got := make(chan string, 1)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go g.Watch(ctx, func(u string, v int64) { got <- u })
	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		c.Publish(ctx, Channel, "user-9:3")
		select {
		case u := <-got:
			if u != "user-9" {
				t.Fatalf("got %q", u)
			}
			return
		case <-time.After(100 * time.Millisecond):
		}
	}
	t.Fatal("no announcement received")
}

// ── organization suspension (AEIV billing) ──────────────────────────────────
func oc(org string, roles ...string) Claims {
	c := claims(1, roles...)
	c.OrgID = org
	return c
}

func TestSuspendedOrgRefusesMembersOnEveryMethod(t *testing.T) {
	c := testRedis(t)
	ready(t, c)
	c.Set(context.Background(), OrgKeyPrefix+"o1", "1", time.Minute)
	g := New(c, "test")
	for _, m := range []string{"GET", "POST", "DELETE"} {
		err := g.Check(context.Background(), oc("o1"), m)
		if !errors.Is(err, ErrOrgSuspended) || StatusCode(err) != 403 {
			t.Fatalf("%s: %v (%d)", m, err, StatusCode(err))
		}
	}
}

func TestSuspendedOrgAdminsOnlyPassWhereAllowed(t *testing.T) {
	c := testRedis(t)
	ready(t, c)
	c.Set(context.Background(), OrgKeyPrefix+"o1", "1", time.Minute)
	if err := New(c, "test").Check(context.Background(), oc("o1", "org_admin"), "GET"); !errors.Is(err, ErrOrgSuspended) {
		t.Fatalf("default guard must refuse admins too: %v", err)
	}
	g := New(c, "test").AllowAdmins()
	if err := g.Check(context.Background(), oc("o1", "org_admin"), "POST"); err != nil {
		t.Fatalf("allowing guard: %v", err)
	}
	if err := g.Check(context.Background(), oc("o1", "member"), "GET"); !errors.Is(err, ErrOrgSuspended) {
		t.Fatalf("a member never gets the admin exception: %v", err)
	}
}

func TestOtherOrgsSuperAdminsAndRestoredOrgsAreUntouched(t *testing.T) {
	c := testRedis(t)
	ready(t, c)
	ctx := context.Background()
	c.Set(ctx, OrgKeyPrefix+"o1", "1", time.Minute)
	g := New(c, "test")
	if err := g.Check(ctx, oc("o2"), "POST"); err != nil {
		t.Fatalf("other org: %v", err)
	}
	if err := g.Check(ctx, Claims{Sub: "root", OrgID: "o1", Roles: []string{"super_admin"}}, "POST"); err != nil {
		t.Fatalf("super_admin: %v", err)
	}
	c.Del(ctx, OrgKeyPrefix+"o1")
	if err := g.Check(ctx, oc("o1"), "GET"); err != nil {
		t.Fatalf("restored: %v", err)
	}
}

func TestFlagIsNotTrustedWithoutTheSentinel(t *testing.T) {
	c := testRedis(t)
	ctx := context.Background()
	c.Set(ctx, OrgKeyPrefix+"o1", "1", time.Minute)
	g := New(c, "test")
	if err := g.Check(ctx, oc("o1"), "GET"); err != nil { // member read: pre-existing degrade rule
		t.Fatalf("member read should degrade-allow: %v", err)
	}
	if err := g.Check(ctx, oc("o1", "org_admin"), "GET"); !errors.Is(err, ErrUnavailable) { // admin: fail closed
		t.Fatalf("admin should fail closed: %v", err)
	}
}

func TestOrgSuspendedHelperAndFailOpen(t *testing.T) {
	c := testRedis(t)
	ctx := context.Background()
	g := New(c, "test")
	if g.OrgSuspended(ctx, "o1") || g.OrgSuspended(ctx, "") {
		t.Fatal("unflagged/empty must be false")
	}
	c.Set(ctx, OrgKeyPrefix+"o1", "1", time.Minute)
	if !g.OrgSuspended(ctx, "o1") {
		t.Fatal("flagged must be true")
	}
	if New(nil, "test").OrgSuspended(ctx, "o1") {
		t.Fatal("disabled guard must be false")
	}
	dead := redis.NewClient(&redis.Options{Addr: "127.0.0.1:1", DialTimeout: 100 * time.Millisecond, MaxRetries: 0})
	if New(dead, "test").OrgSuspended(ctx, "o1") {
		t.Fatal("must fail OPEN when redis is down")
	}
}

func TestParseOrgAnnouncement(t *testing.T) {
	for _, tc := range []struct {
		in   string
		org  string
		susp bool
		ok   bool
	}{{"o1:1", "o1", true, true}, {"a-b:0", "a-b", false, true}, {"o1:2", "", false, false}, {"o1", "", false, false}, {":1", "", false, false}, {"o1:10", "", false, false}} {
		org, susp, ok := ParseOrgAnnouncement(tc.in)
		if org != tc.org || susp != tc.susp || ok != tc.ok {
			t.Errorf("%q => %q %v %v", tc.in, org, susp, ok)
		}
	}
}

func TestWatchOrgsDeliversAnnouncements(t *testing.T) {
	c := testRedis(t)
	g := New(c, "test")
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	got := make(chan string, 2)
	go g.WatchOrgs(ctx, func(org string, s bool) {
		if s {
			got <- org + ":1"
		} else {
			got <- org + ":0"
		}
	})
	time.Sleep(200 * time.Millisecond)
	c.Publish(ctx, OrgChannel, "o9:1")
	c.Publish(ctx, OrgChannel, "garbage")
	c.Publish(ctx, OrgChannel, "o9:0")
	for _, want := range []string{"o9:1", "o9:0"} {
		select {
		case v := <-got:
			if v != want {
				t.Fatalf("got %s want %s", v, want)
			}
		case <-time.After(2 * time.Second):
			t.Fatalf("no announcement %s", want)
		}
	}
}
