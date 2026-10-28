package server

import (
	"context"
	"encoding/json"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"
)

// ── Pure decision logic: deterministic, controlled clock, no network ─────────

func TestRenewNudge_Due(t *testing.T) {
	exp := time.Date(2026, 10, 23, 12, 0, 0, 0, time.UTC)
	lead := 60 * time.Second

	t.Run("not before the lead window", func(t *testing.T) {
		var n renewNudge
		if n.due(exp.Add(-61*time.Second), exp, lead) {
			t.Fatal("asked to renew before the lead window opened")
		}
	})
	t.Run("asks inside the window, then up to maxRenewNudges times, then stops", func(t *testing.T) {
		var n renewNudge
		sent := 0
		for i := 0; i < 10; i++ {
			if n.due(exp.Add(-50*time.Second+time.Duration(i)*time.Second), exp, lead) {
				sent++
			}
		}
		if sent != maxRenewNudges {
			t.Fatalf("sent %d nudges for one expiry, want exactly %d", sent, maxRenewNudges)
		}
	})
	t.Run("never at or after expiry (the expiry close owns that)", func(t *testing.T) {
		var n renewNudge
		if n.due(exp, exp, lead) || n.due(exp.Add(time.Second), exp, lead) {
			t.Fatal("asked to renew an already-expired token")
		}
	})
	t.Run("a renewed token (later expiry) gets its own requests", func(t *testing.T) {
		var n renewNudge
		for i := 0; i < maxRenewNudges; i++ {
			n.due(exp.Add(-30*time.Second), exp, lead)
		}
		if n.due(exp.Add(-20*time.Second), exp, lead) {
			t.Fatal("budget for the first expiry was not enforced")
		}
		next := exp.Add(5 * time.Minute)
		if !n.due(next.Add(-30*time.Second), next, lead) {
			t.Fatal("the renewed token's expiry did not reset the nudge budget")
		}
	})
	t.Run("disabled when lead is zero", func(t *testing.T) {
		var n renewNudge
		if n.due(exp.Add(-10*time.Second), exp, 0) {
			t.Fatal("renewal requested while disabled")
		}
	})
}

func TestEffectiveRenewLead(t *testing.T) {
	if got := effectiveRenewLead(0); got != 0 {
		t.Errorf("0 must stay 0 (disabled), got %v", got)
	}
	if got := effectiveRenewLead(time.Second); got != 2*pingInterval {
		t.Errorf("a lead below two ping intervals can be missed; got %v, want %v", got, 2*pingInterval)
	}
	if got := effectiveRenewLead(90 * time.Second); got != 90*time.Second {
		t.Errorf("a generous lead must be kept, got %v", got)
	}
}

// ── Real sockets, real verifier, real Redis (skipped when unreachable) ───────

// JWT `exp` has one-second resolution, so these tests use whole-second lifetimes
// and windows wide enough that truncation (up to 1 s early) cannot change the outcome.

// fastTicks shortens the ping tick for the duration of a test.
func fastTicks(t *testing.T, d time.Duration) {
	t.Helper()
	old := pingInterval
	pingInterval = d
	t.Cleanup(func() { pingInterval = old })
}

func sendFrame(t *testing.T, ctx context.Context, c *websocket.Conn, v map[string]any) {
	t.Helper()
	b, _ := json.Marshal(v)
	if err := c.Write(ctx, websocket.MessageText, b); err != nil {
		t.Fatalf("write %v: %v", v["type"], err)
	}
}

// drain reads until the socket closes and returns every frame seen plus the
// close status (-1 if it did not close with a status).
func drain(t *testing.T, ctx context.Context, c *websocket.Conn) ([]map[string]any, websocket.StatusCode) {
	t.Helper()
	var frames []map[string]any
	for {
		_, data, err := c.Read(ctx)
		if err != nil {
			if ctx.Err() != nil {
				t.Fatalf("socket did not close before the deadline (frames so far: %v)", frames)
			}
			return frames, websocket.CloseStatus(err)
		}
		var f map[string]any
		if json.Unmarshal(data, &f) == nil {
			frames = append(frames, f)
		}
	}
}

