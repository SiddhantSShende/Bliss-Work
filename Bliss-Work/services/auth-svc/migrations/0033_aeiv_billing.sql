-- 0033_aeiv_billing — per-organization entitlement snapshot for AEIV-billed plans.
--
-- AEIV Global Private Limited is the sole billing authority. BlissWork stores
-- only a SNAPSHOT of what AEIV told it (verified webhook or signed pull API),
-- plus its own 7-day trial and lifecycle bookkeeping. No prices, no plans, no
-- payment data beyond AEIV's opaque payment reference.
--
-- Rollback: rollback/0033_aeiv_billing_down.sql (kept out of migrations/ so the
-- startup runner never executes it).

-- ── Entitlement snapshot (one row per organization) ─────────────────────────
CREATE TABLE IF NOT EXISTS organization_subscriptions (
    org_id                 uuid PRIMARY KEY,
    aeiv_customer_id       text,
    aeiv_subscription_id   text,
    plan_type              text CHECK (plan_type IN ('trial', 'monthly', 'annual')),
    subscription_status    text NOT NULL DEFAULT 'TRIAL_ACTIVE'
        CHECK (subscription_status IN (
            'TRIAL_ACTIVE', 'TRIAL_EXPIRED', 'ACTIVE', 'RENEWAL_DUE',
            'PAYMENT_PENDING', 'PAST_DUE', 'SUSPENDED', 'CANCELLED',
            'DELETION_PENDING', 'DELETED')),
    aeiv_status            text,
    grants_access          boolean NOT NULL DEFAULT false,
    member_limit           integer NOT NULL DEFAULT 9 CHECK (member_limit >= 0),
    trial_started_at       timestamptz,
    trial_ends_at          timestamptz,
    current_period_start   timestamptz,
    current_period_end     timestamptz,
    next_billing_date      timestamptz,
    cancel_at_period_end   boolean NOT NULL DEFAULT false,
    grace_ends_at          timestamptz,
    suspend_at             timestamptz,
    delete_at              timestamptz,
    last_payment_reference text,
    last_event_id          text,
    last_event_version     integer NOT NULL DEFAULT 0,
    over_limit             boolean NOT NULL DEFAULT false,
    created_at             timestamptz NOT NULL DEFAULT now(),
    updated_at             timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_org_subs_status ON organization_subscriptions (subscription_status);
CREATE INDEX IF NOT EXISTS idx_org_subs_aeiv_sub ON organization_subscriptions (aeiv_subscription_id);
CREATE INDEX IF NOT EXISTS idx_org_subs_suspend_at ON organization_subscriptions (suspend_at)
    WHERE suspend_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_org_subs_delete_at ON organization_subscriptions (delete_at)
    WHERE delete_at IS NOT NULL;
SELECT apply_org_isolation('organization_subscriptions');

-- ── Inbox of AEIV events (store first, then process) ────────────────────────
-- org_id is NULL for events naming an unknown organization (status 'orphaned');
-- those rows are visible only under app.bypass_rls, which the receiver and the
-- worker use.
CREATE TABLE IF NOT EXISTS billing_events (
    event_id             text PRIMARY KEY,
    org_id               uuid,
    organization_ref     text,
    aeiv_subscription_id text,
    event_type           text NOT NULL,
    version              integer,
    payload              jsonb NOT NULL,
    signature_status     text NOT NULL DEFAULT 'verified'
        CHECK (signature_status IN ('verified', 'pulled')),
    processing_status    text NOT NULL DEFAULT 'received'
        CHECK (processing_status IN ('received', 'processed', 'stale', 'conflict', 'orphaned', 'failed')),
    retry_count          integer NOT NULL DEFAULT 0,
    received_at          timestamptz NOT NULL DEFAULT now(),
    processed_at         timestamptz,
    next_retry_at        timestamptz,
    error                text
);
CREATE INDEX IF NOT EXISTS idx_billing_events_org ON billing_events (org_id, received_at);
CREATE INDEX IF NOT EXISTS idx_billing_events_pending ON billing_events (next_retry_at)
    WHERE processing_status IN ('received', 'failed');
SELECT apply_org_isolation('billing_events');

-- ── Scheduled organization deletion (billing-driven) ────────────────────────
CREATE TABLE IF NOT EXISTS organization_deletion_jobs (
    id            uuid PRIMARY KEY,
    org_id        uuid NOT NULL,
    scheduled_at  timestamptz NOT NULL,
    reason        text NOT NULL,
    status        text NOT NULL DEFAULT 'scheduled'
        CHECK (status IN ('scheduled', 'cancelled', 'running', 'completed', 'failed')),
    steps         jsonb NOT NULL DEFAULT '{}'::jsonb,
    attempts      integer NOT NULL DEFAULT 0,
    last_error    text,
    aeiv_notified_at timestamptz,
    cancelled_at  timestamptz,
    completed_at  timestamptz,
    created_at    timestamptz NOT NULL DEFAULT now()
);
-- At most one live job per organization.
CREATE UNIQUE INDEX IF NOT EXISTS uq_org_deletion_live ON organization_deletion_jobs (org_id)
    WHERE status IN ('scheduled', 'running', 'failed');
CREATE INDEX IF NOT EXISTS idx_org_deletion_due ON organization_deletion_jobs (scheduled_at)
    WHERE status IN ('scheduled', 'failed');
SELECT apply_org_isolation('organization_deletion_jobs');

-- ── Notification ledger: each notice goes out once per (org, kind, dedup key) ─
CREATE TABLE IF NOT EXISTS billing_notifications (
    org_id     uuid NOT NULL,
    kind       text NOT NULL,
    dedup_key  text NOT NULL,
    sent_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, kind, dedup_key)
);
SELECT apply_org_isolation('billing_notifications');

-- ── Audit of hand-over tokens minted for AEIV ───────────────────────────────
CREATE TABLE IF NOT EXISTS billing_handover_tokens (
    jti        text PRIMARY KEY,
    org_id     uuid NOT NULL,
    admin_id   uuid NOT NULL,
    purpose    text NOT NULL CHECK (purpose IN ('checkout', 'manage')),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_handover_org ON billing_handover_tokens (org_id, created_at);
SELECT apply_org_isolation('billing_handover_tokens');

-- ── Audit of every state transition ─────────────────────────────────────────
CREATE TABLE IF NOT EXISTS subscription_transitions (
    id          bigserial PRIMARY KEY,
    org_id      uuid NOT NULL,
    from_status text,
    to_status   text NOT NULL,
    trigger     text NOT NULL,
    event_id    text,
    at          timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_sub_transitions_org ON subscription_transitions (org_id, at);
SELECT apply_org_isolation('subscription_transitions');

-- ── Pre-existing organizations: trial starts at deployment ──────────────────
-- (owner-confirmed default; nobody is cut off). Organizations created after
-- this ships get their row from the create_org transaction.
INSERT INTO organization_subscriptions
    (org_id, plan_type, subscription_status, member_limit, trial_started_at, trial_ends_at)
SELECT id, 'trial', 'TRIAL_ACTIVE', 9, now(), now() + interval '7 days'
FROM orgs
WHERE deleted_at IS NULL
ON CONFLICT (org_id) DO NOTHING;

-- ── Retire the credit-based plan label ──────────────────────────────────────
-- orgs.plan (0006) was never set to anything but its default and is no longer
-- the source of entitlement; it is left in place (applied migrations are not
-- edited) and ignored.
