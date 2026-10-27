package store

// Phase 4 (Go side of the DEK-rotation audit): mirrors the Python Phase
// 3D/3D.1 fix. RotateDEK and generateDEK (internal/crypto/crypto.go) now take
// a transaction-scoped pg_advisory_xact_lock keyed by org_id before reading or
// writing org_keys, and RotateDEK no longer touches the in-process DEK cache
// itself — RotateOrgDEK (keys.go) does that, and only after its transaction
// has actually committed.
//
// Must be a DB test: the bug this closes is specifically that TWO SEPARATE
// Postgres sessions (replicas) can both compute the same next key_version.
// internal/crypto's own unit tests use an in-memory fakeDB with no real
// locking, so they can prove the lock SQL is *issued* but not that it
// *serializes* anything — only a real Postgres can show that.
//
// Opt-in via MESSAGING_TEST_DATABASE_URL — see calls_lifecycle_db_test.go's
// header for the harness, the RLS-role requirement, and how to run it, e.g.:
//
//	MESSAGING_TEST_DATABASE_URL='postgres://messaging_user:pw@127.0.0.1:5599/postgres' \
//	  go test ./internal/store/ -run TestRotateDEK -v

import (
	"context"
	"os"
	"sort"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/crypto"
)

// secondReplicaStore opens a SECOND Store/Cryptor pair against the same
// database as the one lifecycleStore(t) returns, with its OWN in-process
// caches and locks — simulating a different pod rather than a second call
// from the same one. crypto.Cryptor's per-org sync.Mutex cannot serialize
// across two instances like these; only the Postgres-side advisory lock can.
func secondReplicaStore(t *testing.T, url string) *Store {
	t.Helper()
	ctx := context.Background()
	kek, err := crypto.NewDevKEKProvider("lifecycle-test-passphrase", []byte("0123456789abcdef"), 1)
	if err != nil {
		t.Fatalf("dev KEK: %v", err)
	}
	s, err := New(ctx, url, crypto.New(kek, time.Minute))
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	t.Cleanup(s.Close)
	return s
}

func TestRotateDEKConcurrentRotationsSameOrgDoNotCollide(t *testing.T) {
	url := os.Getenv("MESSAGING_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("MESSAGING_TEST_DATABASE_URL not set; see calls_lifecycle_db_test.go's header")
	}
	replicaA := lifecycleStore(t)
	replicaB := secondReplicaStore(t, url)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()

	// Seed key_version 1 so both goroutines below perform a genuine rotation,
	// not two racing bootstraps (that race is covered separately below).
	if _, _, err := replicaA.RotateOrgDEK(ctx, orgID); err != nil {
		t.Fatalf("seed rotation: %v", err)
	}

	type result struct {
		old, new int
		err      error
	}
	results := make([]result, 2)
	var wg sync.WaitGroup
	wg.Add(2)
	go func() {
		defer wg.Done()
		o, n, err := replicaA.RotateOrgDEK(ctx, orgID)
		results[0] = result{o, n, err}
	}()
	go func() {
		defer wg.Done()
		o, n, err := replicaB.RotateOrgDEK(ctx, orgID)
		results[1] = result{o, n, err}
	}()
	wg.Wait()

	for i, r := range results {
		if r.err != nil {
			t.Fatalf("RotateOrgDEK[%d]: %v (a duplicate-key/unique-constraint error here is exactly "+
				"the Phase 4 regression — two replicas computed the same next version)", i, r.err)
		}
	}

	olds := []int{results[0].old, results[1].old}
	news := []int{results[0].new, results[1].new}
	sort.Ints(olds)
	sort.Ints(news)
	if olds[0] != 1 || olds[1] != 2 || news[0] != 2 || news[1] != 3 {
		t.Fatalf("got olds=%v news=%v, want a serialized 1->2 then 2->3", olds, news)
	}
}

func TestRotateDEKConcurrentBootstrapAndExplicitRotateDoNotCollide(t *testing.T) {
	// A brand-new org (zero org_keys rows) getting its first-ever Encrypt on
	// one replica, concurrently with a different replica calling an explicit
	// RotateOrgDEK for that SAME org, must not collide: generateDEK (Encrypt's
	// lazy bootstrap, via crypto.KeyCommitter's own dedicated transaction) and
	// RotateDEK's own bootstrap case (oldVersion == 0, inside RotateOrgDEK's
	// transaction) both target key_version=1. Only one may win it; the other
	// must observe that and proceed correctly rather than hitting a
	// unique-constraint violation.
	url := os.Getenv("MESSAGING_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("MESSAGING_TEST_DATABASE_URL not set; see calls_lifecycle_db_test.go's header")
	}
	replicaA := lifecycleStore(t)
	replicaB := secondReplicaStore(t, url)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()

	var (
		encErr         error
		rotErr         error
		rotOld, rotNew int
	)
	var wg sync.WaitGroup
	wg.Add(2)
	go func() {
		defer wg.Done()
		encErr = replicaA.withOrg(ctx, orgID, func(tx pgx.Tx) error {
			_, err := replicaA.crypto.Encrypt(ctx, tx, orgID, "first ever value")
			return err
		})
	}()
	go func() {
		defer wg.Done()
		rotOld, rotNew, rotErr = replicaB.RotateOrgDEK(ctx, orgID)
	}()
	wg.Wait()

	if encErr != nil {
		t.Fatalf("Encrypt (bootstrap): %v", encErr)
	}
	if rotErr != nil {
		t.Fatalf("RotateOrgDEK (bootstrap): %v (a unique-constraint error here is exactly "+
			"the Phase 4 regression)", rotErr)
	}
	if rotNew != rotOld+1 {
		t.Fatalf("RotateOrgDEK: old=%d new=%d, want new = old + 1", rotOld, rotNew)
	}

	var count int
	if err := replicaA.pool.QueryRow(ctx,
		`SELECT count(DISTINCT key_version) FROM org_keys WHERE org_id = $1`, orgID).Scan(&count); err != nil {
		t.Fatalf("count org_keys rows: %v", err)
	}
	var total int
	if err := replicaA.pool.QueryRow(ctx,
		`SELECT count(*) FROM org_keys WHERE org_id = $1`, orgID).Scan(&total); err != nil {
		t.Fatalf("count org_keys rows: %v", err)
	}
	if total != count {
		t.Fatalf("org_keys has %d rows but only %d distinct key_versions for org %s — duplicate key_version", total, count, orgID)
	}
}
