package server

// Stale authorization on the WebSocket path: handshake, renewal, the ping-tick
// backstop and the authz:changed announcement — real server, real hub, really
// signed tokens, a REAL Redis for both the store and the authorization versions.

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwt"
	"github.com/redis/go-redis/v9"

	"github.com/task-board/shared-authzver"
)

type authzEnv struct {
	*testServer
	rdb *redis.Client
}

func newAuthzEnv(t *testing.T) *authzEnv {
	t.Helper()
	t.Setenv("AUTHZ_REDIS_URL", testRedisURL())
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	ts := newTestServer(t, ctx)
	opt, _ := redis.ParseURL(testRedisURL())
	rdb := redis.NewClient(opt)
	t.Cleanup(func() { rdb.Close() })
	bg := context.Background()
	rdb.Set(bg, authzver.SentinelKey, "1", time.Minute)
	t.Cleanup(func() { rdb.Del(bg, authzver.SentinelKey) })
	return &authzEnv{testServer: ts, rdb: rdb}
}

func (e *authzEnv) setVersion(t *testing.T, user string, v int) {
	t.Helper()
	e.rdb.Set(context.Background(), authzver.KeyPrefix+user, v, time.Minute)
	t.Cleanup(func() { e.rdb.Del(context.Background(), authzver.KeyPrefix+user) })
}

func (e *authzEnv) mintAV(t *testing.T, user, org, sid string, av int, roles ...string) string {
	t.Helper()
	b := jwt.NewBuilder().Subject(user).Issuer("task-board").IssuedAt(time.Now()).Expiration(time.Now().Add(5*time.Minute)).
		Claim("org_id", org).Claim("username", "u").Claim("sid", sid).Claim("roles", roles).
		Claim("memberships", []map[string]string{{"o": org, "u": user}})
	if av > 0 {
		b = b.Claim("av", av)
	}
	tok, err := b.Build()
	if err != nil {
		t.Fatal(err)
	}
	signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, e.auth.priv))
	if err != nil {
		t.Fatal(err)
	}
	return string(signed)
}

