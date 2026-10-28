-- 0023_admin_panel — platform-admin operational state.
--
-- These are PLATFORM-WIDE tables, not org data: a Super Admin is the single
-- operator credential minted by routes/super_admin.py (no `users`/`orgs` row,
-- sentinel org id in the token). They therefore carry no org_id and, unlike
-- users/orgs/audit_log, are deliberately NOT under org RLS — the only caller is
-- a route gated by require_super_admin, and an org token can never reach it.
--
-- Analytics themselves are NOT stored here. This migration only adds the state
-- an operator writes (exemptions, alerts, integration status, admin audit).
-- Read-only analytics are aggregated from the owning service databases
-- (authdb for accounts, telemetrydb for activity, billingdb when configured);
-- see app/admin/db.py. Nothing in this file fabricates a metric.

-- ── Exemptions: free access granted without a credit charge ─────────────────
-- Status is DERIVED from revoked_at + starts_at/expires_at at read time rather
-- than stored, so a scheduled exemption becomes active and an expired one
-- expires without a background job that can fall behind.
--
-- Precedence (implemented in app/admin/exemptions.py, documented here because
-- it is a policy decision, not an implementation detail):
--     feature > module > user > workspace
-- The MOST SPECIFIC active exemption wins. A user/workspace exemption covers
-- every module and feature within that subject; a module exemption covers all
-- features in that module; a feature exemption covers exactly that feature.
-- Overlapping rows at the SAME scope/target/module/feature are rejected while
-- either is live, so two grants cannot stack into a double benefit.
CREATE TABLE IF NOT EXISTS admin_exemptions (
    id                uuid PRIMARY KEY,
    scope             text NOT NULL
                      CHECK (scope IN ('user', 'workspace', 'module', 'feature')),
    user_id           uuid,
    workspace_id      uuid,
    module_key        text,
    feature_key       text,
    starts_at         timestamptz NOT NULL DEFAULT now(),
    expires_at        timestamptz,
    usage_limit       bigint CHECK (usage_limit IS NULL OR usage_limit > 0),
    usage_count       bigint NOT NULL DEFAULT 0 CHECK (usage_count >= 0),
    reason            text NOT NULL,
    created_by        text NOT NULL,
    created_by_email  text,
    approved_by       text NOT NULL,
    approved_by_email text,
    approved_at       timestamptz NOT NULL DEFAULT now(),
    revoked_by        text,
    revoked_by_email  text,
    revoked_at        timestamptz,
    revoke_reason     text,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT admin_exemptions_expiry_after_start
        CHECK (expires_at IS NULL OR expires_at > starts_at),
    CONSTRAINT admin_exemptions_target_present CHECK (
        (scope = 'user'      AND user_id IS NOT NULL AND workspace_id IS NULL)
     OR (scope = 'workspace' AND workspace_id IS NOT NULL AND user_id IS NULL)
     OR (scope = 'module'    AND module_key IS NOT NULL)
     OR (scope = 'feature'   AND module_key IS NOT NULL AND feature_key IS NOT NULL)
    )
);

-- The overlap check runs under an advisory lock on this key (see
-- app/admin/exemptions.py). Keeping the expression as a plain column makes the
-- lock key deterministic and lets the list endpoint group/filter on it.
ALTER TABLE admin_exemptions
    ADD COLUMN IF NOT EXISTS exemption_key text
    GENERATED ALWAYS AS (
        scope || ':' ||
        COALESCE(user_id::text, workspace_id::text, '') || ':' ||
        COALESCE(module_key, '') || ':' ||
        COALESCE(feature_key, '')
    ) STORED;

CREATE INDEX IF NOT EXISTS idx_admin_exemptions_live
    ON admin_exemptions (scope, user_id, workspace_id, module_key, feature_key)
    WHERE revoked_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_admin_exemptions_expiry
    ON admin_exemptions (expires_at)
    WHERE revoked_at IS NULL AND expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_admin_exemptions_created
    ON admin_exemptions (created_at DESC);

