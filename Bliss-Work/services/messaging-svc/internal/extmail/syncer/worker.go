// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package syncer mirrors external mailboxes into messaging-svc, asynchronously.
//
// ── Shape ────────────────────────────────────────────────────────────────────
// A polling loop leases due accounts (store.ClaimExtAccounts: FOR UPDATE SKIP
// LOCKED + a lease expiry, so replicas take disjoint sets and a crashed worker's
// accounts are recovered). Each leased account is synced in its own goroutine
// under a global concurrency cap and a per-provider-host connection cap. Nothing
// in the HTTP request path ever calls into this package, so a slow or hung
// provider cannot stall the mail API.
//
// ── What "synced" means ──────────────────────────────────────────────────────
// Per mirrored folder: SELECT read-only (EXAMINE — a sync must never mark mail
// seen), compare UIDVALIDITY (changed ⇒ discard the local mirror, since every
// stored UID now means something else), search the retention window, delete
// local rows the server no longer has, refresh flags changed in other clients,
// and fetch messages that are new. Ingestion is an upsert on
// (folder, UIDVALIDITY, UID), so an interrupted or overlapping sync can never
// duplicate a message. The folder's UID watermark only advances after the whole
// pass succeeded, so a crash simply repeats the pass.
//
// Retention prunes the local mirror only. Nothing here ever deletes, expunges or
// moves mail on the provider.
package syncer

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"log/slog"
	"math/rand/v2"
	"runtime/debug"
	"sync"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/entitle"
	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/store"
)

// TokenSource yields a fresh OAuth access token for an OAuth account (refreshing
// and persisting the grant as needed).
type TokenSource interface {
	AccessToken(ctx context.Context, orgID, accountID string) (string, error)
}

// ErrGrantRevoked means the user's OAuth grant is gone (revoked, expired beyond
// refresh, consent withdrawn). The account needs the user to reconnect.
var ErrGrantRevoked = oauth.ErrGrantRevoked

// Config tunes the worker. Zero values pick production defaults.
type Config struct {
	WorkerID       string
	Concurrency    int           // accounts syncing at once; default 4
	PerHost        int           // simultaneous connections per IMAP host; default 2
	PollEvery      time.Duration // how often to look for due accounts; default 15s
	SyncEvery      time.Duration // interval between syncs of one account; default 5m
	Lease          time.Duration // account lease, extended by heartbeats; default 5m
	AccountTimeout time.Duration // wall-clock cap on one account's pass; default 10m
	BatchSize      int           // messages per DB write; default 25
	BatchBytes     int64         // flush a batch at this many raw bytes; default 16 MiB
	MaxMessage     int64         // larger messages are stored header-only; default 25 MiB
	MaxFailures    int           // consecutive transient failures before 'error'; default 24
	MaxMessages    int           // most messages mirrored per account; default 100000
	HostWait       time.Duration // longest a pass waits for a per-host connection slot; default 30s

	// Checker decides whether an account may be served right now. Default: a Checker
	// with the default plan gate and no suspension source. EntitlementEvery is how
	// often a RUNNING pass re-asks (default 30s) so a downgrade, suspension or
	// deactivation stops work already in flight, not just future work.
	// Quota bounds mirrored bytes per org and per account; MaxRetentionDays caps any
	// account's retention window (org-level retention policy). Zero = unlimited.
	Quota            store.ExtQuota
	MaxRetentionDays int

	Checker          *entitle.Checker
	EntitlementEvery time.Duration

	Policy netguard.Policy
	// TLSRoots trusts a test server's certificate. Production leaves it nil.
	TLSRoots *tls.Config
	Logger   *slog.Logger
	// Now is injectable for tests.
	Now func() time.Time

	afterFlush func() // test hook: runs after each batch is committed
}

func (c *Config) defaults() {
	if c.WorkerID == "" {
		c.WorkerID = fmt.Sprintf("extmail-%d", rand.Uint32())
	}
	set := func(p *int, v int) {
		if *p <= 0 {
			*p = v
		}
	}
	setD := func(p *time.Duration, v time.Duration) {
		if *p <= 0 {
			*p = v
		}
	}
	set(&c.Concurrency, 4)
	set(&c.PerHost, 2)
	set(&c.BatchSize, 25)
	set(&c.MaxFailures, 24)
	setD(&c.PollEvery, 15*time.Second)
	setD(&c.SyncEvery, 5*time.Minute)
	// The lease must outlive the longest pass (AccountTimeout), or a healthy,
	// slow sync would be re-claimed and run twice at once.
	setD(&c.Lease, 15*time.Minute)
	setD(&c.HostWait, 30*time.Second)
	setD(&c.EntitlementEvery, 30*time.Second)
	set(&c.MaxMessages, 100000)
	setD(&c.AccountTimeout, 10*time.Minute)
	if c.BatchBytes <= 0 {
		c.BatchBytes = 16 << 20
	}
	if c.MaxMessage <= 0 {
		c.MaxMessage = 25 << 20
	}
	if c.Logger == nil {
		c.Logger = slog.Default()
	}
	if c.Now == nil {
		c.Now = time.Now
	}
}

