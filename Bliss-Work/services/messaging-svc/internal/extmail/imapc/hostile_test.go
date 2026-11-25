package imapc

import (
	"bufio"
	"context"
	"crypto/tls"
	"net"
	"sync/atomic"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/testtls"
)

// hostileTLS runs a TLS server whose behaviour after the handshake is handler's.
func hostileTLS(t *testing.T, handler func(net.Conn)) (Config, *atomic.Int64) {
	t.Helper()
	cert, roots := testtls.SelfSigned(t)
	ln, err := tls.Listen("tcp", "127.0.0.1:0", &tls.Config{Certificates: []tls.Certificate{cert}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	var sent atomic.Int64
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				handler(&countingConn{Conn: c, n: &sent})
			}()
		}
	}()
	port := ln.Addr().(*net.TCPAddr).Port
	return Config{Host: "localhost", Port: port, Security: SecurityTLS, Username: "u", Password: "p",
		Policy: netguard.Policy{AllowPrivate: true, Ports: []int{port}}}.TestTLS(roots), &sent
}

type countingConn struct {
	net.Conn
	n *atomic.Int64
}

func (c *countingConn) Write(b []byte) (int, error) {
	n, err := c.Conn.Write(b)
	c.n.Add(int64(n))
	return n, err
}

// A server that answers the very first command with an endless literal must not be
// able to make us buffer it.
func TestEndlessLiteralIsCutOffByTheByteBudget(t *testing.T) {
	cfg, sent := hostileTLS(t, func(c net.Conn) {
		_, _ = c.Write([]byte("* OK ready\r\n"))
		_, _ = bufio.NewReader(c).ReadString('\n') // the LOGIN
		_, _ = c.Write([]byte("* LIST () \"/\" {4000000000}\r\n"))
		junk := make([]byte, 64<<10)
		for {
			if _, err := c.Write(junk); err != nil {
				return
			}
		}
	})
	start := time.Now()
	_, err := Dial(context.Background(), cfg)
	if err == nil {
		t.Fatal("a server streaming an endless literal was accepted")
	}
	if time.Since(start) > 15*time.Second {
		t.Fatalf("took %v to give up", time.Since(start))
	}
	time.Sleep(200 * time.Millisecond)
	// The client read at most its ~1 MiB budget (plus what kernel buffers absorbed).
	if sent.Load() > 64<<20 {
		t.Fatalf("server was able to push %d MiB", sent.Load()>>20)
	}
}

// A server that completes TLS and then says nothing must be abandoned when the
// caller's context expires, not after some per-read timer a drip-feed could dodge.
func TestSilentServerIsCutOffByTheCallersContext(t *testing.T) {
	cfg, _ := hostileTLS(t, func(c net.Conn) { time.Sleep(30 * time.Second) })
	ctx, cancel := context.WithTimeout(context.Background(), 600*time.Millisecond)
	defer cancel()
	start := time.Now()
	_, err := Dial(ctx, cfg)
	if err == nil || time.Since(start) > 5*time.Second {
		t.Fatalf("err=%v after %v; the context deadline must end the connection", err, time.Since(start))
	}
}

// One byte at a time, forever, never idle for long: only an absolute deadline stops it.
func TestDripFeedGreetingDoesNotHoldTheConnectionOpen(t *testing.T) {
	cfg, _ := hostileTLS(t, func(c net.Conn) {
		for {
			time.Sleep(100 * time.Millisecond)
			if _, err := c.Write([]byte("*")); err != nil {
				return
			}
		}
	})
	cfg.ReadTimeout = 30 * time.Second // generous per-read timer, as in production
	ctx, cancel := context.WithTimeout(context.Background(), 800*time.Millisecond)
	defer cancel()
	start := time.Now()
	if _, err := Dial(ctx, cfg); err == nil || time.Since(start) > 5*time.Second {
		t.Fatalf("err=%v after %v", err, time.Since(start))
	}
}
