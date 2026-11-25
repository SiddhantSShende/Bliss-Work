package limitconn

import (
	"errors"
	"io"
	"net"
	"testing"
	"time"
)

func pipe(t *testing.T) (*Conn, net.Conn) {
	a, b := net.Pipe()
	t.Cleanup(func() { a.Close(); b.Close() })
	return New(a, time.Second, time.Second), b
}

func TestByteBudgetStopsAnEndlessSender(t *testing.T) {
	c, srv := pipe(t)
	c.Begin(1000, time.Minute)
	go func() {
		buf := make([]byte, 100)
		for {
			if _, err := srv.Write(buf); err != nil {
				return
			}
		}
	}()
	n, err := io.Copy(io.Discard, c)
	if !errors.Is(err, ErrBudget) || n != 1000 {
		t.Fatalf("read %d bytes, err %v; want exactly the budget then ErrBudget", n, err)
	}
}

func TestAbsoluteDeadlineStopsADripFeed(t *testing.T) {
	c, srv := pipe(t)
	c.Begin(1<<30, 400*time.Millisecond)
	go func() {
		for {
			time.Sleep(100 * time.Millisecond) // one byte per 100ms: never idle-times-out
			if _, err := srv.Write([]byte{'x'}); err != nil {
				return
			}
		}
	}()
	start := time.Now()
	_, err := io.Copy(io.Discard, c)
	if err == nil || time.Since(start) > 2*time.Second {
		t.Fatalf("drip feed not cut off: err=%v after %v", err, time.Since(start))
	}
}

func TestBeginResetsTheBudget(t *testing.T) {
	c, srv := pipe(t)
	go func() { _, _ = srv.Write(make([]byte, 20)) }()
	c.Begin(10, time.Minute)
	buf := make([]byte, 10)
	if _, err := io.ReadFull(c, buf); err != nil {
		t.Fatal(err)
	}
	if _, err := c.Read(buf); !errors.Is(err, ErrBudget) {
		t.Fatalf("want ErrBudget, got %v", err)
	}
	c.Begin(10, time.Minute)
	if _, err := io.ReadFull(c, buf); err != nil {
		t.Fatalf("budget not reset: %v", err)
	}
}
