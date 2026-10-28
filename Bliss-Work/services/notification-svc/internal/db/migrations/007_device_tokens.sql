-- Push (FCM) device registrations. Idempotent; executed on startup.
--
-- One row per (user, install). `device_id` is a stable per-install id minted by
-- the app, so an FCM token that ROTATES replaces its own row instead of piling
-- up stale ones. `token` is globally unique: a token identifies one physical
-- install, so when a different user signs in on the same phone the row moves to
-- them (see the upsert in internal/push/store.go) rather than the previous user
-- continuing to receive the new user's notifications.
CREATE TABLE IF NOT EXISTS device_tokens (
    id           uuid PRIMARY KEY,
    org_id       uuid NOT NULL,
    user_id      uuid NOT NULL,
    device_id    text NOT NULL,
    token        text NOT NULL,
    platform     text NOT NULL DEFAULT 'android',
    app_version  text NULL,
    is_active    boolean NOT NULL DEFAULT true,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT device_tokens_token_key UNIQUE (token),
    CONSTRAINT device_tokens_user_device_key UNIQUE (user_id, device_id)
);

CREATE INDEX IF NOT EXISTS idx_device_tokens_user_active
    ON device_tokens (user_id)
    WHERE is_active;
