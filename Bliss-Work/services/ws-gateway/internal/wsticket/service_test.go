// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM).
//
// Service-level tests over an in-memory Store with failure injection. They prove
// the service's logic and ORDER of checks; they do not prove Redis atomicity —
// that is store_redis_test.go (needs a real Redis).
package wsticket

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"log/slog"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/task-board/shared-authzver"
	"github.com/task-board/ws-gateway/internal/auth"
)

const (
	goodJWT   = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ1MSJ9.c2lnbmF0dXJl" // looks like a JWT so leak checks are meaningful
	webOrigin = "https://app.example.test"
)

type memStore struct {
	mu      sync.Mutex
	kv      map[string]string
	ip      map[string]int64
	user    map[string]int64
	out     map[string]map[string]int64
	revoked map[string]bool
	fail    map[string]error // op name -> injected error
	takes   atomic.Int64
}

func newMemStore() *memStore {
	return &memStore{kv: map[string]string{}, ip: map[string]int64{}, user: map[string]int64{},
		out: map[string]map[string]int64{}, revoked: map[string]bool{}, fail: map[string]error{}}
}

func (m *memStore) CountIP(_ context.Context, h string, _ time.Duration) (int64, time.Duration, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.fail["CountIP"]; err != nil {
		return 0, 0, err
	}
	m.ip[h]++
	return m.ip[h], 30 * time.Second, nil
}

func (m *memStore) Reserve(_ context.Context, p ReserveParams) (ReserveResult, time.Duration, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.fail["Reserve"]; err != nil {
		return 0, 0, err
	}
	m.user[p.UserHash]++
	if m.user[p.UserHash] > int64(p.Limit) {
		return ReserveRateLimited, 20 * time.Second, nil
	}
	set := m.out[p.UserHash]
	if set == nil {
		set = map[string]int64{}
		m.out[p.UserHash] = set
	}
	for k, exp := range set {
		if exp <= p.Now.UnixMilli() {
			delete(set, k)
		}
	}
	if len(set) >= p.MaxOutstanding {
		return ReserveCapReached, 5 * time.Second, nil
	}
	set[p.Member] = p.ExpireAt.UnixMilli()
	return ReserveOK, 0, nil
}

func (m *memStore) Put(_ context.Context, h, env string, _ time.Duration) (bool, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.fail["Put"]; err != nil {
		return false, err
	}
	if _, exists := m.kv[h]; exists {
		return false, nil
	}
	m.kv[h] = env
	return true, nil
}

func (m *memStore) Release(_ context.Context, u, member string) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.fail["Release"]; err != nil {
		return err
	}
	delete(m.out[u], member)
	return nil
}

func (m *memStore) Take(_ context.Context, h string) (string, bool, error) {
	m.takes.Add(1)
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.fail["Take"]; err != nil {
		return "", false, err
	}
	v, ok := m.kv[h]
	delete(m.kv, h)
	return v, ok, nil
}

func (m *memStore) IsRevoked(_ context.Context, h string) (bool, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.fail["IsRevoked"]; err != nil {
		return false, err
	}
	return m.revoked[h], nil
}

func (m *memStore) MarkRevoked(_ context.Context, h string) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	m.revoked[h] = true
	return nil
}

func (m *memStore) outstanding(userID string) int {
	m.mu.Lock()
	defer m.mu.Unlock()
	return len(m.out[sha256Hex(userID)])
}

type verdict struct {
	claims *auth.Claims
	err    error
}

type fakeVerifier struct {
	mu    sync.Mutex
	m     map[string]verdict
	calls atomic.Int64
	meths []string
}

func (f *fakeVerifier) VerifyFor(_ context.Context, token, method string) (*auth.Claims, error) {
	f.calls.Add(1)
	f.mu.Lock()
	defer f.mu.Unlock()
	f.meths = append(f.meths, method)
	v, ok := f.m[token]
	if !ok {
		return nil, errors.New("parse/verify token: bad signature")
	}
	if v.err != nil {
		return nil, v.err
	}
	c := *v.claims
	return &c, nil
}

type fixture struct {
	svc   *Service
	st    *memStore
	ver   *fakeVerifier
	logs  *bytes.Buffer
	now   time.Time
	keyB  string
	cfg   Config
	t     *testing.T
	nowMu sync.Mutex
}

