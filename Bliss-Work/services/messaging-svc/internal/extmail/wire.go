// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package extmail assembles the external-mailbox feature from its parts and runs
// its background work. Everything here is inert unless EXTMAIL_ENABLED.
package extmail

import (
	"context"
	"log/slog"
	"sync"
	"time"

	"github.com/task-board/messaging-svc/internal/config"
	"github.com/task-board/messaging-svc/internal/extmail/entitle"
	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/service"
	"github.com/task-board/messaging-svc/internal/extmail/syncer"
	"github.com/task-board/messaging-svc/internal/store"
)

// Feature is the assembled external-mail subsystem.
type Feature struct {
	Service *service.Service
	Sync    *syncer.Worker
	Sender  *service.Sender
	Reval   *entitle.Revalidator
	Scanner scan.Scanner
	cfg     config.ExtMailConfig
	st      *store.Store
	log     *slog.Logger
}

// Build wires the feature from configuration.
//
// suspended is the platform's org-suspension flag (the Redis flag the JWT guard
// reads); nil disables that source, leaving the DB-recorded suspension from auth-svc.
func Build(cfg config.ExtMailConfig, st *store.Store, log *slog.Logger, suspended func(context.Context, string) bool) *Feature {
	policy := netguard.Policy{AllowPrivate: cfg.AllowPrivateHosts}
	if cfg.AllowPrivateHosts {
		log.Warn("EXTMAIL_ALLOW_PRIVATE_HOSTS is set: the SSRF guard is OFF. Development only.")
	}
	oc := &oauth.Client{Apps: map[string]oauth.App{}}
	if cfg.GoogleClientID != "" {
		oc.Apps[oauth.Gmail] = oauth.App{ClientID: cfg.GoogleClientID, ClientSecret: cfg.GoogleClientSecret}
	}
	if cfg.MicrosoftClientID != "" {
		oc.Apps[oauth.Microsoft] = oauth.App{ClientID: cfg.MicrosoftClientID, ClientSecret: cfg.MicrosoftClientSecret, Tenant: cfg.MicrosoftTenant}
	}
	var scanner scan.Scanner = scan.None{}
	if cfg.ClamAVAddr != "" {
		scanner = &scan.ClamAV{Addr: cfg.ClamAVAddr, Timeout: 60 * time.Second, MaxBytes: cfg.AttachmentMax}
	} else {
		log.Warn("EXTMAIL_CLAMAV_ADDR is not set: external attachments will be REFUSED (fail closed) until a scanner is configured")
	}
	tokens := &oauth.Source{Store: st, Client: oc}
	checker := &entitle.Checker{Store: st, FreeProviders: cfg.FreeProviders, MaxPlanAge: cfg.EntitlementMaxAge, Suspended: suspended}
	auth := &entitle.AuthClient{BaseURL: cfg.AuthURL, Token: cfg.AuthToken}
	if !auth.Configured() {
		log.Warn("EXTMAIL_AUTH_URL / EXTMAIL_AUTH_INTERNAL_TOKEN not set: plan changes can only be learned from members' tokens, so plan-gated mailboxes will pause as 'entitlement_unverified' for orgs nobody has logged into recently")
	}
	svc := &service.Service{
		Store: st, OAuth: oc, Tokens: tokens, Scanner: scanner, Policy: policy, Log: log, Checker: checker, Auth: auth,
		Cfg: service.Config{FreeProviders: cfg.FreeProviders, RedirectBase: cfg.OAuthRedirectBase, WebBase: cfg.WebBase,
			AttachmentMax: cfg.AttachmentMax, SendPerDay: cfg.SendPerDay, MaxRetentionDays: cfg.MaxRetentionDays,
			SendAttachmentsMax: cfg.SendAttachmentsMax, OrgStagedMax: cfg.OrgStagedMaxBytes},
	}
	return &Feature{
		Service: svc, Scanner: scanner, cfg: cfg, st: st, log: log,
		Sync: syncer.New(st, tokens, syncer.Config{
			Concurrency: cfg.SyncConcurrency, PerHost: cfg.PerHostLimit, SyncEvery: cfg.SyncInterval, Policy: policy, Logger: log,
			Checker: checker, EntitlementEvery: cfg.EntitlementWatch,
			Quota: store.ExtQuota{OrgBytes: cfg.OrgMaxBytes, AccountBytes: cfg.AccountMaxBytes}, MaxRetentionDays: cfg.MaxRetentionDays}),
		Sender: &service.Sender{Service: svc, Concurrency: cfg.SyncConcurrency, Log: log},
		Reval:  &entitle.Revalidator{Store: st, Auth: auth, Checker: checker, Every: cfg.EntitlementEvery, Log: log},
	}
}

// Run starts the sync worker, the sender and the maintenance loop, and returns
// when ctx is cancelled and they have stopped.
func (f *Feature) Run(ctx context.Context) {
	f.log.Info("external mail workers starting",
		"sync_interval", f.cfg.SyncInterval.String(), "concurrency", f.cfg.SyncConcurrency, "scanner", f.Scanner.Name())
	var wg sync.WaitGroup
	for _, fn := range []func(context.Context){f.Sync.Run, f.Sender.Run, f.Reval.Run, f.maintain} {
		wg.Add(1)
		go func() { defer wg.Done(); fn(ctx) }()
	}
	wg.Wait()
}

// maintain probes the scanner (for the extmail_scanner_up gauge and its alert) and
// prunes expired bookkeeping. None of it touches a member's mail.
func (f *Feature) maintain(ctx context.Context) {
	probe := func() {
		pctx, cancel := context.WithTimeout(ctx, 5*time.Second)
		defer cancel()
		if err := f.Scanner.Ping(pctx); err != nil {
			metrics.ScannerUp.Set(0)
			return
		}
		metrics.ScannerUp.Set(1)
	}
	probe()
	hourly := time.NewTicker(time.Hour)
	probeT := time.NewTicker(30 * time.Second)
	defer hourly.Stop()
	defer probeT.Stop()
	prune := func() {
		if _, err := f.st.ReapStagedExtAttachments(ctx); err != nil && ctx.Err() == nil {
			f.log.Warn("reap staged attachments", "err", err)
		}
		if _, err := f.st.PruneExtOAuthStates(ctx); err != nil && ctx.Err() == nil {
			f.log.Warn("prune oauth states", "err", err)
		}
		if _, err := f.st.PruneExtSyncRuns(ctx, 30*24*time.Hour); err != nil && ctx.Err() == nil {
			f.log.Warn("prune sync runs", "err", err)
		}
		if _, err := f.st.PruneExtOutgoing(ctx, 30*24*time.Hour); err != nil && ctx.Err() == nil {
			f.log.Warn("prune outgoing", "err", err)
		}
		if _, err := f.st.ExpireExtAmbiguous(ctx, 7*24*time.Hour); err != nil && ctx.Err() == nil {
			f.log.Warn("expire ambiguous sends", "err", err)
		}
		if _, err := f.st.PruneExtAudit(ctx, 400*24*time.Hour); err != nil && ctx.Err() == nil {
			f.log.Warn("prune audit", "err", err)
		}
	}
	prune()
	for {
		select {
		case <-ctx.Done():
			return
		case <-probeT.C:
			probe()
		case <-hourly.C:
			prune()
		}
	}
}
