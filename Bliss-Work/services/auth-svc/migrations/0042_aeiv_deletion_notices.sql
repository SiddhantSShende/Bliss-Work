-- 0042_aeiv_deletion_notices -- a DURABLE, retried notice to AEIV that BlissWork deleted an organisation.
--
-- AEIV owns the Razorpay subscription; BlissWork owns the organisation. When BlissWork permanently deletes an organisation
-- (user-requested purge OR the billing-driven deletion executor) it must tell AEIV, through AEIV's documented, idempotent
-- `POST /organizations/{organization_ref}/deleted`, so AEIV stops charging for something that no longer exists. Until now nothing
-- sent that call for the purge path and the executor sent it once, best effort. A row here is written IN THE SAME TRANSACTION as
-- the purge (so a crash loses nothing), and delivered by billing-sync with bounded back-off and an alert on permanent failure.
-- The notice carries no data and gives AEIV no authority over BlissWork's data: it is only an announcement.
--
-- Additive and rollback-safe (rollback/0042_aeiv_deletion_notices_down.sql, outside migrations/).
CREATE TABLE IF NOT EXISTS aeiv_deletion_notices (
    org_id           uuid        PRIMARY KEY,               -- one notice per organisation: duplicates are impossible
    status           text        NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'sending', 'delivered', 'failed_permanent')),
    attempts         integer     NOT NULL DEFAULT 0,
    next_attempt_at  timestamptz NOT NULL DEFAULT now(),    -- also the lease of a `sending` row: a crashed sender is retried
    last_attempt_at  timestamptz,
    last_error       text,
    delivered_at     timestamptz,
    response         jsonb,
    created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_aeiv_deletion_notices_due ON aeiv_deletion_notices (next_attempt_at)
    WHERE status IN ('pending', 'sending');
SELECT apply_org_isolation('aeiv_deletion_notices');
