package server

// OPT-IN MEASUREMENT (not a pass/fail correctness test): how long does ws-gateway's SIGTERM sequence take,
// as a function of the number of open sockets and of how well the peers behave?
//
// It replays cmd/ws-gateway/main.go exactly:
//   1. SIGTERM cancels rootCtx → the Kafka fan-out consumer starts leaving its group IMMEDIATELY (concurrently
//      with everything below);
//   2. gracefulShutdown: srv.GracefulShutdown(8 s budget) closes every socket and waits for cleanup;
//   3. waits for the consumer (<= 5 s);
//   4. httpServer.Shutdown (<= 10 s).
// Docker sends SIGKILL after stop_grace_period (10 s when unset), so "total" is what must fit inside it.
//
// Needs the same scratch services as the other e2e tests (WS_GATEWAY_TEST_KAFKA_BROKERS, WS_GATEWAY_TEST_REDIS_URL)
// plus WS_GATEWAY_SHUTDOWN_TIMING=1. Sizes: WS_GATEWAY_SHUTDOWN_TIMING_SIZES (default "100,1000,5000").

import (
	"context"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/contract"
	"github.com/task-board/ws-gateway/internal/fanout"
)

type timingScenario struct {
	name         string
	n            int
	unresponsive int  // percent of clients that never read (so never answer the close frame)
	redisHangs   bool // Redis stops answering at SIGTERM (connections stay open, replies never arrive)
}

// hangProxy forwards TCP to Redis until hang is set; from then on it swallows traffic in both directions, which
// is what a stalled (not dead) Redis looks like to a client: connect succeeds, nothing is ever answered.
type hangProxy struct {
	ln   net.Listener
	hang atomic.Bool
	mu   sync.Mutex
	cs   []net.Conn
}

func newHangProxy(t *testing.T, redisURL string) *hangProxy {
	t.Helper()
	u, err := url.Parse(redisURL)
	if err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	p := &hangProxy{ln: ln}
	t.Cleanup(func() {
		p.hang.Store(false)
		_ = ln.Close()
		p.mu.Lock()
		for _, c := range p.cs {
			_ = c.Close()
		}
		p.mu.Unlock()
	})
	pump := func(dst, src net.Conn) {
		buf := make([]byte, 32<<10)
		for {
			n, err := src.Read(buf)
			if n > 0 {
				for p.hang.Load() {
					time.Sleep(5 * time.Millisecond)
				}
				if _, werr := dst.Write(buf[:n]); werr != nil {
					return
				}
			}
			if err != nil {
				_ = dst.Close()
				return
			}
		}
	}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			up, err := net.Dial("tcp", u.Host)
			if err != nil {
				_ = c.Close()
				continue
			}
			p.mu.Lock()
			p.cs = append(p.cs, c, up)
			p.mu.Unlock()
			go pump(up, c)
			go pump(c, up)
		}
	}()
	return p
}

func (p *hangProxy) url() string { return "redis://" + p.ln.Addr().String() + "/0" }

func timingScenarios() []timingScenario {
	sizes := []int{100, 1000, 5000}
	if v := os.Getenv("WS_GATEWAY_SHUTDOWN_TIMING_SIZES"); v != "" {
		sizes = nil
		for _, s := range strings.Split(v, ",") {
			if n, err := strconv.Atoi(strings.TrimSpace(s)); err == nil && n > 0 {
				sizes = append(sizes, n)
			}
		}
	}
	var out []timingScenario
	for _, n := range sizes {
		out = append(out, timingScenario{name: fmt.Sprintf("%d responsive", n), n: n})
	}
	n := sizes[len(sizes)-1]
	if n > 1000 {
		n = 1000
	}
	out = append(out,
		timingScenario{name: fmt.Sprintf("%d, 10%% never read", n), n: n, unresponsive: 10},
		timingScenario{name: fmt.Sprintf("%d, all never read", n), n: n, unresponsive: 100},
		timingScenario{name: fmt.Sprintf("%d responsive, Redis hangs at SIGTERM", n), n: n, redisHangs: true},
		timingScenario{name: fmt.Sprintf("%d never read, Redis hangs at SIGTERM", n), n: n, unresponsive: 100, redisHangs: true},
	)
	return out
}