func newFixture(t *testing.T, mut ...func(*Config)) *fixture {
	t.Helper()
	keyB := base64.StdEncoding.EncodeToString([]byte(strings.Repeat("K", 32)))
	kr, err := ParseKeys("k1:" + keyB)
	if err != nil {
		t.Fatal(err)
	}
	cfg := Config{Keys: kr, TTL: 30 * time.Second, RateUserPerMin: 100, RateIPPerMin: 100, MaxOutstanding: 5, AllowQueryToken: true, TrustedProxyHops: 1}
	for _, f := range mut {
		f(&cfg)
	}
	f := &fixture{
		st: newMemStore(), logs: &bytes.Buffer{}, now: time.Unix(1_700_000_000, 0), keyB: keyB, cfg: cfg, t: t,
		ver: &fakeVerifier{m: map[string]verdict{goodJWT: {claims: &auth.Claims{UserID: "u1", OrgID: "o1", SessionID: "s1"}}}},
	}
	allowed := func(o string) bool { return o == webOrigin || o == "null" || strings.HasPrefix(o, "file://") }
	f.svc = NewService(cfg, f.st, f.ver, allowed, slog.New(slog.NewTextHandler(f.logs, nil)))
	f.svc.now = func() time.Time { f.nowMu.Lock(); defer f.nowMu.Unlock(); return f.now }
	return f
}

func (f *fixture) advance(d time.Duration) { f.nowMu.Lock(); f.now = f.now.Add(d); f.nowMu.Unlock() }

func (f *fixture) mint(origin string) (*MintOutput, *MintFailure) {
	return f.svc.Mint(context.Background(), MintInput{Bearer: goodJWT, Origin: origin, ClientIP: "203.0.113.7"})
}

func (f *fixture) mustMint(origin string) string {
	f.t.Helper()
	out, fail := f.mint(origin)
	if fail != nil {
		f.t.Fatalf("mint failed: %+v", fail)
	}
	return out.Ticket
}

// ── Mint ─────────────────────────────────────────────────────────────────────

func TestMint_Success(t *testing.T) {
	f := newFixture(t)
	out, fail := f.mint(webOrigin)
	if fail != nil {
		t.Fatalf("fail: %+v", fail)
	}
	if !ValidTicket(out.Ticket) || out.ExpiresIn != 30 {
		t.Fatalf("bad output %+v", out)
	}
	if got := f.ver.meths[len(f.ver.meths)-1]; got != "GET" {
		t.Fatalf("mint must verify with GET semantics, got %s", got)
	}
	env, ok, _ := f.st.Take(context.Background(), TicketHash(out.Ticket))
	if !ok {
		t.Fatal("record not stored under the hashed key")
	}
	rec, err := f.cfg.Keys.Open(out.Ticket, env)
	if err != nil {
		t.Fatal(err)
	}
	if rec.JWT != goodJWT || rec.Sub != "u1" || rec.Org != "o1" || rec.SID != "s1" || rec.Origin != webOrigin || rec.IAT != f.now.Unix() || rec.Purpose != "ws" || rec.V != 1 {
		t.Fatalf("record wrong: %+v", rec)
	}
	for k := range f.st.kv {
		if strings.Contains(k, out.Ticket) {
			t.Fatal("raw ticket must never be a Redis key")
		}
	}
}

