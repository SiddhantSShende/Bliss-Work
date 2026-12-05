// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM).
//
// End-to-end tests of POST /ws-ticket and `GET /ws?ticket=` over the existing
// harness (real hub, real JWT verification against a local JWKS, real Redis —
// skipped, NOT passed, when Redis is unreachable).
package server

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/wsticket"
)

const e2eOrigin = "http://localhost:5173"

func ticketCfg(t *testing.T, mut ...func(*wsticket.Config)) wsticket.Config {
	t.Helper()
	kr, err := wsticket.ParseKeys("k1:" + base64.StdEncoding.EncodeToString([]byte(strings.Repeat("E", 32))))
	if err != nil {
		t.Fatal(err)
	}
	cfg := wsticket.Config{
		Keys: kr, TTL: 30 * time.Second, RateUserPerMin: 100, RateIPPerMin: 1000,
		MaxOutstanding: 50, AllowQueryToken: true, TrustedProxyHops: 0,
	}
	for _, m := range mut {
		m(&cfg)
	}
	return cfg
}

func enableTickets(ts *testServer, cfg wsticket.Config) {
	ts.srv.EnableTickets(cfg, wsticket.NewRedisStore(ts.srv.store.Client()))
}

type mintResult struct {
	status int
	header http.Header
	body   map[string]any
	raw    string
}

func (ts *testServer) mintTicket(t *testing.T, bearer, origin string) mintResult {
	t.Helper()
	req, _ := http.NewRequest(http.MethodPost, ts.ts.URL+"/ws-ticket", nil)
	if bearer != "" {
		req.Header.Set("Authorization", "Bearer "+bearer)
	}
	if origin != "" {
		req.Header.Set("Origin", origin)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("mint request: %v", err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	var body map[string]any
	_ = json.Unmarshal(raw, &body)
	return mintResult{status: resp.StatusCode, header: resp.Header, body: body, raw: string(raw)}
}

func (ts *testServer) mustTicket(t *testing.T, bearer, origin string) string {
	t.Helper()
	r := ts.mintTicket(t, bearer, origin)
	if r.status != 200 {
		t.Fatalf("mint status %d body %s", r.status, r.raw)
	}
	return r.body["ticket"].(string)
}

func (ts *testServer) dialURL(t *testing.T, rawQuery, origin string, hdr http.Header) (*websocket.Conn, int, error) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	h := http.Header{}
	for k, v := range hdr {
		h[k] = v
	}
	if origin != "" {
		h.Set("Origin", origin)
	}
	c, resp, err := websocket.Dial(ctx, ts.wsURL()+rawQuery, &websocket.DialOptions{HTTPHeader: h})
	status := 0
	if resp != nil {
		status = resp.StatusCode
	}
	return c, status, err
}

func closeConn(c *websocket.Conn) {
	if c != nil {
		_ = c.Close(websocket.StatusNormalClosure, "")
	}
}

func TestWSTicket_MintAndConnect(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)

	r := ts.mintTicket(t, jwt, e2eOrigin)
	if r.status != 200 {
		t.Fatalf("status %d: %s", r.status, r.raw)
	}
	if r.header.Get("Cache-Control") != "no-store" || !strings.HasPrefix(r.header.Get("Content-Type"), "application/json") {
		t.Fatalf("headers: %v", r.header)
	}
	ticket, _ := r.body["ticket"].(string)
	if !wsticket.ValidTicket(ticket) || r.body["expires_in"] != float64(30) || r.body["v"] != float64(1) {
		t.Fatalf("body: %s", r.raw)
	}
	if strings.Contains(r.raw, jwt) {
		t.Fatal("the response must never echo the JWT")
	}

	// The WebSocket URL contains the ticket and NOT the access token.
	query := "?ticket=" + ticket
	if strings.Contains(query, jwt) {
		t.Fatal("test bug")
	}
	c, status, err := ts.dialURL(t, query, e2eOrigin, nil)
	if err != nil {
		t.Fatalf("dial with ticket: status=%d err=%v", status, err)
	}
	closeConn(c)
}

func TestWSTicket_SingleUse(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)
	ticket := ts.mustTicket(t, jwt, e2eOrigin)

	c, _, err := ts.dialURL(t, "?ticket="+ticket, e2eOrigin, nil)
	if err != nil {
		t.Fatalf("first use: %v", err)
	}
	defer closeConn(c)
	if _, status, err := ts.dialURL(t, "?ticket="+ticket, e2eOrigin, nil); err == nil || status != http.StatusUnauthorized {
		t.Fatalf("replay must be 401, got status=%d err=%v", status, err)
	}
}