func countType(frames []map[string]any, typ string) int {
	n := 0
	for _, f := range frames {
		if f["type"] == typ {
			n++
		}
	}
	return n
}

func assertAlive(t *testing.T, ctx context.Context, ts *testServer, c *websocket.Conn) {
	t.Helper()
	sendFrame(t, ctx, c, map[string]any{"type": "ping"})
	readUntil(t, ctx, c, "pong")
	if got := ts.hub.Count(); got != 1 {
		t.Fatalf("hub has %d connections, want the original 1 still registered", got)
	}
}

func TestAuthRenew_ServerAsksThenAcceptsAndKeepsSocketOpen(t *testing.T) {
	fastTicks(t, 40*time.Millisecond)
	ts := newTestServer(t, context.Background())
	ts.srv.cfg.TokenRenewLead = 1500 * time.Millisecond

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	user, org, sid := uuid.NewString(), uuid.NewString(), uuid.NewString()
	c := ts.dial(t, ctx, ts.auth.mint(t, user, org, sid, 3*time.Second))
	defer c.CloseNow()

	// Nothing is asked at first: the token is far from expiry.
	readUntil(t, ctx, c, "token.refresh.required")

	fresh := ts.auth.mint(t, user, org, sid, time.Minute)
	sendFrame(t, ctx, c, map[string]any{"type": "auth.renew", "token": fresh})
	ok := readUntil(t, ctx, c, "auth.renewed")
	if exp, _ := ok["expiresAt"].(float64); time.Until(time.Unix(int64(exp), 0)) < 30*time.Second {
		t.Fatalf("auth.renewed.expiresAt = %v, want the new token's expiry (~1 min out)", ok["expiresAt"])
	}

	// Outlive the ORIGINAL token. Before renewal existed the gateway closed here.
	time.Sleep(3200 * time.Millisecond)
	assertAlive(t, ctx, ts, c)
}

func TestAuthRenew_NoRenewalClosesAtExpiry(t *testing.T) {
	fastTicks(t, 40*time.Millisecond)
	ts := newTestServer(t, context.Background())
	ts.srv.cfg.TokenRenewLead = 0 // genuinely un-renewed: no request is even sent

	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()

	c := ts.dial(t, ctx, ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), 2*time.Second))
	defer c.CloseNow()

	frames, code := drain(t, ctx, c)
	if code != websocket.StatusPolicyViolation {
		t.Fatalf("close status = %d, want %d (policy violation / token expired)", code, websocket.StatusPolicyViolation)
	}
	if n := countType(frames, "token.refresh.required"); n != 0 {
		t.Fatalf("a request was sent although renewal is disabled (%d)", n)
	}
}

func TestAuthRenew_RequestsAreBoundedPerExpiry(t *testing.T) {
	fastTicks(t, 40*time.Millisecond)
	ts := newTestServer(t, context.Background())
	ts.srv.cfg.TokenRenewLead = 2800 * time.Millisecond

	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()

	c := ts.dial(t, ctx, ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), 3*time.Second))
	defer c.CloseNow()

	// A client that never answers is asked a bounded number of times and then
	// closed at expiry — the pre-existing fail-secure behaviour, unchanged.
	frames, code := drain(t, ctx, c)
	if n := countType(frames, "token.refresh.required"); n != maxRenewNudges {
		t.Fatalf("requests for one expiry = %d, want %d", n, maxRenewNudges)
	}
	if code != websocket.StatusPolicyViolation {
		t.Fatalf("close status = %d, want %d", code, websocket.StatusPolicyViolation)
	}
}