func TestMint_Failures(t *testing.T) {
	type tc struct {
		name       string
		prep       func(f *fixture)
		in         MintInput
		wantStatus int
		wantSlug   string
	}
	good := MintInput{Bearer: goodJWT, Origin: webOrigin, ClientIP: "203.0.113.7"}
	with := func(m func(*MintInput)) MintInput { in := good; m(&in); return in }
	cases := []tc{
		{"missing origin", nil, with(func(i *MintInput) { i.Origin = "" }), 403, "forbidden"},
		{"disallowed origin", nil, with(func(i *MintInput) { i.Origin = "https://evil.example" }), 403, "forbidden"},
		{"malformed origin", nil, with(func(i *MintInput) { i.Origin = "https://h/path" }), 403, "forbidden"},
		{"missing bearer", nil, with(func(i *MintInput) { i.Bearer = "" }), 401, "unauthorized"},
		{"oversize bearer", nil, with(func(i *MintInput) { i.Bearer = strings.Repeat("a", maxJWTLen+1) }), 401, "unauthorized"},
		{"invalid jwt", nil, with(func(i *MintInput) { i.Bearer = "not.a.jwt" }), 401, "unauthorized"},
		{"expired jwt", func(f *fixture) {
			f.ver.m[goodJWT] = verdict{err: errors.New("parse/verify token: exp not satisfied")}
		}, good, 401, "unauthorized"},
		{"org suspended", func(f *fixture) { f.ver.m[goodJWT] = verdict{err: authzver.ErrOrgSuspended} }, good, 403, "forbidden"},
		{"authz unavailable", func(f *fixture) { f.ver.m[goodJWT] = verdict{err: authzver.ErrUnavailable} }, good, 503, "unavailable"},
		{"revoked session", func(f *fixture) { f.st.revoked[SIDHash("s1")] = true }, good, 401, "unauthorized"},
		{"redis down (ip counter)", func(f *fixture) { f.st.fail["CountIP"] = errors.New("boom") }, good, 503, "unavailable"},
		{"redis down (revoke check)", func(f *fixture) { f.st.fail["IsRevoked"] = errors.New("boom") }, good, 503, "unavailable"},
		{"redis down (reserve)", func(f *fixture) { f.st.fail["Reserve"] = errors.New("boom") }, good, 503, "unavailable"},
		{"redis down (put)", func(f *fixture) { f.st.fail["Put"] = errors.New("boom") }, good, 503, "unavailable"},
	}
	for _, c := range cases {
		f := newFixture(t)
		if c.prep != nil {
			c.prep(f)
		}
		out, fail := f.svc.Mint(context.Background(), c.in)
		if out != nil || fail == nil || fail.Status != c.wantStatus || fail.Slug != c.wantSlug {
			t.Errorf("%s: out=%v fail=%+v want %d/%s", c.name, out, fail, c.wantStatus, c.wantSlug)
		}
	}
}

func TestMint_PutFailureReleasesReservation(t *testing.T) {
	f := newFixture(t)
	f.st.fail["Put"] = errors.New("boom")
	if _, fail := f.mint(webOrigin); fail == nil {
		t.Fatal("want failure")
	}
	if n := f.st.outstanding("u1"); n != 0 {
		t.Fatalf("reservation leaked after Put failure: %d", n)
	}
}

func TestMint_Disabled(t *testing.T) {
	f := newFixture(t, func(c *Config) { c.Keys = nil })
	if _, fail := f.mint(webOrigin); fail == nil || fail.Status != 404 || fail.Slug != "not_found" {
		t.Fatalf("disabled must answer 404 not_found, got %+v", fail)
	}
	var nilSvc *Service
	if nilSvc.Enabled() {
		t.Fatal("nil service must be disabled")
	}
}

func TestMint_PerIPLimitIsCheckedBeforeAuthentication(t *testing.T) {
	f := newFixture(t, func(c *Config) { c.RateIPPerMin = 2 })
	bad := MintInput{Bearer: "garbage", Origin: webOrigin, ClientIP: "198.51.100.1"}
	for i := 0; i < 2; i++ {
		if _, fail := f.svc.Mint(context.Background(), bad); fail == nil || fail.Status != 401 {
			t.Fatalf("attempt %d: %+v", i, fail)
		}
	}
	before := f.ver.calls.Load()
	_, fail := f.svc.Mint(context.Background(), bad)
	if fail == nil || fail.Status != 429 || fail.RetryAfter < time.Second {
		t.Fatalf("want 429 with Retry-After, got %+v", fail)
	}
	if f.ver.calls.Load() != before {
		t.Fatal("rate-limited request must not reach JWT verification")
	}
	// A different IP is unaffected.
	other := bad
	other.ClientIP = "198.51.100.2"
	if _, fail := f.svc.Mint(context.Background(), other); fail == nil || fail.Status != 401 {
		t.Fatalf("other IP should reach auth: %+v", fail)
	}
}