// Worker is the sync engine.
type Worker struct {
	store  *store.Store
	tokens TokenSource
	cfg    Config
	hosts  *hostLimiter
	log    *slog.Logger
}

// New builds a worker. tokens may be nil if only password accounts exist.
func New(st *store.Store, tokens TokenSource, cfg Config) *Worker {
	cfg.defaults()
	if cfg.Checker == nil {
		cfg.Checker = &entitle.Checker{Store: st}
	}
	return &Worker{store: st, tokens: tokens, cfg: cfg, hosts: newHostLimiter(cfg.PerHost), log: cfg.Logger.With("component", "extmail-sync")}
}

// Run polls until ctx is cancelled, then waits for in-flight accounts to finish
// their current step (they observe the cancelled context and stop promptly).
func (w *Worker) Run(ctx context.Context) {
	sem := make(chan struct{}, w.cfg.Concurrency)
	var wg sync.WaitGroup
	t := time.NewTicker(w.cfg.PollEvery)
	defer t.Stop()
	for {
		free := w.cfg.Concurrency - len(sem)
		if free > 0 {
			accts, err := w.store.ClaimExtAccounts(ctx, w.cfg.WorkerID, free, w.cfg.Lease, w.cfg.Checker.Gate())
			if err != nil && ctx.Err() == nil {
				w.log.Error("claim failed", "err", err)
			}
			for _, a := range accts {
				sem <- struct{}{}
				wg.Add(1)
				go func() {
					defer wg.Done()
					defer func() { <-sem }()
					w.syncOne(ctx, a)
				}()
			}
		}
		select {
		case <-ctx.Done():
			wg.Wait()
			return
		case <-t.C:
		}
	}
}

// RunOnce claims whatever is due and syncs it to completion. Returns how many
// accounts were processed. For tests and one-shot maintenance runs.
func (w *Worker) RunOnce(ctx context.Context) int {
	accts, err := w.store.ClaimExtAccounts(ctx, w.cfg.WorkerID, w.cfg.Concurrency*4, w.cfg.Lease, w.cfg.Checker.Gate())
	if err != nil {
		w.log.Error("claim failed", "err", err)
		return 0
	}
	var wg sync.WaitGroup
	for _, a := range accts {
		wg.Add(1)
		go func() { defer wg.Done(); w.syncOne(ctx, a) }()
	}
	wg.Wait()
	return len(accts)
}

func (w *Worker) syncOne(ctx context.Context, a store.ExtAccountWork) {
	// A panic while parsing hostile input must cost one account one pass, never
	// the worker (and with it every other member's sync).
	res := store.ExtSyncResult{Status: "active", Detail: "internal_error", Retry: w.backoff(a.ConsecutiveFailures)}
	var counts store.ExtSyncCounts
	runID, _ := w.store.StartExtSyncRun(ctx, a.OrgID, a.ID)
	started := time.Now()
	metrics.SyncInflight.Inc()
	func() {
		defer func() {
			if r := recover(); r != nil {
				w.log.Error("sync panicked", "account", a.ID, "panic", fmt.Sprint(r), "stack", string(debug.Stack()))
			}
		}()
		tctx, tcancel := context.WithTimeout(ctx, w.cfg.AccountTimeout)
		defer tcancel()
		actx, cancel := context.WithCancelCause(tctx)
		defer cancel(nil)
		// Entitlement is re-checked BEFORE any provider traffic (a claim can be
		// seconds old, and suspension is not in the claim query) and then again every
		// EntitlementEvery for as long as the pass runs.
		if d, err := w.cfg.Checker.Check(actx, a.OrgID, a.OwnerUserID, a.Provider); err != nil {
			res = store.ExtSyncResult{Status: "active", Detail: "entitlement_check_failed", Retry: time.Minute}
			return
		} else if !d.OK {
			metrics.EntitlementPauses.WithLabelValues(d.Reason).Inc()
			res = store.ExtSyncResult{Status: "active", PausedReason: d.Reason, Retry: pauseRetry}
			return
		}
		go w.watchEntitlement(actx, cancel, a)
		// Wait for a per-host slot with a bound: an account whose host is
		// monopolised must give its worker slot back, not hold it while blocked.
		release, ok := w.hosts.acquire(actx, a.IMAPHost, w.cfg.HostWait)
		if !ok {
			res = store.ExtSyncResult{Status: "active", Detail: "host_busy", Retry: time.Minute}
			return
		}
		defer release()
		res, counts = w.SyncAccount(actx, a)
		// A pass cut short because the account stopped being entitled is a PAUSE,
		// not a failure: no failure counted, no status change, reason recorded.
		var ie *ineligibleError
		if errors.As(context.Cause(actx), &ie) {
			metrics.EntitlementPauses.WithLabelValues(ie.reason).Inc()
			res = store.ExtSyncResult{Status: "active", PausedReason: ie.reason, Retry: pauseRetry}
		}
	}()

	metrics.SyncInflight.Dec()
	metrics.SyncSeconds.Observe(time.Since(started).Seconds())
	metrics.MessagesIngested.Add(float64(counts.New))
	metrics.MessagesRemoved.Add(float64(counts.Removed))

	// Settle with a context that survives shutdown, so a cancelled pass still
	// releases its lease instead of making the account wait for expiry.
	sctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 15*time.Second)
	defer cancel()
	outcome := "ok"
	if res.PausedReason != "" {
		outcome = "paused_" + res.PausedReason
	} else if !res.OK {
		outcome = res.Detail
	}
	metrics.SyncRuns.WithLabelValues(outcome).Inc()
	if runID != "" {
		if err := w.store.FinishExtSyncRun(sctx, a.OrgID, runID, outcome, res.Detail, counts); err != nil {
			w.log.Warn("finish sync run", "account", a.ID, "err", err)
		}
	}
	if err := w.store.FinishExtAccount(sctx, a, w.cfg.WorkerID, res); err != nil {
		w.log.Warn("finish account", "account", a.ID, "err", err)
	}
	w.log.Info("sync finished", "account", a.ID, "org", a.OrgID, "outcome", outcome, "status", res.Status,
		"new", counts.New, "updated", counts.Updated, "removed", counts.Removed)
}

