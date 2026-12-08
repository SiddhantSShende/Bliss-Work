// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package metrics holds the Prometheus instruments for external mail. Labels are
// all low-cardinality enums (outcome, provider, verdict) — never an account, org,
// user or address, which would be both unbounded and personal data.
package metrics

import (
	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/promauto"
)

var (
	SyncRuns = promauto.NewCounterVec(prometheus.CounterOpts{
		Name: "extmail_sync_runs_total", Help: "Account sync passes by outcome (ok or an error code)."}, []string{"outcome"})
	SyncSeconds = promauto.NewHistogram(prometheus.HistogramOpts{
		Name: "extmail_sync_duration_seconds", Help: "Wall-clock duration of one account sync pass.",
		Buckets: prometheus.ExponentialBuckets(0.1, 2.5, 10)})
	MessagesIngested = promauto.NewCounter(prometheus.CounterOpts{
		Name: "extmail_messages_ingested_total", Help: "New external messages stored."})
	MessagesRemoved = promauto.NewCounter(prometheus.CounterOpts{
		Name: "extmail_messages_removed_total", Help: "Local copies dropped because the provider removed the message."})
	SyncInflight = promauto.NewGauge(prometheus.GaugeOpts{
		Name: "extmail_sync_inflight", Help: "Accounts being synchronised right now."})
	SendResults = promauto.NewCounterVec(prometheus.CounterOpts{
		Name: "extmail_send_results_total", Help: "Outgoing delivery attempts by result (sent, retry, failed)."}, []string{"result"})
	AttachmentVerdicts = promauto.NewCounterVec(prometheus.CounterOpts{
		Name: "extmail_attachment_verdicts_total", Help: "Attachment download decisions by verdict."}, []string{"verdict"})
	ScannerUp = promauto.NewGauge(prometheus.GaugeOpts{
		Name: "extmail_scanner_up", Help: "1 when the malware scanner answered its last health probe, else 0."})
	OAuthResults = promauto.NewCounterVec(prometheus.CounterOpts{
		Name: "extmail_oauth_results_total", Help: "OAuth callback outcomes by provider and outcome."}, []string{"provider", "outcome"})
	QuotaBlocked = promauto.NewCounterVec(prometheus.CounterOpts{
		Name: "extmail_quota_blocked_total", Help: "Sync passes that stopped ingesting because a storage quota was reached, by scope (org, account)."}, []string{"scope"})
	EntitlementChecks = promauto.NewCounterVec(prometheus.CounterOpts{
		Name: "extmail_entitlement_checks_total", Help: "Periodic auth-svc entitlement lookups by result (ok, org_gone, error)."}, []string{"result"})
	EntitlementPauses = promauto.NewCounterVec(prometheus.CounterOpts{
		Name: "extmail_entitlement_pauses_total", Help: "Accounts held back or stopped mid-pass for lack of entitlement, by reason."}, []string{"reason"})
)