func TestMint_PerUserLimit(t *testing.T) {
	f := newFixture(t, func(c *Config) { c.RateUserPerMin = 3; c.MaxOutstanding = 50 })
	for i := 0; i < 3; i++ {
		f.mustMint(webOrigin)
	}
	_, fail := f.mint(webOrigin)
	if fail == nil || fail.Status != 429 || fail.Slug != "rate_limited" || fail.RetryAfter < time.Second {
		t.Fatalf("4th mint: %+v", fail)
	}
}

func TestMint_OutstandingCapAndRelease(t *testing.T) {
	f := newFixture(t, func(c *Config) { c.MaxOutstanding = 2 })
	t1 := f.mustMint(webOrigin)
	f.mustMint(webOrigin)
	if _, fail := f.mint(webOrigin); fail == nil || fail.Status != 429 {
		t.Fatalf("third outstanding ticket must be refused: %+v", fail)
	}
	// Consuming one frees a slot (design §5 "consume side cleanup").
	if _, cf := f.svc.Consume(context.Background(), t1, webOrigin); cf != nil {
		t.Fatalf("consume: %+v", cf)
	}
	f.mustMint(webOrigin)
	// Expiry frees slots too: advance past the TTL; the memStore prunes by score like the Lua script.
	f.advance(31 * time.Second)
	f.mustMint(webOrigin)
}

// ── Consume ──────────────────────────────────────────────────────────────────

func TestConsume_Success_ThenReplayRejected(t *testing.T) {
	f := newFixture(t)
	tk := f.mustMint(webOrigin)
	claims, cf := f.svc.Consume(context.Background(), tk, webOrigin)
	if cf != nil || claims.UserID != "u1" || claims.OrgID != "o1" || claims.SessionID != "s1" {
		t.Fatalf("consume: %+v %+v", claims, cf)
	}
	if n := f.st.outstanding("u1"); n != 0 {
		t.Fatalf("outstanding should be released, got %d", n)
	}
	if _, cf := f.svc.Consume(context.Background(), tk, webOrigin); cf == nil || cf.Status != 401 || cf.Result != "expired_or_used" {
		t.Fatalf("replay must be refused: %+v", cf)
	}
}

func TestConsume_UnknownAndMalformed(t *testing.T) {
	f := newFixture(t)
	unknown, _ := NewTicket()
	if _, cf := f.svc.Consume(context.Background(), unknown, webOrigin); cf == nil || cf.Status != 401 || cf.Result != "expired_or_used" {
		t.Fatalf("unknown: %+v", cf)
	}
	before := f.st.takes.Load()
	for _, bad := range []string{"", "short", strings.Repeat("A", 44), strings.Repeat("!", 43)} {
		if _, cf := f.svc.Consume(context.Background(), bad, webOrigin); cf == nil || cf.Status != 401 || cf.Result != "invalid" {
			t.Fatalf("malformed %q: %+v", bad, cf)
		}
	}
	if f.st.takes.Load() != before {
		t.Fatal("malformed tickets must be rejected before touching Redis")
	}
}

func TestConsume_ExactlyOneOfManyConcurrent(t *testing.T) {
	f := newFixture(t)
	tk := f.mustMint(webOrigin)
	var ok atomic.Int64
	var wg sync.WaitGroup
	for i := 0; i < 100; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, cf := f.svc.Consume(context.Background(), tk, webOrigin); cf == nil {
				ok.Add(1)
			}
		}()
	}
	wg.Wait()
	if ok.Load() != 1 {
		t.Fatalf("exactly one consumer may succeed, got %d", ok.Load())
	}
}