func TestWSTicket_OriginBinding(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)

	// Minted for a web origin, presented from the desktop class: refused (401, and consumed).
	ticket := ts.mustTicket(t, jwt, e2eOrigin)
	if _, status, err := ts.dialURL(t, "?ticket="+ticket, "null", nil); err == nil || status != http.StatusUnauthorized {
		t.Fatalf("origin mismatch must be 401, got %d %v", status, err)
	}
	if _, status, err := ts.dialURL(t, "?ticket="+ticket, e2eOrigin, nil); err == nil || status != http.StatusUnauthorized {
		t.Fatalf("a ticket refused for an origin mismatch stays consumed, got %d %v", status, err)
	}

	// Desktop literal classes interchange (file:// minted, null presented).
	dt := ts.mustTicket(t, jwt, "file://")
	c, _, err := ts.dialURL(t, "?ticket="+dt, "null", nil)
	if err != nil {
		t.Fatalf("desktop class: %v", err)
	}
	closeConn(c)

	// Disallowed origin: 403 at mint and at upgrade.
	if r := ts.mintTicket(t, jwt, "https://evil.example"); r.status != 403 {
		t.Fatalf("mint disallowed origin: %d", r.status)
	}
	if r := ts.mintTicket(t, jwt, ""); r.status != 403 {
		t.Fatalf("mint missing origin: %d", r.status)
	}
	good := ts.mustTicket(t, jwt, e2eOrigin)
	if _, status, err := ts.dialURL(t, "?ticket="+good, "https://evil.example", nil); err == nil || status != http.StatusForbidden {
		t.Fatalf("upgrade disallowed origin: %d %v", status, err)
	}
}

func TestWSTicket_MintAuthFailures(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)
	expired := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), -time.Minute)

	for name, bearer := range map[string]string{"missing": "", "garbage": "not.a.jwt", "expired": expired} {
		r := ts.mintTicket(t, bearer, e2eOrigin)
		if r.status != 401 || r.body["error"] != "unauthorized" {
			t.Errorf("%s: %d %s", name, r.status, r.raw)
		}
	}

	// The credential is accepted from the Authorization header ONLY — never from the URL.
	req, _ := http.NewRequest(http.MethodPost, ts.ts.URL+"/ws-ticket?token="+jwt, nil)
	req.Header.Set("Origin", e2eOrigin)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != 401 {
		t.Fatalf("a query-string token must not mint a ticket, got %d", resp.StatusCode)
	}

	// Method.
	get, _ := http.NewRequest(http.MethodGet, ts.ts.URL+"/ws-ticket", nil)
	resp, err = http.DefaultClient.Do(get)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != 405 || resp.Header.Get("Allow") != "POST" {
		t.Fatalf("GET: %d %v", resp.StatusCode, resp.Header)
	}
}

func TestWSTicket_NoDowngradeWithinARequest(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)

	// A bad ticket next to a perfectly good legacy token must NOT fall back to the token.
	if _, status, err := ts.dialURL(t, "?ticket="+strings.Repeat("A", 43)+"&token="+jwt, e2eOrigin, nil); err == nil || status != http.StatusUnauthorized {
		t.Fatalf("bad ticket + good token must be 401, got %d %v", status, err)
	}
	// A good ticket is not affected by a garbage token parameter.
	tk := ts.mustTicket(t, jwt, e2eOrigin)
	c, _, err := ts.dialURL(t, "?ticket="+tk+"&token=garbage", e2eOrigin, nil)
	if err != nil {
		t.Fatalf("ticket path must ignore token: %v", err)
	}
	closeConn(c)
}

func TestWSTicket_DisabledWithoutKeys(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t, func(c *wsticket.Config) { c.Keys = nil }))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)
	if r := ts.mintTicket(t, jwt, e2eOrigin); r.status != 404 {
		t.Fatalf("disabled mint: %d %s", r.status, r.raw)
	}
	if _, status, err := ts.dialURL(t, "?ticket="+strings.Repeat("A", 43), e2eOrigin, nil); err == nil || status != http.StatusUnauthorized {
		t.Fatalf("ticket dial while disabled: %d %v", status, err)
	}
	// Legacy still works (migration safety).
	c, _, err := ts.dialURL(t, "?token="+jwt, e2eOrigin, nil)
	if err != nil {
		t.Fatalf("legacy while tickets disabled: %v", err)
	}
	closeConn(c)
}

func TestWSTicket_LegacyQueryTokenCutoff(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t, func(c *wsticket.Config) { c.AllowQueryToken = false }))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)

	if _, status, err := ts.dialURL(t, "?token="+jwt, e2eOrigin, nil); err == nil || status != http.StatusUnauthorized {
		t.Fatalf("?token= after cutoff must be 401, got %d %v", status, err)
	}
	// The Authorization header is not a URL credential and stays valid.
	c, _, err := ts.dialURL(t, "", e2eOrigin, http.Header{"Authorization": {"Bearer " + jwt}})
	if err != nil {
		t.Fatalf("header auth after cutoff: %v", err)
	}
	closeConn(c)
	// Tickets keep working.
	tk := ts.mustTicket(t, jwt, e2eOrigin)
	c, _, err = ts.dialURL(t, "?ticket="+tk, e2eOrigin, nil)
	if err != nil {
		t.Fatalf("ticket after cutoff: %v", err)
	}
	closeConn(c)
}

