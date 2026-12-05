package store

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/task-board/messaging-svc/internal/crypto"
	"github.com/task-board/messaging-svc/internal/events"
)

// OS-process kill during publishing (Phase 6B criterion 9). The test binary re-executes itself as a child "worker" whose publish
// records what it wrote and then never returns (a frozen broker); the parent SIGKILLs it. Expected: the rows stay leased and
// unpublished, an immediate replacement gets NOTHING (no early/stale reclaim), after the lease expires the replacement recovers
// every row in per-key order, and the rows the dead child had written are republished (at-least-once duplicate). Takes ~30 s.
func TestDrain_OSProcessKillDuringPublishRecoversAfterLeaseExpiry(t *testing.T) {
	mark := os.Getenv("DRAIN_MARK")
	if os.Getenv("DRAIN_CHILD") == "1" {
		kek, _ := crypto.NewDevKEKProvider("child-passphrase", []byte("0123456789abcdef"), 1)
		s, err := New(context.Background(), os.Getenv("MESSAGING_TEST_DATABASE_URL"), crypto.New(kek, time.Minute)) // schema already applied by the parent
		if err != nil {
			t.Fatal(err)
		}
		_, _ = s.Drain(context.Background(), 10, drainOpts, func(rows []OutboxRow) PublishOutcome {
			var b strings.Builder
			for _, r := range rows {
				b.WriteString(string(r.Payload) + "\n") // "written to the broker", ack never returns
			}
			_ = os.WriteFile(mark, []byte(b.String()), 0o600)
			time.Sleep(time.Hour)
			return PublishOutcome{}
		})
		return
	}
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ctx := context.Background()
	base := time.Now().Add(-time.Hour)
	var mine []string // this test's own rows: the final lease check must not count rows other tests left behind (resetOutbox marks them published but keeps their lease_owner)
	for i := 0; i < 5; i++ {
		id := uuid.Must(uuid.NewV7()).String()
		mine = append(mine, id)
		if _, err := s.pool.Exec(ctx, `INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES ($1,$2,'one-key',$3,$4)`,
			id, events.TopicMessaging, []byte(fmt.Sprintf(`{"n":%d}`, i)), base.Add(time.Duration(i)*time.Millisecond)); err != nil {
			t.Fatal(err)
		}
	}
	f, _ := os.CreateTemp("", "drain-mark-*")
	f.Close()
	defer os.Remove(f.Name())
	cmd := exec.Command(os.Args[0], "-test.run=^TestDrain_OSProcessKillDuringPublishRecoversAfterLeaseExpiry$")
	cmd.Env = append(os.Environ(), "DRAIN_CHILD=1", "DRAIN_MARK="+f.Name())
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(20 * time.Second)
	for {
		b, _ := os.ReadFile(f.Name())
		if len(b) > 0 {
			break
		}
		if time.Now().After(deadline) {
			_ = cmd.Process.Kill()
			t.Fatal("child never started publishing")
		}
		time.Sleep(50 * time.Millisecond)
	}
	if err := cmd.Process.Kill(); err != nil { // SIGKILL: no cleanup code runs in the child
		t.Fatal(err)
	}
	_ = cmd.Wait()
	killedAt := time.Now()
	written, _ := os.ReadFile(f.Name())

	var unpublished, leased int
	if err := s.pool.QueryRow(ctx, `SELECT count(*) FILTER (WHERE published_at IS NULL), count(*) FILTER (WHERE lease_owner IS NOT NULL AND published_at IS NULL) FROM outbox`).Scan(&unpublished, &leased); err != nil {
		t.Fatal(err)
	}
	if unpublished != 5 || leased != 5 {
		t.Fatalf("after SIGKILL: unpublished=%d leased=%d, want 5 and 5 (nothing published, claim still leased)", unpublished, leased)
	}
	var got []string
	publish := func(rows []OutboxRow) PublishOutcome {
		for _, r := range rows {
			got = append(got, strings.ReplaceAll(string(r.Payload), " ", "")) // jsonb normalises spacing
		}
		return PublishOutcome{}
	}
	if st, err := s.Drain(ctx, 10, drainOpts, publish); err != nil || st.Published != 0 {
		t.Fatalf("an immediate replacement must get nothing while the dead worker's lease is live: published=%d err=%v", st.Published, err)
	}
	var recovered time.Duration
	for time.Since(killedAt) < 45*time.Second {
		st, err := s.Drain(ctx, 10, drainOpts, publish)
		if err != nil {
			t.Fatal(err)
		}
		if st.Published == 5 {
			recovered = time.Since(killedAt)
			break
		}
		time.Sleep(2 * time.Second)
	}
	if recovered == 0 {
		t.Fatal("replacement never recovered the rows (stuck lease)")
	}
	want := []string{`{"n":0}`, `{"n":1}`, `{"n":2}`, `{"n":3}`, `{"n":4}`}
	if strings.Join(got, ",") != strings.Join(want, ",") {
		t.Fatalf("replacement published %v, want %v (per-key order)", got, want)
	}
	if err := s.pool.QueryRow(ctx, `SELECT count(*) FILTER (WHERE lease_owner IS NOT NULL) FROM outbox WHERE id = ANY($1)`, mine).Scan(&leased); err != nil || leased != 0 {
		t.Fatalf("stuck leases after recovery: %d (%v)", leased, err)
	}
	t.Logf("OS-process kill: child wrote %d rows then SIGKILLed; replacement got 0 immediately, recovered all 5 in order %.1fs after the kill (lease expiry); the child's %d written rows are republished (at-least-once duplicate)",
		strings.Count(string(written), "\n"), recovered.Seconds(), strings.Count(string(written), "\n"))
}