func TestConsume_FailureCases(t *testing.T) {
	type tc struct {
		name       string
		mintOrigin string
		prep       func(f *fixture, tk string)
		upgradeOri string
		status     int
		result     string
	}
	cases := []tc{
		{"origin mismatch (web vs desktop)", webOrigin, nil, "null", 401, "origin"},
		{"origin mismatch (other web origin)", webOrigin, nil, "https://other.example.test", 401, "origin"},
		{"desktop classes interchange", "file://", nil, "null", 0, ""}, // success
		{"web origin case/port normalised", webOrigin, nil, "HTTPS://APP.EXAMPLE.TEST:443", 0, ""},
		{"stored jwt no longer valid", webOrigin, func(f *fixture, _ string) { f.ver.m[goodJWT] = verdict{err: errors.New("exp")} }, webOrigin, 401, "jwt_invalid"},
		{"org suspended at consume", webOrigin, func(f *fixture, _ string) { f.ver.m[goodJWT] = verdict{err: authzver.ErrOrgSuspended} }, webOrigin, 403, "jwt_invalid"},
		{"authz unavailable at consume", webOrigin, func(f *fixture, _ string) { f.ver.m[goodJWT] = verdict{err: authzver.ErrUnavailable} }, webOrigin, 503, "redis_error"},
		{"session revoked after mint", webOrigin, func(f *fixture, _ string) { f.st.revoked[SIDHash("s1")] = true }, webOrigin, 401, "jwt_invalid"},
		{"identity mismatch (org)", webOrigin, func(f *fixture, _ string) {
			f.ver.m[goodJWT] = verdict{claims: &auth.Claims{UserID: "u1", OrgID: "OTHER", SessionID: "s1"}}
		}, webOrigin, 401, "jwt_invalid"},
		{"identity mismatch (user)", webOrigin, func(f *fixture, _ string) {
			f.ver.m[goodJWT] = verdict{claims: &auth.Claims{UserID: "u2", OrgID: "o1", SessionID: "s1"}}
		}, webOrigin, 401, "jwt_invalid"},
		{"identity mismatch (session)", webOrigin, func(f *fixture, _ string) {
			f.ver.m[goodJWT] = verdict{claims: &auth.Claims{UserID: "u1", OrgID: "o1", SessionID: "s2"}}
		}, webOrigin, 401, "jwt_invalid"},
		{"record too old", webOrigin, func(f *fixture, _ string) { f.advance(66 * time.Second) }, webOrigin, 401, "invalid"},
		{"record from the future", webOrigin, func(f *fixture, _ string) { f.advance(-10 * time.Second) }, webOrigin, 401, "invalid"},
		{"corrupted envelope", webOrigin, func(f *fixture, tk string) {
			h := TicketHash(tk)
			env := f.st.kv[h]
			f.st.kv[h] = env[:len(env)-3] + "AAA" // damages the GCM tag
		}, webOrigin, 401, "invalid"},
		{"redis down at consume", webOrigin, func(f *fixture, _ string) { f.st.fail["Take"] = errors.New("boom") }, webOrigin, 503, "redis_error"},
		{"redis down at revoke check", webOrigin, func(f *fixture, _ string) { f.st.fail["IsRevoked"] = errors.New("boom") }, webOrigin, 503, "redis_error"},
	}
	for _, c := range cases {
		f := newFixture(t)
		tk := f.mustMint(c.mintOrigin)
		if c.prep != nil {
			c.prep(f, tk)
		}
		claims, cf := f.svc.Consume(context.Background(), tk, c.upgradeOri)
		if c.status == 0 {
			if cf != nil || claims == nil {
				t.Errorf("%s: want success, got %+v", c.name, cf)
			}
			continue
		}
		if claims != nil || cf == nil || cf.Status != c.status || cf.Result != c.result {
			t.Errorf("%s: claims=%v cf=%+v want %d/%s", c.name, claims, cf, c.status, c.result)
		}
	}
}

// Records the Seal path refuses to create are crafted by hand: authenticated and
// well-formed, but with the wrong purpose / version / unknown key.
func TestConsume_AuthenticRecordsThatMustStillBeRefused(t *testing.T) {
	for name, plaintextMut := range map[string]func(r map[string]any){
		"wrong purpose":       func(r map[string]any) { r["purpose"] = "api" },
		"unsupported version": func(r map[string]any) { r["v"] = 2 },
		"missing sub":         func(r map[string]any) { delete(r, "sub") },
		"sub is a number":     func(r map[string]any) { r["sub"] = 5 },
	} {
		f := newFixture(t)
		tk, _ := NewTicket()
		rec := map[string]any{"v": 1, "purpose": "ws", "jwt": goodJWT, "sub": "u1", "org": "o1", "sid": "s1", "origin": webOrigin, "iat": f.now.Unix()}
		plaintextMut(rec)
		f.st.kv[TicketHash(tk)] = sealRaw(t, f.cfg.Keys, "k1", tk, rec)
		if _, cf := f.svc.Consume(context.Background(), tk, webOrigin); cf == nil || cf.Result != "invalid" {
			t.Errorf("%s: %+v", name, cf)
		}
	}
	// Key id unknown to this gateway (rotation not yet propagated, or forged).
	f := newFixture(t)
	tk, _ := NewTicket()
	other, _ := ParseKeys("k9:" + base64.StdEncoding.EncodeToString([]byte(strings.Repeat("Z", 32))))
	rec := map[string]any{"v": 1, "purpose": "ws", "jwt": goodJWT, "sub": "u1", "org": "o1", "sid": "s1", "origin": webOrigin, "iat": f.now.Unix()}
	f.st.kv[TicketHash(tk)] = sealRaw(t, other, "k9", tk, rec)
	if _, cf := f.svc.Consume(context.Background(), tk, webOrigin); cf == nil || cf.Result != "invalid" {
		t.Errorf("unknown key id: %+v", cf)
	}
}

