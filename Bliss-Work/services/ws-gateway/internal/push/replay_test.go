package push

import (
	"errors"
	"testing"
	"time"
)

func TestReplayGuard_RejectsSecondUseUntilExpiry(t *testing.T) {
	now := time.Now()
	g := NewReplayGuard(10)
	g.now = func() time.Time { return now }

	if err := g.Admit("a", now.Add(30*time.Second)); err != nil {
		t.Fatalf("first use: %v", err)
	}
	if err := g.Admit("a", now.Add(30*time.Second)); !errors.Is(err, ErrReplayed) {
		t.Fatalf("second use: got %v, want ErrReplayed", err)
	}
	if err := g.Admit("b", now.Add(30*time.Second)); err != nil {
		t.Fatalf("a different id must be admitted: %v", err)
	}
	// Past expiry plus skew the entry no longer protects anything (the token
	// itself would be rejected as expired) and its slot is reusable.
	now = now.Add(30*time.Second + 2*pushJWTSkew)
	if err := g.Admit("a", now.Add(30*time.Second)); err != nil {
		t.Fatalf("after expiry: %v", err)
	}
}

func TestReplayGuard_FailsClosedWhenFullOfLiveIDs(t *testing.T) {
	now := time.Now()
	g := NewReplayGuard(2)
	g.now = func() time.Time { return now }
	exp := now.Add(30 * time.Second)
	_ = g.Admit("a", exp)
	_ = g.Admit("b", exp)
	if err := g.Admit("c", exp); !errors.Is(err, ErrReplayGuardFull) {
		t.Fatalf("got %v, want ErrReplayGuardFull", err)
	}
	// Once the live ids lapse, space is reclaimed.
	now = now.Add(time.Minute)
	if err := g.Admit("c", now.Add(30*time.Second)); err != nil {
		t.Fatalf("after expiry: %v", err)
	}
}

func TestReplayGuard_ConcurrentAdmitOfOneIDSucceedsOnce(t *testing.T) {
	g := NewReplayGuard(10)
	exp := time.Now().Add(30 * time.Second)
	results := make(chan error, 32)
	for i := 0; i < 32; i++ {
		go func() { results <- g.Admit("same", exp) }()
	}
	ok := 0
	for i := 0; i < 32; i++ {
		if <-results == nil {
			ok++
		}
	}
	if ok != 1 {
		t.Fatalf("%d concurrent admissions succeeded, want exactly 1", ok)
	}
}
