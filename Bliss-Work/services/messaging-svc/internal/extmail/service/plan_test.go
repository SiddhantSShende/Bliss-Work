package service

import (
	"context"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/entitle"
)

func authStub(t *testing.T, body string, status int, hits *atomic.Int32) *entitle.AuthClient {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.Header.Get("X-Internal-Token") != "tok" {
			w.WriteHeader(401)
			return
		}
		w.WriteHeader(status)
		_, _ = w.Write([]byte(body))
	}))
	t.Cleanup(srv.Close)
	return &entitle.AuthClient{BaseURL: srv.URL, Token: "tok"}
}

func TestEffectivePlanIsDerivedFromBilling(t *testing.T) {
	var hits atomic.Int32
	paid := `{"plan":"free","suspended":false,"subscriptionType":"COMPLIMENTARY","access":true}`
	s := &Service{Auth: authStub(t, paid, 200, &hits)}
	// The JWT claim says "free" (retired field); billing says paid.
	if got := s.EffectivePlan(context.Background(), "org1", "free"); got != "enterprise" {
		t.Fatalf("paid org got %q", got)
	}
	if got := s.EffectivePlan(context.Background(), "org1", "free"); got != "enterprise" || hits.Load() != 1 {
		t.Fatalf("second call must be cached (hits=%d)", hits.Load())
	}
	if !s.Entitled("imap", "enterprise") || s.Entitled("imap", "free") {
		t.Fatal("imap must need the paid plan")
	}
}

func TestEffectivePlanTrialIsFreeEvenIfJWTSaysEnterprise(t *testing.T) {
	var hits atomic.Int32
	trial := `{"plan":"enterprise","suspended":false,"subscriptionType":"TRIAL","access":true}`
	s := &Service{Auth: authStub(t, trial, 200, &hits)}
	if got := s.EffectivePlan(context.Background(), "org2", "enterprise"); got != "free" {
		t.Fatalf("trial org must not get external mail, got %q", got)
	}
}

func TestEffectivePlanFailsClosedAndKeepsLastAnswer(t *testing.T) {
	var hits atomic.Int32
	// auth-svc down and never answered: closed.
	s := &Service{Auth: authStub(t, "", 500, &hits)}
	if got := s.EffectivePlan(context.Background(), "org3", "enterprise"); got != "free" {
		t.Fatalf("no answer yet must be free, got %q", got)
	}
	// A previous good answer survives an outage.
	planCache.Store(planKey(s, "org4"), planEntry{plan: "enterprise", at: time.Now().Add(-2 * planFresh)})
	if got := s.EffectivePlan(context.Background(), "org4", "free"); got != "enterprise" {
		t.Fatalf("last known paid answer must survive an outage, got %q", got)
	}
}

func TestEffectivePlanWithoutAuthUsesTheClaim(t *testing.T) {
	s := &Service{}
	if got := s.EffectivePlan(context.Background(), "org5", "enterprise"); got != "enterprise" {
		t.Fatalf("development without auth-svc keeps the claim, got %q", got)
	}
}
