package smtpc

import (
	"context"
	"crypto/tls"
	"net"
	"sync/atomic"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/testtls"
)

// net/smtp has no cap on a reply line. An endless "220-aaaa…" banner must be cut
// off by the transaction's byte budget.
func TestEndlessBannerIsCutOff(t *testing.T) {
	cert, roots := testtls.SelfSigned(t)
	ln, err := tls.Listen("tcp", "127.0.0.1:0", &tls.Config{Certificates: []tls.Certificate{cert}})
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	var sent atomic.Int64
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				junk := make([]byte, 32<<10)
				for i := range junk {
					junk[i] = 'a'
				}
				_, _ = c.Write([]byte("220-"))
				for {
					n, err := c.Write(junk) // a line that never ends
					sent.Add(int64(n))
					if err != nil {
						return
					}
				}
			}()
		}
	}()
	port := ln.Addr().(*net.TCPAddr).Port
	cfg := Config{Host: "localhost", Port: port, Security: SecurityTLS, Username: "u", Password: "p", Timeout: 20 * time.Second,
		Policy: netguard.Policy{AllowPrivate: true, Ports: []int{port}}}.TestTLS(roots)
	start := time.Now()
	err = Verify(context.Background(), cfg)
	if err == nil {
		t.Fatal("endless banner accepted")
	}
	if time.Since(start) > 15*time.Second {
		t.Fatalf("took %v", time.Since(start))
	}
	time.Sleep(200 * time.Millisecond)
	if sent.Load() > 64<<20 {
		t.Fatalf("server pushed %d MiB before being cut off", sent.Load()>>20)
	}
}