// pauseRetry is how soon a paused account is looked at again. Reinstatement is
// picked up within this long even if no event announces it.
const pauseRetry = 3 * time.Minute

type ineligibleError struct{ reason string }

func (e *ineligibleError) Error() string { return "account no longer eligible: " + e.reason }

// watchEntitlement cancels a running pass the moment the account stops being
// entitled. It ends with ctx (the pass finishing or being cancelled).
func (w *Worker) watchEntitlement(ctx context.Context, cancel context.CancelCauseFunc, a store.ExtAccountWork) {
	t := time.NewTicker(w.cfg.EntitlementEvery)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			d, err := w.cfg.Checker.Check(ctx, a.OrgID, a.OwnerUserID, a.Provider)
			if err == nil && !d.OK {
				cancel(&ineligibleError{reason: d.Reason})
				return
			}
		}
	}
}

// backoff: SyncEvery doubled per consecutive failure, capped at 6h, ±10% jitter
// so a provider outage does not make every account retry in lock-step.
func (w *Worker) backoff(failures int) time.Duration {
	d := w.cfg.SyncEvery
	for i := 0; i < failures+1 && d < 6*time.Hour; i++ {
		d *= 2
	}
	if d > 6*time.Hour {
		d = 6 * time.Hour
	}
	return d + time.Duration((rand.Float64()-0.5)*0.2*float64(d))
}

// hostLimiter bounds simultaneous connections to one provider host. Providers
// throttle per-user and per-IP; opening a dozen sessions to one host is how an
// account gets rate-limited or locked. Entries are reference-counted and removed
// when idle, so a tenant cycling through hostnames cannot grow the map forever.
type hostLimiter struct {
	mu  sync.Mutex
	per int
	m   map[string]*hostSlot
}

type hostSlot struct {
	ch   chan struct{}
	refs int
}

func newHostLimiter(per int) *hostLimiter { return &hostLimiter{per: per, m: map[string]*hostSlot{}} }

// acquire waits up to `wait` (or until ctx ends) for a slot on host.
func (h *hostLimiter) acquire(ctx context.Context, host string, wait time.Duration) (func(), bool) {
	h.mu.Lock()
	sl, ok := h.m[host]
	if !ok {
		sl = &hostSlot{ch: make(chan struct{}, h.per)}
		h.m[host] = sl
	}
	sl.refs++
	h.mu.Unlock()

	drop := func() {
		h.mu.Lock()
		if sl.refs--; sl.refs == 0 {
			delete(h.m, host)
		}
		h.mu.Unlock()
	}
	t := time.NewTimer(wait)
	defer t.Stop()
	select {
	case sl.ch <- struct{}{}:
		return func() { <-sl.ch; drop() }, true
	case <-t.C:
	case <-ctx.Done():
	}
	drop()
	return nil, false
}

// imapConfig builds the connection settings for an account, fetching an OAuth
// token when needed.
func (w *Worker) imapConfig(ctx context.Context, a store.ExtAccountWork) (imapc.Config, error) {
	cfg := imapc.Config{
		Host: a.IMAPHost, Port: a.IMAPPort, Security: imapc.Security(a.IMAPSecurity),
		Username: a.Username, Policy: w.cfg.Policy,
	}
	if a.AuthKind == "oauth" {
		if w.tokens == nil {
			return cfg, errTokenUnavailable
		}
		tok, err := w.tokens.AccessToken(ctx, a.OrgID, a.ID)
		if err != nil {
			return cfg, err
		}
		cfg.AccessToken = tok
		cfg.Username = a.Email
	} else {
		cfg.Password = a.Secret
	}
	if w.cfg.TLSRoots != nil {
		cfg = cfg.TestTLS(w.cfg.TLSRoots)
	}
	return cfg, nil
}

var errTokenUnavailable = errors.New("token source unavailable")
