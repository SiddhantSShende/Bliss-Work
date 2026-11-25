package store

import (
	"context"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

func quotaMsg(uid uint32, body string) ExtMessageIn {
	return ExtMessageIn{UID: uid, UIDValidity: 1, FromAddr: "a@b.com", Subject: "s", BodyText: body, BodyState: "full", ReceivedAt: time.Now().UTC()}
}

// usageFromRows recomputes usage the slow way, from the rows themselves.
func usageFromRows(t *testing.T, s *Store, org string) (bytes, count int64) {
	t.Helper()
	ctx := context.Background()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT coalesce(sum(ext_mail_msg_bytes(m)),0), count(*) FROM ext_mail_messages m WHERE org_id = $1`, org).Scan(&bytes, &count)
	}); err != nil {
		t.Fatal(err)
	}
	return
}

func TestUsageCountersFollowEveryWayAMessageComesAndGoes(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org, user := newID(), newID()
	a, _ := s.CreateExtAccount(ctx, extAcctInput(org, user, "q@example.com"))
	f := seedFolder(t, s, org, a)

	var msgs []ExtMessageIn
	for i := uint32(1); i <= 10; i++ {
		msgs = append(msgs, quotaMsg(i, strings.Repeat("x", int(i)*500)))
	}
	if _, err := s.UpsertExtMessages(ctx, org, a.ID, user, f.ID, msgs); err != nil {
		t.Fatal(err)
	}
	check := func(label string, wantCount int64) {
		t.Helper()
		u, _ := s.GetExtUsage(ctx, org)
		b, c := usageFromRows(t, s, org)
		if u.StoredBytes != b || u.MessageCount != c || c != wantCount {
			t.Fatalf("%s: counters %+v vs rows bytes=%d count=%d (want %d)", label, u, b, c, wantCount)
		}
		var acct int64
		_ = s.withBypass(ctx, func(tx pgx.Tx) error {
			return tx.QueryRow(ctx, `SELECT stored_bytes FROM ext_mail_accounts WHERE id = $1`, a.ID).Scan(&acct)
		})
		if acct != b {
			t.Fatalf("%s: account counter %d vs %d", label, acct, b)
		}
	}
	check("after ingest", 10)

	// Go's idea of a message's size is the database's.
	if u, _ := s.GetExtUsage(ctx, org); u.StoredBytes < 10*400 {
		t.Fatalf("implausibly small: %+v", u)
	}
	// re-ingest is idempotent for the counters
	_, _ = s.UpsertExtMessages(ctx, org, a.ID, user, f.ID, msgs)
	check("after idempotent re-ingest", 10)

	_, _ = s.DeleteExtMessages(ctx, org, f.ID, 1, []uint32{1, 2, 3})
	check("after server-side delete", 7)
	if n, _ := s.PruneExtMessages(ctx, org, a.ID, time.Now().Add(time.Hour)); n != 7 {
		t.Fatalf("pruned %d", n)
	}
	check("after retention prune", 0)

	_, _ = s.UpsertExtMessages(ctx, org, a.ID, user, f.ID, msgs)
	check("refilled", 10)
	_ = s.ResetExtFolder(ctx, org, f.ID)
	check("after UIDVALIDITY reset", 0)

	_, _ = s.UpsertExtMessages(ctx, org, a.ID, user, f.ID, msgs)
	if err := s.DeleteExtAccount(ctx, org, user, a.ID); err != nil {
		t.Fatal(err)
	}
	check("after disconnect", 0)

	_, _ = s.UpsertExtMessages(ctx, org, a.ID, user, f.ID, msgs) // account gone: must not resurrect anything
	if b, c := usageFromRows(t, s, org); c != 0 || b != 0 {
		t.Fatalf("rows for a disconnected account: %d/%d", c, b)
	}
}

func TestOrgQuotaCannotBeOvershotByConcurrentIngest(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	// Measure one message to size the limit: room for exactly 30.
	probe, _ := s.CreateExtAccount(ctx, extAcctInput(org, newID(), "p@example.com"))
	pf := seedFolder(t, s, org, probe)
	_, _ = s.UpsertExtMessages(ctx, org, probe.ID, newID(), pf.ID, []ExtMessageIn{quotaMsg(1, strings.Repeat("y", 1000))})
	one, _ := s.GetExtUsage(ctx, org)
	_ = s.ResetExtFolder(ctx, org, pf.ID)
	limit := one.StoredBytes * 30

	const workers, per = 8, 20 // 160 candidates for 30 slots
	var wg sync.WaitGroup
	var mu sync.Mutex
	stopped := 0
	for w := 0; w < workers; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			user := newID()
			a, err := s.CreateExtAccount(ctx, extAcctInput(org, user, "w"+newID()[:8]+"@example.com"))
			if err != nil {
				t.Error(err)
				return
			}
			f := seedFolder(t, s, org, a)
			for i := 0; i < per; i++ {
				r, err := s.UpsertExtMessagesQuota(ctx, org, a.ID, user, f.ID, []ExtMessageIn{quotaMsg(uint32(i+1), strings.Repeat("y", 1000))}, ExtQuota{OrgBytes: limit})
				if err != nil {
					t.Error(err)
					return
				}
				if r.Stopped == QuotaOrg {
					mu.Lock()
					stopped++
					mu.Unlock()
				}
			}
		}()
	}
	wg.Wait()
	u, _ := s.GetExtUsage(ctx, org)
	b, c := usageFromRows(t, s, org)
	if u.StoredBytes > limit || b > limit {
		t.Fatalf("org quota overshot: %d (counter) / %d (rows) > %d", u.StoredBytes, b, limit)
	}
	if u.StoredBytes != b || u.MessageCount != c {
		t.Fatalf("counters drifted under concurrency: %+v vs %d/%d", u, b, c)
	}
	if c != 30 || stopped == 0 {
		t.Fatalf("stored %d messages (want exactly the 30 that fit), %d ingests reported the quota", c, stopped)
	}
}

func TestAccountQuotaIsPerAccountAndOrgsAreIndependent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgA, orgB, user := newID(), newID(), newID()
	a1, _ := s.CreateExtAccount(ctx, extAcctInput(orgA, user, "a1@example.com"))
	a2, _ := s.CreateExtAccount(ctx, extAcctInput(orgA, user, "a2@example.com"))
	b1, _ := s.CreateExtAccount(ctx, extAcctInput(orgB, newID(), "b1@example.com"))
	f1, f2, fb := seedFolder(t, s, orgA, a1), seedFolder(t, s, orgA, a2), seedFolder(t, s, orgB, b1)
	_, _ = s.UpsertExtMessages(ctx, orgA, a1.ID, user, f1.ID, []ExtMessageIn{quotaMsg(1, strings.Repeat("z", 800))})
	one, _ := s.GetExtUsage(ctx, orgA)
	q := ExtQuota{AccountBytes: one.StoredBytes * 3}

	var many []ExtMessageIn
	for i := uint32(2); i < 20; i++ {
		many = append(many, quotaMsg(i, strings.Repeat("z", 800)))
	}
	r, _ := s.UpsertExtMessagesQuota(ctx, orgA, a1.ID, user, f1.ID, many, q)
	if r.Stopped != QuotaAccount || r.Inserted != 2 {
		t.Fatalf("account a1: %+v (want 2 more, stopped by the account quota)", r)
	}
	// Another account of the same org has its own allowance…
	r, _ = s.UpsertExtMessagesQuota(ctx, orgA, a2.ID, user, f2.ID, many[:2], q)
	if r.Stopped != "" || r.Inserted != 2 {
		t.Fatalf("account a2: %+v", r)
	}
	// …and a different org is not affected by org A's usage at all.
	r, _ = s.UpsertExtMessagesQuota(ctx, orgB, b1.ID, newID(), fb.ID, many, ExtQuota{OrgBytes: one.StoredBytes * 100})
	if r.Stopped != "" || r.Inserted != len(many) {
		t.Fatalf("org B: %+v", r)
	}
	if ub, _ := s.GetExtUsage(ctx, orgB); ub.MessageCount != int64(len(many)) {
		t.Fatalf("%+v", ub)
	}
}

func TestOrgPurgeRemovesQuotaAndEntitlementState(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org, user := newID(), newID()
	a, _ := s.CreateExtAccount(ctx, extAcctInput(org, user, "purge@example.com"))
	f := seedFolder(t, s, org, a)
	_, _ = s.UpsertExtMessages(ctx, org, a.ID, user, f.ID, []ExtMessageIn{quotaMsg(1, "x")})
	_ = s.UpsertExtOrgState(ctx, ExtOrgState{OrgID: org, Plan: "enterprise", Source: "auth-svc"})
	if _, err := s.PurgeOrg(ctx, org); err != nil {
		t.Fatal(err)
	}
	for _, tbl := range []string{"ext_mail_accounts", "ext_mail_messages", "ext_mail_org_usage", "ext_mail_org_state"} {
		var n int
		_ = s.withBypass(ctx, func(tx pgx.Tx) error {
			return tx.QueryRow(ctx, `SELECT count(*) FROM `+tbl+` WHERE org_id = $1`, org).Scan(&n)
		})
		if n != 0 {
			t.Errorf("%s still holds %d rows after the org was purged", tbl, n)
		}
	}
}
