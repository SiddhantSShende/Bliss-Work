package service

import (
	"bytes"
	"context"
	"log/slog"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/exttest"
	"github.com/task-board/messaging-svc/internal/store"
)

// Failure injection for the store writes that used to be dropped with `_ =`. The pool is closed
// BEFORE the call, so every write fails; the caller must carry on exactly as before (no panic, same
// return value) and the failure must now be visible in the log.

type syncBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuf) Write(p []byte) (int, error) { s.mu.Lock(); defer s.mu.Unlock(); return s.b.Write(p) }
func (s *syncBuf) String() string              { s.mu.Lock(); defer s.mu.Unlock(); return s.b.String() }

func capturedLog() (*slog.Logger, *syncBuf) {
	buf := &syncBuf{}
	return slog.New(slog.NewTextHandler(buf, &slog.HandlerOptions{Level: slog.LevelDebug})), buf
}

func closedStore(t *testing.T) *store.Store {
	t.Helper()
	st := exttest.OpenStore(t)
	st.Close()
	return st
}

func wantLogged(t *testing.T, buf *syncBuf, parts ...string) {
	t.Helper()
	out := buf.String()
	for _, p := range parts {
		if !strings.Contains(out, p) {
			t.Fatalf("log must contain %q, got:\n%s", p, out)
		}
	}
}

func TestFinishAttemptLoggedReportsAStoreFailure(t *testing.T) {
	lg, buf := capturedLog()
	x := &Sender{Service: &Service{Store: closedStore(t)}, Log: lg}
	x.finishAttemptLogged(context.Background(), store.ExtOutgoingWork{ID: "out-1", OrgID: "org-1", AttemptID: "att-1"}, "failed", true)
	wantLogged(t, buf, "level=ERROR", "finish attempt failed", "outgoing=out-1", "outcome=failed")
}

func TestHoldLoggedReportsAStoreFailure(t *testing.T) {
	lg, buf := capturedLog()
	x := &Sender{Service: &Service{Store: closedStore(t)}, Log: lg}
	x.holdLogged(context.Background(), store.ExtOutgoingWork{ID: "out-2", OrgID: "org-1"}, 90*time.Second)
	wantLogged(t, buf, "level=ERROR", "hold outgoing failed", "outgoing=out-2", "hold=1m30s")
}

func TestRecordVerdictReportsAStoreFailure(t *testing.T) {
	lg, buf := capturedLog()
	s := &Service{Store: closedStore(t), Log: lg}
	s.recordVerdict(context.Background(), "org-1", "att-9", "infected", "clamav")
	wantLogged(t, buf, "level=ERROR", "attachment verdict write failed", "attachment=att-9", "verdict=infected")
}

// EffectivePlan must still answer with the plan auth-svc reported even though recording it failed,
// and must not panic when the Service has no logger (plan_test.go builds such Services).
func TestEffectivePlanKeepsAnsweringWhenRecordingFails(t *testing.T) {
	paid := `{"plan":"free","suspended":false,"subscriptionType":"COMPLIMENTARY","access":true}`
	for _, tc := range []struct {
		name   string
		org    string
		withLg bool
	}{{"logged", "org-rec-1", true}, {"no logger", "org-rec-2", false}} {
		t.Run(tc.name, func(t *testing.T) {
			var hits atomic.Int32
			s := &Service{Store: closedStore(t), Auth: authStub(t, paid, 200, &hits)}
			var buf *syncBuf
			if tc.withLg {
				s.Log, buf = capturedLog()
			}
			if got := s.EffectivePlan(context.Background(), tc.org, "free"); got != "enterprise" {
				t.Fatalf("plan must still be returned, got %q", got)
			}
			if tc.withLg {
				wantLogged(t, buf, "level=WARN", "entitlement: record failed", "org="+tc.org, "auth_svc_plan")
			}
		})
	}
}