func TestConsume_DisabledService(t *testing.T) {
	f := newFixture(t, func(c *Config) { c.Keys = nil })
	tk, _ := NewTicket()
	if _, cf := f.svc.Consume(context.Background(), tk, webOrigin); cf == nil || cf.Status != 401 {
		t.Fatalf("%+v", cf)
	}
	var nilSvc *Service
	if _, cf := nilSvc.Consume(context.Background(), tk, webOrigin); cf == nil || cf.Status != 401 {
		t.Fatalf("nil service must fail closed: %+v", cf)
	}
}

func TestMarkSessionRevoked(t *testing.T) {
	f := newFixture(t)
	if err := f.svc.MarkSessionRevoked(context.Background(), "s1"); err != nil {
		t.Fatal(err)
	}
	if _, fail := f.mint(webOrigin); fail == nil || fail.Status != 401 {
		t.Fatalf("mint for a revoked session must be refused: %+v", fail)
	}
	if err := f.svc.MarkSessionRevoked(context.Background(), ""); err != nil {
		t.Fatal("empty sid is a no-op")
	}
}

// ── No credential in logs ────────────────────────────────────────────────────

func TestNoCredentialsInLogs(t *testing.T) {
	f := newFixture(t)
	ctx := context.Background()
	tk := f.mustMint(webOrigin)
	_, _ = f.svc.Consume(ctx, tk, webOrigin)    // ok
	_, _ = f.svc.Consume(ctx, tk, webOrigin)    // replay
	_, _ = f.svc.Consume(ctx, "bad", webOrigin) // malformed
	other := f.mustMint(webOrigin)
	_, _ = f.svc.Consume(ctx, other, "null") // origin mismatch
	third := f.mustMint(webOrigin)
	// From here the verifier returns an error that ECHOES the token, as a JWT
	// library's parse error can. Nothing of it may reach our logs.
	f.ver.m[goodJWT] = verdict{err: errors.New("parse/verify token: " + goodJWT)}
	_, _ = f.svc.Consume(ctx, third, webOrigin)
	_, _ = f.svc.Mint(ctx, MintInput{Bearer: goodJWT, Origin: webOrigin, ClientIP: "203.0.113.7"})

	logs := f.logs.String()
	for _, secret := range []string{goodJWT, "eyJ", tk, other, third, f.keyB, "Bearer", "Authorization", `"sub"`} {
		if strings.Contains(logs, secret) {
			t.Errorf("log output contains a credential or record fragment (%.12s...)", secret)
		}
	}
	if !strings.Contains(logs, "outcome=") {
		t.Error("expected outcome-slug log lines")
	}
}

// sealRaw encrypts an arbitrary plaintext exactly like Seal (same AAD, same
// layout) so tests can create authentic-but-invalid records Seal refuses to make.
func sealRaw(t *testing.T, kr *Keyring, kid, ticket string, rec map[string]any) string {
	t.Helper()
	pt, err := json.Marshal(rec)
	if err != nil {
		t.Fatal(err)
	}
	aead, err := gcmFor(kr.keys[kid])
	if err != nil {
		t.Fatal(err)
	}
	nonce := make([]byte, nonceLen)
	if _, err := rand.Read(nonce); err != nil {
		t.Fatal(err)
	}
	ct := aead.Seal(nil, nonce, pt, aadFor(kid, TicketHash(ticket)))
	return "v1." + kid + "." + b64.EncodeToString(nonce) + "." + b64.EncodeToString(ct)
}