-- ── Immutable/tamper-evident admin audit log ────────────────────────────────
-- Same hash-chain idea as auth-svc's org audit_log (migration 0004), but
-- platform-scoped and owned by the admin surface. entry_hash =
-- SHA256(prev_hash || canonical(actor, action, target, outcome, at, meta)).
-- A row is never updated; revocation is a NEW row in the exemption table plus
-- an audit entry, so history cannot be rewritten in place.
CREATE TABLE IF NOT EXISTS admin_audit_log (
    id           uuid PRIMARY KEY,
    actor_id     text NOT NULL,
    actor_email  text,
    action       text NOT NULL,
    target_type  text,
    target_id    text,
    outcome      text NOT NULL DEFAULT 'success'
                 CHECK (outcome IN ('success', 'failure')),
    meta         jsonb NOT NULL DEFAULT '{}'::jsonb,
    prev_hash    bytea,
    entry_hash   bytea NOT NULL,
    at           timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_admin_audit_at ON admin_audit_log (at DESC);
CREATE INDEX IF NOT EXISTS idx_admin_audit_action ON admin_audit_log (action, at DESC);
CREATE INDEX IF NOT EXISTS idx_admin_audit_target ON admin_audit_log (target_type, target_id, at DESC);

-- ── Alerts ──────────────────────────────────────────────────────────────────
-- dedupe_key makes a scan idempotent: re-running it bumps last_seen_at/occurrences
-- instead of creating a second row for the same still-open condition.
CREATE TABLE IF NOT EXISTS admin_alerts (
    id              uuid PRIMARY KEY,
    dedupe_key      text NOT NULL UNIQUE,
    type            text NOT NULL,
    severity        text NOT NULL DEFAULT 'warning'
                    CHECK (severity IN ('info', 'warning', 'critical')),
    title           text NOT NULL,
    detail          text NOT NULL,
    status          text NOT NULL DEFAULT 'open'
                    CHECK (status IN ('open', 'acknowledged', 'resolved')),
    occurrences     integer NOT NULL DEFAULT 1,
    first_seen_at   timestamptz NOT NULL DEFAULT now(),
    last_seen_at    timestamptz NOT NULL DEFAULT now(),
    acknowledged_by text,
    acknowledged_at timestamptz,
    resolved_by     text,
    resolved_at     timestamptz,
    meta            jsonb NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX IF NOT EXISTS idx_admin_alerts_status
    ON admin_alerts (status, severity, last_seen_at DESC);

-- Operator-tunable thresholds. Keys are deliberately plain text so a new check
-- does not need a schema migration; the scanner validates the values it reads.
CREATE TABLE IF NOT EXISTS admin_alert_settings (
    key        text PRIMARY KEY,
    value      jsonb NOT NULL,
    updated_by text,
    updated_at timestamptz NOT NULL DEFAULT now()
);
INSERT INTO admin_alert_settings (key, value) VALUES
    ('credit_spike_pct',                 '100'::jsonb),
    ('failed_payment_count',              '3'::jsonb),
    ('failed_login_count',                '10'::jsonb),
    ('activity_drop_pct',                 '50'::jsonb),
    ('exemption_expiry_days',             '7'::jsonb),
    ('download_failure_count',            '10'::jsonb)
ON CONFLICT (key) DO NOTHING;

-- ── Integration/provider connection state ───────────────────────────────────
-- status is an HONEST connection state. No metrics are stored here: a provider
-- that is not connected has no follower count, and the API returns null rather
-- than a fabricated zero that looks like a real measurement.
CREATE TABLE IF NOT EXISTS admin_integrations (
    provider        text PRIMARY KEY,
    category        text NOT NULL,
    status          text NOT NULL DEFAULT 'not_connected'
                    CHECK (status IN ('not_connected', 'connected', 'error')),
    account_label   text,
    last_sync_at    timestamptz,
    last_sync_error text,
    setup_hint      text NOT NULL DEFAULT '',
    updated_at      timestamptz NOT NULL DEFAULT now()
);
INSERT INTO admin_integrations (provider, category, setup_hint) VALUES
    ('x',         'social', 'Connect an official X API app with read-only analytics scopes.'),
    ('linkedin',  'social', 'Connect a LinkedIn organization page with the official Marketing API.'),
    ('facebook',  'social', 'Connect a Facebook Page via the official Graph API with analytics permissions.'),
    ('instagram', 'social', 'Connect an Instagram Business account through the official Graph API.'),
    ('youtube',   'social', 'Connect a YouTube channel via the official YouTube Data API.'),
    ('geoip',     'geography', 'Configure a licensed IP-to-country database; no precise location is derived.'),
    ('visitor',   'acquisition', 'Instrument the public website with a consent-gated first-party page-view beacon.'),
    ('downloads', 'distribution', 'Instrument signed installer download endpoints to emit attempt/success events.')
ON CONFLICT (provider) DO NOTHING;

-- ── General operator settings ───────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS admin_settings (
    key        text PRIMARY KEY,
    value      jsonb NOT NULL,
    updated_by text,
    updated_at timestamptz NOT NULL DEFAULT now()
);
INSERT INTO admin_settings (key, value) VALUES
    ('retention_days', '365'::jsonb),
    ('attribution_note', '"Platform is derived from telemetry session source and the coarse device_label; Android app sessions are not yet instrumented."'::jsonb)
ON CONFLICT (key) DO NOTHING;
