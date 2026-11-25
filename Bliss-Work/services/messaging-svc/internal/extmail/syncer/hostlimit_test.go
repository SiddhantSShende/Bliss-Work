package syncer

import (
	"context"
	"testing"
	"time"
)

func TestHostLimiterBoundsWaitAndForgetsIdleHosts(t *testing.T) {
	h := newHostLimiter(1)
	rel, ok := h.acquire(context.Background(), "imap.example.com", time.Second)
	if !ok {
		t.Fatal("first acquire failed")
	}
	// A second pass on a monopolised host gives up instead of holding a worker slot.
	start := time.Now()
	if _, ok := h.acquire(context.Background(), "imap.example.com", 150*time.Millisecond); ok || time.Since(start) > time.Second {
		t.Fatalf("second acquire ok=%v after %v", ok, time.Since(start))
	}
	// A cancelled context also ends the wait.
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, ok := h.acquire(ctx, "imap.example.com", time.Minute); ok {
		t.Fatal("acquired with a cancelled context")
	}
	rel()
	if _, ok := h.acquire(context.Background(), "imap.example.com", time.Second); !ok {
		t.Fatal("slot not released")
	}
	// Distinct hostnames do not accumulate once idle.
	for i := 0; i < 500; i++ {
		r, _ := h.acquire(context.Background(), "h"+string(rune('a'+i%26))+time.Duration(i).String(), time.Second)
		r()
	}
	h.mu.Lock()
	n := len(h.m)
	h.mu.Unlock()
	if n > 1 {
		t.Fatalf("limiter retained %d idle hosts", n)
	}
}