func TestAuthRenew_InvalidOrExpiredTokenIsRefusedExplicitlyAndSocketSurvives(t *testing.T) {
	ts := newTestServer(t, context.Background())

	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()

	user, org, sid := uuid.NewString(), uuid.NewString(), uuid.NewString()
	c := ts.dial(t, ctx, ts.auth.mint(t, user, org, sid, time.Minute))
	defer c.CloseNow()

	// Three cases, not four: renewals are limited to a burst of three (frames.go),
	// and the limit itself is tested in frames_test.go.
	for name, token := range map[string]string{
		"empty":    "",
		"expired":  ts.auth.mint(t, user, org, sid, -time.Minute),
		"wrongsig": ts.auth.mint(t, user, org, sid, time.Minute) + "x",
	} {
		t.Run(name, func(t *testing.T) {
			sendFrame(t, ctx, c, map[string]any{"type": "auth.renew", "token": token})
			f := readUntil(t, ctx, c, "auth.renew_failed")
			if f["reason"] != renewInvalid {
				t.Fatalf("reason = %v, want %q", f["reason"], renewInvalid)
			}
			// A refused renewal must not have replaced the credentials or closed
			// anything: the current token is still good and the client may retry.
			assertAlive(t, ctx, ts, c)
		})
	}
}

func TestAuthRenew_IdentityAndSessionMismatchRefuseAndClose(t *testing.T) {
	ts := newTestServer(t, context.Background())
	user, org, sid := uuid.NewString(), uuid.NewString(), uuid.NewString()

	cases := []struct {
		name   string
		token  func() string
		reason string
	}{
		{"different user", func() string { return ts.auth.mint(t, uuid.NewString(), org, sid, time.Minute) }, renewIdentityMismatch},
		{"same user, different session family", func() string { return ts.auth.mint(t, user, org, uuid.NewString(), time.Minute) }, renewSessionMismatch},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			c := ts.dial(t, ctx, ts.auth.mint(t, user, org, sid, time.Minute))
			defer c.CloseNow()

			sendFrame(t, ctx, c, map[string]any{"type": "auth.renew", "token": tc.token()})
			frames, code := drain(t, ctx, c)
			if code != websocket.StatusPolicyViolation {
				t.Fatalf("close status = %d, want %d", code, websocket.StatusPolicyViolation)
			}
			// The explanation is best-effort ahead of the close (it shares the
			// outbound buffer with the close signal), so only assert its content
			// when it arrived.
			for _, f := range frames {
				if f["type"] == "auth.renew_failed" && f["reason"] != tc.reason {
					t.Fatalf("reason = %v, want %q", f["reason"], tc.reason)
				}
			}
		})
	}
}

// A renewal must not shorten the session or roll its membership back: a token
// that expires BEFORE the one held is refused as invalid, the held claims stay,
// and the socket lives on.
func TestAuthRenew_TokenThatWouldShortenTheSessionIsRefused(t *testing.T) {
	ts := newTestServer(t, context.Background())
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	user, org, sid := uuid.NewString(), uuid.NewString(), uuid.NewString()
	c := ts.dial(t, ctx, ts.auth.mint(t, user, org, sid, 10*time.Minute))
	defer c.CloseNow()

	older := ts.auth.mint(t, user, org, sid, time.Minute) // expires 9 minutes earlier
	sendFrame(t, ctx, c, map[string]any{"type": "auth.renew", "token": older})
	f := readUntil(t, ctx, c, "auth.renew_failed")
	if f["reason"] != renewInvalid {
		t.Fatalf("reason = %v, want %q", f["reason"], renewInvalid)
	}
	assertAlive(t, ctx, ts, c)

	// A genuinely later token is still accepted afterwards.
	later := ts.auth.mint(t, user, org, sid, 20*time.Minute)
	sendFrame(t, ctx, c, map[string]any{"type": "auth.renew", "token": later})
	readUntil(t, ctx, c, "auth.renewed")
}