func TestShutdownTiming(t *testing.T) {
	if os.Getenv("WS_GATEWAY_SHUTDOWN_TIMING") == "" {
		t.Skip("set WS_GATEWAY_SHUTDOWN_TIMING=1 to run this measurement")
	}
	brokers := e2eBrokers(t)
	ensureTopics(t, brokers, contract.FanoutTopics...)

	for _, sc := range timingScenarios() {
		sc := sc
		t.Run(sc.name, func(t *testing.T) {
			var hp *hangProxy
			if sc.redisHangs {
				hp = newHangProxy(t, testRedisURL())
				t.Setenv("WS_GATEWAY_TEST_REDIS_URL", hp.url())
			}
			ts := newTestServer(t, context.Background())

			// consumer, started like main.go does (rootCtx is what SIGTERM cancels)
			rootCtx, sigterm := context.WithCancel(context.Background())
			consumerDone := make(chan struct{})
			c := fanout.New(brokers, "shutdown-timing-"+uuid.NewString(), ts.srv.store, ts.hub, quiet())
			go func() { defer close(consumerDone); c.Run(rootCtx) }()
			defer sigterm()

			// open N sockets
			var (
				wg      sync.WaitGroup
				mu      sync.Mutex
				clients []*websocket.Conn
				failed  int
				sem     = make(chan struct{}, 100)
			)
			dialCtx, dcancel := context.WithTimeout(context.Background(), 5*time.Minute)
			defer dcancel()
			openStart := time.Now()
			for i := 0; i < sc.n; i++ {
				wg.Add(1)
				sem <- struct{}{}
				go func(i int) {
					defer wg.Done()
					defer func() { <-sem }()
					tok := ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), 10*time.Minute)
					cn, _, err := websocket.Dial(dialCtx, ts.wsURL()+"?token="+tok, &websocket.DialOptions{
						HTTPHeader: http.Header{"Origin": {"http://localhost:5173"}},
					})
					mu.Lock()
					defer mu.Unlock()
					if err != nil {
						failed++
						return
					}
					clients = append(clients, cn)
					if i*100/sc.n >= sc.unresponsive { // responsive peers keep reading, so they answer the close frame
						collect(cn)
					}
				}(i)
			}
			wg.Wait()
			defer func() {
				for _, cn := range clients {
					cn.CloseNow()
				}
			}()
			deadline := time.Now().Add(60 * time.Second)
			for ts.hub.Count() < len(clients) && time.Now().Before(deadline) {
				time.Sleep(50 * time.Millisecond)
			}
			opened := ts.hub.Count()
			openTook := time.Since(openStart)
			time.Sleep(6 * time.Second) // let the consumer finish joining its group, so "leave" is a real leave

			// ---- SIGTERM ----
			if hp != nil {
				hp.hang.Store(true)
			}
			t0 := time.Now()
			sigterm()
			drainCtx, dc := context.WithTimeout(context.Background(), 8*time.Second)
			ts.srv.GracefulShutdown(drainCtx)
			dc()
			tDrain := time.Since(t0)
			remaining := ts.hub.Count()
			consumerOK := true
			select {
			case <-consumerDone:
			case <-time.After(5 * time.Second):
				consumerOK = false
			}
			tConsumer := time.Since(t0)
			shCtx, sc2 := context.WithTimeout(context.Background(), 10*time.Second)
			_ = ts.ts.Config.Shutdown(shCtx)
			sc2()
			total := time.Since(t0)

			t.Logf("SHUTDOWN-TIMING scenario=%q opened=%d failed_to_open=%d (open took %s) | socket drain=%s (still registered after: %d, budget 8s) | consumer left by=%s (ok=%v, budget 5s) | total=%s vs docker default 10s",
				sc.name, opened, failed, openTook.Round(time.Millisecond), tDrain.Round(time.Millisecond),
				remaining, tConsumer.Round(time.Millisecond), consumerOK, total.Round(time.Millisecond))
		})
	}
}