func (e *authzEnv) handshakeStatus(token string) int {
	req, _ := http.NewRequest("GET", e.ts.URL+"/ws?token="+token, nil)
	req.Header.Set("Origin", "http://localhost:5173")
	req.Header.Set("Connection", "Upgrade")
	req.Header.Set("Upgrade", "websocket")
	req.Header.Set("Sec-WebSocket-Version", "13")
	req.Header.Set("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
	rec := httptest.NewRecorder()
	e.srv.Handler().ServeHTTP(rec, req)
	return rec.Code
}

// closedWithin reports whether the socket is closed by the server within d.
func closedWithin(c *websocket.Conn, d time.Duration) bool {
	ctx, cancel := context.WithTimeout(context.Background(), d)
	defer cancel()
	for {
		if _, _, err := c.Read(ctx); err != nil {
			return ctx.Err() == nil // closed by the peer, not by our own timeout
		}
	}
}

func TestHandshakeRejectsAStaleToken(t *testing.T) {
	e := newAuthzEnv(t)
	e.setVersion(t, "u-stale", 5)
	if got := e.handshakeStatus(e.mintAV(t, "u-stale", "o", "s", 4, "member")); got != http.StatusUnauthorized {
		t.Fatalf("stale handshake = %d, want 401", got)
	}
	if got := e.handshakeStatus(e.mintAV(t, "u-stale", "o", "s", 0, "member")); got != http.StatusUnauthorized {
		t.Fatalf("token without av = %d, want 401", got)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	c := e.dial(t, ctx, e.mintAV(t, "u-stale", "o", "s", 5, "member"))
	_ = c.Close(websocket.StatusNormalClosure, "")
}

func TestAnnouncementClosesTheSocketAtOnceAndAReconnectWithTheOldTokenFails(t *testing.T) {
	e := newAuthzEnv(t)
	rootCtx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go e.auth.verifier.Guard().Watch(rootCtx, func(u string, v int64) { e.hub.CloseUserBelow(u, v) })

	old := e.mintAV(t, "u-ann", "o", "s", 1, "org_admin")
	ctx, c2 := context.WithTimeout(context.Background(), 10*time.Second)
	defer c2()
	c := e.dial(t, ctx, old)
	time.Sleep(200 * time.Millisecond) // let the watcher subscribe

	// auth-svc: the user's authorization changed. Key first, announcement second (as the publisher does).
	e.setVersion(t, "u-ann", 2)
	e.rdb.Publish(context.Background(), authzver.Channel, "u-ann:2")

	if !closedWithin(c, 3*time.Second) {
		t.Fatal("socket stayed open after the announcement")
	}
	if got := e.handshakeStatus(old); got != http.StatusUnauthorized {
		t.Fatalf("reconnect with the stale token = %d, want 401", got)
	}
	fresh := e.mintAV(t, "u-ann", "o", "s", 2, "member")
	c3 := e.dial(t, ctx, fresh)
	_ = c3.Close(websocket.StatusNormalClosure, "")
}

func TestPingTickIsTheBackstopForAMissedAnnouncement(t *testing.T) {
	old := pingInterval
	pingInterval = 100 * time.Millisecond
	t.Cleanup(func() { pingInterval = old })
	e := newAuthzEnv(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := e.dial(t, ctx, e.mintAV(t, "u-tick", "o", "s", 1, "member"))
	e.setVersion(t, "u-tick", 2) // no announcement at all
	if !closedWithin(c, 3*time.Second) {
		t.Fatal("stale socket survived the ping tick")
	}
}

func TestAdministratorSocketsFailClosedWhenRedisCannotVouchForThem(t *testing.T) {
	old := pingInterval
	pingInterval = 100 * time.Millisecond
	t.Cleanup(func() { pingInterval = old })
	e := newAuthzEnv(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	admin := e.dial(t, ctx, e.mintAV(t, "u-adm", "o", "s1", 1, "org_admin"))
	member := e.dial(t, ctx, e.mintAV(t, "u-mem", "o", "s2", 1, "member"))

	e.rdb.Del(context.Background(), authzver.SentinelKey) // Redis lost its state

	if !closedWithin(admin, 3*time.Second) {
		t.Fatal("administrator socket stayed open without a sentinel")
	}
	if got := e.handshakeStatus(e.mintAV(t, "u-adm", "o", "s1", 1, "org_admin")); got != http.StatusServiceUnavailable {
		t.Fatalf("admin handshake without sentinel = %d, want 503", got)
	}
	if closedWithin(member, 600*time.Millisecond) {
		t.Fatal("a member socket must fall back, not be dropped")
	}
	_ = member.Close(websocket.StatusNormalClosure, "")
}

func TestRenewalWithAStaleTokenClosesTheSocket(t *testing.T) {
	e := newAuthzEnv(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := e.dial(t, ctx, e.mintAV(t, "u-ren", "o", "s", 1, "member"))
	e.setVersion(t, "u-ren", 3)
	sendFrame(t, ctx, c, map[string]any{"type": "auth.renew", "token": e.mintAV(t, "u-ren", "o", "s", 2, "member")})
	if !closedWithin(c, 3*time.Second) {
		t.Fatal("socket survived a renewal carrying a stale token")
	}
}

// ── organization suspension (AEIV billing) ──────────────────────────────────
func (e *authzEnv) suspendOrg(t *testing.T, org string) {
	t.Helper()
	e.rdb.Set(context.Background(), authzver.OrgKeyPrefix+org, "1", time.Minute)
	t.Cleanup(func() { e.rdb.Del(context.Background(), authzver.OrgKeyPrefix+org) })
}

func TestSuspendedOrgHandshakeIsForbiddenForEveryRoleButOtherOrgsAreFine(t *testing.T) {
	e := newAuthzEnv(t)
	e.suspendOrg(t, "o-susp")
	for _, role := range []string{"member", "org_admin"} {
		if got := e.handshakeStatus(e.mintAV(t, "u-"+role, "o-susp", "s", 1, role)); got != http.StatusForbidden {
			t.Fatalf("%s of a suspended org = %d, want 403", role, got)
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	c := e.dial(t, ctx, e.mintAV(t, "u-ok", "o-fine", "s", 1, "member"))
	_ = c.Close(websocket.StatusNormalClosure, "")
}

func TestSuspensionAnnouncementClosesEveryOrgSocketAtOnceAndSparesOthers(t *testing.T) {
	e := newAuthzEnv(t)
	rootCtx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go e.auth.verifier.Guard().WatchOrgs(rootCtx, func(org string, suspended bool) {
		if suspended {
			e.hub.CloseOrg(org)
		}
	})
	ctx, c2 := context.WithTimeout(context.Background(), 10*time.Second)
	defer c2()
	a1 := e.dial(t, ctx, e.mintAV(t, "u-a1", "o-A", "s1", 1, "member"))
	a2 := e.dial(t, ctx, e.mintAV(t, "u-a2", "o-A", "s2", 1, "org_admin"))
	b := e.dial(t, ctx, e.mintAV(t, "u-b", "o-B", "s3", 1, "member"))
	time.Sleep(200 * time.Millisecond) // let the watcher subscribe

	e.suspendOrg(t, "o-A") // key first, announcement second (as the publisher does)
	e.rdb.Publish(context.Background(), authzver.OrgChannel, "o-A:1")

	if !closedWithin(a1, 3*time.Second) || !closedWithin(a2, 3*time.Second) {
		t.Fatal("a socket of the suspended organization stayed open")
	}
	if closedWithin(b, 500*time.Millisecond) {
		t.Fatal("another organization's socket was closed")
	}
	if got := e.handshakeStatus(e.mintAV(t, "u-a1", "o-A", "s1", 1, "member")); got != http.StatusForbidden {
		t.Fatalf("reconnect while suspended = %d, want 403", got)
	}
	// restored: the same kind of token connects again
	e.rdb.Del(context.Background(), authzver.OrgKeyPrefix+"o-A")
	again := e.dial(t, ctx, e.mintAV(t, "u-a1", "o-A", "s1", 1, "member"))
	_ = again.Close(websocket.StatusNormalClosure, "")
	_ = b.Close(websocket.StatusNormalClosure, "")
}

func TestPingTickClosesASuspendedOrgsSocketEvenIfTheAnnouncementWasMissed(t *testing.T) {
	old := pingInterval
	pingInterval = 100 * time.Millisecond
	t.Cleanup(func() { pingInterval = old })
	e := newAuthzEnv(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := e.dial(t, ctx, e.mintAV(t, "u-tick2", "o-T", "s", 1, "member"))
	e.suspendOrg(t, "o-T") // no announcement at all
	if !closedWithin(c, 3*time.Second) {
		t.Fatal("ping tick did not close the suspended organization's socket")
	}
}
