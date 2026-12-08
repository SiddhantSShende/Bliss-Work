package syncer

import (
	"context"
	"errors"
	"sort"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/limitconn"
	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/store"
)

// maxMirroredFolders bounds how many folders of one account are synchronised.
const maxMirroredFolders = 500

// windowStart is the oldest day we mirror, at UTC midnight. Day granularity is
// what IMAP SINCE offers, and using the same boundary for the search and the
// prune means a message is never fetched only to be pruned on the same pass.
func windowStart(now time.Time, retentionDays int) time.Time {
	t := now.UTC().AddDate(0, 0, -retentionDays)
	return time.Date(t.Year(), t.Month(), t.Day(), 0, 0, 0, 0, time.UTC)
}

// classify turns a failure into an account state and a retry decision. The
// detail is a short machine code — never the error text, which a remote server
// controls and which may echo credentials.
func (w *Worker) classify(a store.ExtAccountWork, err error) store.ExtSyncResult {
	retry := w.backoff(a.ConsecutiveFailures)
	transient := func(code string) store.ExtSyncResult {
		if a.ConsecutiveFailures+1 >= w.cfg.MaxFailures {
			return store.ExtSyncResult{Status: "error", Detail: code}
		}
		return store.ExtSyncResult{Status: "active", Detail: code, Retry: retry}
	}
	switch {
	case errors.Is(err, imapc.ErrAuth), errors.Is(err, ErrGrantRevoked):
		return store.ExtSyncResult{Status: "needs_reauth", Detail: "auth_failed"}
	case errors.Is(err, netguard.ErrBlocked):
		return store.ExtSyncResult{Status: "error", Detail: "blocked_host"}
	case errors.Is(err, imapc.ErrInsecure):
		return transient("tls_failed")
	case errors.Is(err, errTokenUnavailable):
		return transient("token_unavailable")
	case errors.Is(err, context.DeadlineExceeded):
		return transient("timeout")
	case errors.Is(err, context.Canceled):
		// Shutdown. Retry soon; this is not the account's fault.
		return store.ExtSyncResult{Status: "active", Detail: "interrupted", Retry: 30 * time.Second}
	}
	return transient("unreachable")
}

// SyncAccount runs one full pass over an account.
func (w *Worker) SyncAccount(ctx context.Context, a store.ExtAccountWork) (store.ExtSyncResult, store.ExtSyncCounts) {
	var counts store.ExtSyncCounts
	cfg, err := w.imapConfig(ctx, a)
	if err != nil {
		return w.classify(a, err), counts
	}
	c, err := imapc.Dial(ctx, cfg)
	if err != nil {
		return w.classify(a, err), counts
	}
	defer c.Close()

	folders, err := c.ListFolders()
	if err != nil {
		return w.classify(a, err), counts
	}
	var todo []*store.ExtFolder
	for _, f := range folders {
		if !f.Selectable {
			continue
		}
		rec, err := w.store.UpsertExtFolder(ctx, a.OrgID, a.ID, f.Name, string(f.Role))
		if err != nil {
			return w.classify(a, err), counts
		}
		if rec.Mirrored && len(todo) < maxMirroredFolders {
			todo = append(todo, rec)
		}
	}
	// Inbox first: it is what the member is waiting to see.
	sort.SliceStable(todo, func(i, j int) bool { return roleRank(todo[i].Role) < roleRank(todo[j].Role) })

	retention := a.RetentionDays
	if m := w.cfg.MaxRetentionDays; m > 0 && retention > m {
		retention = m // org-level retention policy
	}
	window := windowStart(w.cfg.Now(), retention)
	// Retention runs BEFORE ingest: aged-out mail is released first, so a mailbox at
	// its quota can make room for new mail instead of being stuck behind old mail.
	// (Local mirror only — nothing is ever deleted at the provider.)
	if _, err := w.store.PruneExtMessages(ctx, a.OrgID, a.ID, window); err != nil {
		w.log.Warn("prune failed", "account", a.ID)
	}
	for _, f := range todo {
		if err := ctx.Err(); err != nil {
			return w.classify(a, err), counts
		}
		if err := w.syncFolder(ctx, c, a, f, window, &counts); err != nil {
			code := "folder_failed"
			if errors.Is(err, context.DeadlineExceeded) || errors.Is(err, context.Canceled) {
				return w.classify(a, err), counts
			}
			if serr := w.store.SetExtFolderState(ctx, a.OrgID, f.ID, store.ExtFolderState{
				UIDValidity: f.UIDValidity, HighestUID: f.HighestUID, HighestModSeq: f.HighestModSeq, Err: code}); serr != nil {
				w.log.Error("folder state write failed", "account", a.ID, "folder", f.ID, "err", serr)
			}
			// Only a classified code is logged: the error text can carry strings the
			// remote server chose (mailbox names, usernames, certificate subjects).
			w.log.Warn("folder sync failed", "account", a.ID, "folder", f.ID, "class", errClass(err))
			if c.Broken() {
				return w.classify(a, err), counts
			}
			return store.ExtSyncResult{Status: "active", Detail: code, Retry: w.backoff(a.ConsecutiveFailures)}, counts
		}
		if err := w.store.ExtendExtLease(ctx, a.ID, w.cfg.WorkerID, w.cfg.Lease); err != nil {
			return store.ExtSyncResult{Status: "active", Detail: "lease_lost", Retry: time.Minute}, counts
		}
	}
	res := store.ExtSyncResult{Status: "active", OK: true, Retry: w.jitter(w.cfg.SyncEvery)}
	switch {
	case counts.QuotaScope == store.QuotaOrg:
		res.Detail = "org_quota_exceeded"
	case counts.QuotaScope == store.QuotaAccount:
		res.Detail = "account_quota_exceeded"
	case counts.OverQuota:
		res.Detail = "quota_exceeded"
	}
	if counts.QuotaScope != "" {
		metrics.QuotaBlocked.WithLabelValues(counts.QuotaScope).Inc()
	}
	return res, counts
}

// errClass names a failure without quoting it.
func errClass(err error) string {
	switch {
	case errors.Is(err, limitconn.ErrBudget):
		return "read_budget"
	case errors.Is(err, imapc.ErrTooManyMessages):
		return "too_many_messages"
	case errors.Is(err, imapc.ErrTooLarge):
		return "too_large"
	case errors.Is(err, imapc.ErrAuth):
		return "auth"
	case errors.Is(err, context.DeadlineExceeded):
		return "timeout"
	case errors.Is(err, context.Canceled):
		return "cancelled"
	}
	return "error"
}

func (w *Worker) jitter(d time.Duration) time.Duration {
	return d + time.Duration((randFloat()-0.5)*0.2*float64(d))
}

func roleRank(r string) int {
	switch r {
	case "inbox":
		return 0
	case "sent":
		return 1
	case "drafts":
		return 2
	case "archive":
		return 3
	}
	return 4
}