func TestWSTicket_RateLimitAndOutstandingCap(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t, func(c *wsticket.Config) { c.RateUserPerMin = 3; c.MaxOutstanding = 50 }))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)
	for i := 0; i < 3; i++ {
		ts.mustTicket(t, jwt, e2eOrigin)
	}
	r := ts.mintTicket(t, jwt, e2eOrigin)
	secs, err := strconv.Atoi(r.header.Get("Retry-After"))
	if r.status != 429 || r.body["error"] != "rate_limited" || err != nil || secs < 1 {
		t.Fatalf("4th mint: %d %s Retry-After=%q", r.status, r.raw, r.header.Get("Retry-After"))
	}

	ts2 := newTestServer(t, context.Background())
	enableTickets(ts2, ticketCfg(t, func(c *wsticket.Config) { c.MaxOutstanding = 2 }))
	jwt2 := ts2.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)
	ts2.mustTicket(t, jwt2, e2eOrigin)
	ts2.mustTicket(t, jwt2, e2eOrigin)
	if r := ts2.mintTicket(t, jwt2, e2eOrigin); r.status != 429 {
		t.Fatalf("third outstanding ticket: %d %s", r.status, r.raw)
	}
}

func TestWSTicket_RevokedSession(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t))
	sid := uuid.NewString()
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), sid, time.Minute)
	tk := ts.mustTicket(t, jwt, e2eOrigin)

	if err := wsticket.NewRedisStore(ts.srv.store.Client()).MarkRevoked(context.Background(), wsticket.SIDHash(sid)); err != nil {
		t.Fatal(err)
	}
	if _, status, err := ts.dialURL(t, "?ticket="+tk, e2eOrigin, nil); err == nil || status != http.StatusUnauthorized {
		t.Fatalf("a ticket for a session revoked after minting must be refused, got %d %v", status, err)
	}
	if r := ts.mintTicket(t, jwt, e2eOrigin); r.status != 401 {
		t.Fatalf("mint for a revoked session: %d", r.status)
	}
}

func TestWSTicket_ConcurrentUpgradesExactlyOneSucceeds(t *testing.T) {
	ts := newTestServer(t, context.Background())
	enableTickets(ts, ticketCfg(t))
	jwt := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)
	tk := ts.mustTicket(t, jwt, e2eOrigin)

	var ok atomic.Int64
	var wg sync.WaitGroup
	for i := 0; i < 30; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			c, _, err := ts.dialURL(t, "?ticket="+tk, e2eOrigin, nil)
			if err == nil {
				ok.Add(1)
				closeConn(c)
			}
		}()
	}
	wg.Wait()
	if ok.Load() != 1 {
		t.Fatalf("exactly one of 30 concurrent upgrades may succeed, got %d", ok.Load())
	}
}

func TestWSTicket_NoCredentialsInGatewayLogs(t *testing.T) {
	st := newTestStore(t)
	ta := newTestAuth(t)
	var buf bytes.Buffer
	var mu sync.Mutex
	log := slog.New(slog.NewTextHandler(&lockedWriter{w: &buf, mu: &mu}, &slog.HandlerOptions{Level: slog.LevelDebug}))
	srv := New(Config{WebOrigin: e2eOrigin}, ta.verifier, hub.New(), st, nil, nil, nil, nil, "test-node", log, context.Background())
	hs := httptest.NewServer(srv.Handler())
	t.Cleanup(func() { ta.close(); hs.Close() })
	ts := &testServer{srv: srv, hub: nil, auth: ta, ts: hs}
	enableTickets(ts, ticketCfg(t))

	jwt := ta.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute)
	tk := ts.mustTicket(t, jwt, e2eOrigin)
	c, _, err := ts.dialURL(t, "?ticket="+tk, e2eOrigin, nil)
	if err != nil {
		t.Fatal(err)
	}
	closeConn(c)
	_, _, _ = ts.dialURL(t, "?ticket="+tk, e2eOrigin, nil)          // replay
	_, _, _ = ts.dialURL(t, "?ticket="+strings.Repeat("B", 43), "", nil) // unknown, no origin
	_ = ts.mintTicket(t, "garbage.jwt.value", e2eOrigin)             // failed mint

	mu.Lock()
	logs := buf.String()
	mu.Unlock()
	for _, secret := range []string{jwt, tk, "Bearer"} {
		if strings.Contains(logs, secret) {
			t.Errorf("gateway log contains a credential (%.10s...)", secret)
		}
	}
}

type lockedWriter struct {
	w  io.Writer
	mu *sync.Mutex
}

func (l *lockedWriter) Write(p []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.w.Write(p)
}
