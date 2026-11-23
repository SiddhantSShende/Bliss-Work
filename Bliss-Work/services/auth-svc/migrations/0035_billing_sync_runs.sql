-- 0035_billing_sync_runs — one row per execution of app.jobs.billing_sync.
--
-- The job's only durable memory: when it last ran, whether it finished, and what it
-- did. It exists so "is the lifecycle tick actually running?" is answerable from the
-- database (health check, alerting, an operator) instead of from log archaeology.
-- It holds no organization data, so it is not org-scoped (no RLS); rows older than
-- 30 days are pruned by the job itself.
--
-- Rollback: rollback/0035_billing_sync_runs_down.sql

CREATE TABLE IF NOT EXISTS billing_sync_runs (
    id          uuid PRIMARY KEY,
    started_at  timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    -- running: in progress (or crashed: the next run marks it abandoned while it holds the lock)
    -- ok: everything succeeded   degraded: the lifecycle tick completed but a part failed (e.g. AEIV unreachable)
    -- failed: the tick itself did not complete   abandoned: a run that never finished
    status      text NOT NULL DEFAULT 'running'
        CHECK (status IN ('running', 'ok', 'degraded', 'failed', 'abandoned')),
    stats       jsonb NOT NULL DEFAULT '{}'::jsonb,
    error       text
);
CREATE INDEX IF NOT EXISTS idx_billing_sync_runs_started ON billing_sync_runs (started_at DESC);
