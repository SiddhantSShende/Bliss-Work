-- 0047_ext_mail_hardening.sql — entitlement state, storage quotas, delivery
-- reliability and outgoing attachments for external mail.
--
-- ADDITIVE and IDEMPOTENT (Store.Migrate / the test harness re-run every file).
-- The only existing object altered is the CHECK on ext_mail_outgoing.status, which
-- is WIDENED (two new states), never narrowed — rows written by 0046 stay valid.
-- Nothing here deletes data.

-- ── 1. Entitlement state ─────────────────────────────────────────────────────
-- What the background workers know about an org without a JWT. `plan` and
-- `suspended` come from auth-svc (authoritative, refreshed periodically) or, only
-- until auth-svc has answered once, from the plan claim of a member's token.
-- A downgrade/suspension never deletes anything: it flips what is ELIGIBLE, and
-- reinstatement flips it back with no reconnect.
CREATE TABLE IF NOT EXISTS ext_mail_org_state (
    org_id     uuid PRIMARY KEY,
    plan       text NOT NULL,
    suspended  boolean NOT NULL DEFAULT false,
    source     text NOT NULL CHECK (source IN ('auth-svc', 'jwt')),
    checked_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Why an otherwise-active account is not being served right now (machine code).
-- Informational and self-clearing; the account's own `status` is untouched.
ALTER TABLE ext_mail_accounts ADD COLUMN IF NOT EXISTS paused_reason text;

-- ── 2. Storage accounting ────────────────────────────────────────────────────
-- Counters are maintained by TRIGGERS on ext_mail_messages, so every path that
-- adds or removes a message (ingest, retention prune, folder reset, disconnect,
-- org purge, cascades) is counted without each caller remembering to. Quota
-- enforcement takes `SELECT … FOR UPDATE` on the org's usage row, which
-- serialises concurrent ingests for one org: check-then-insert cannot overshoot.
CREATE TABLE IF NOT EXISTS ext_mail_org_usage (
    org_id        uuid PRIMARY KEY,
    stored_bytes  bigint NOT NULL DEFAULT 0 CHECK (stored_bytes >= 0),
    message_count bigint NOT NULL DEFAULT 0 CHECK (message_count >= 0),
    -- Outgoing attachments staged but not yet queued (bytes held in the blob store).
    staged_bytes  bigint NOT NULL DEFAULT 0 CHECK (staged_bytes >= 0),
    updated_at    timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE ext_mail_accounts ADD COLUMN IF NOT EXISTS stored_bytes bigint NOT NULL DEFAULT 0;

CREATE OR REPLACE FUNCTION ext_mail_msg_bytes(m ext_mail_messages) RETURNS bigint
LANGUAGE sql IMMUTABLE AS $$
    SELECT 400::bigint
         + coalesce(octet_length(m.from_addr_enc), 0) + coalesce(octet_length(m.from_name_enc), 0)
         + coalesce(octet_length(m.to_enc), 0)        + coalesce(octet_length(m.cc_enc), 0)
         + coalesce(octet_length(m.subject_enc), 0)   + coalesce(octet_length(m.snippet_enc), 0)
         + coalesce(octet_length(m.body_text_enc), 0) + coalesce(octet_length(m.body_html_enc), 0)
$$;

CREATE OR REPLACE FUNCTION ext_mail_usage_trg() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE b bigint;
BEGIN
    IF TG_OP = 'INSERT' THEN
        b := ext_mail_msg_bytes(NEW);
        INSERT INTO ext_mail_org_usage (org_id, stored_bytes, message_count)
            VALUES (NEW.org_id, b, 1)
            ON CONFLICT (org_id) DO UPDATE
               SET stored_bytes = ext_mail_org_usage.stored_bytes + b,
                   message_count = ext_mail_org_usage.message_count + 1, updated_at = now();
        UPDATE ext_mail_accounts SET stored_bytes = stored_bytes + b WHERE id = NEW.account_id;
        RETURN NEW;
    ELSE
        b := ext_mail_msg_bytes(OLD);
        UPDATE ext_mail_org_usage
           SET stored_bytes = greatest(stored_bytes - b, 0),
               message_count = greatest(message_count - 1, 0), updated_at = now()
         WHERE org_id = OLD.org_id;
        UPDATE ext_mail_accounts SET stored_bytes = greatest(stored_bytes - b, 0) WHERE id = OLD.account_id;
        RETURN OLD;
    END IF;
END $$;

DROP TRIGGER IF EXISTS ext_mail_messages_usage ON ext_mail_messages;
CREATE TRIGGER ext_mail_messages_usage AFTER INSERT OR DELETE ON ext_mail_messages
    FOR EACH ROW EXECUTE FUNCTION ext_mail_usage_trg();

-- Reconcile from the rows themselves (idempotent; correct for a database that
-- already held mail before this migration, and a no-op recompute otherwise).
-- Usage rows are only recomputed for orgs that HAVE messages; staged_bytes is kept.
INSERT INTO ext_mail_org_usage (org_id, stored_bytes, message_count)
    SELECT org_id, sum(ext_mail_msg_bytes(m)), count(*) FROM ext_mail_messages m GROUP BY org_id
ON CONFLICT (org_id) DO UPDATE
    SET stored_bytes = EXCLUDED.stored_bytes, message_count = EXCLUDED.message_count, updated_at = now();
UPDATE ext_mail_accounts a SET stored_bytes = coalesce(
    (SELECT sum(ext_mail_msg_bytes(m)) FROM ext_mail_messages m WHERE m.account_id = a.id), 0);

-- ── 3. Outgoing mail: explicit states, attempts, provider responses ──────────
DO $do$
DECLARE con text;
BEGIN
    SELECT conname INTO con FROM pg_constraint
     WHERE conrelid = 'ext_mail_outgoing'::regclass AND contype = 'c'
       AND pg_get_constraintdef(oid) ILIKE '%status%' AND pg_get_constraintdef(oid) ILIKE '%queued%';
    IF con IS NOT NULL AND pg_get_constraintdef((SELECT oid FROM pg_constraint WHERE conname = con AND conrelid = 'ext_mail_outgoing'::regclass)) ILIKE '%ambiguous%' THEN
        RETURN;
    END IF;
    IF con IS NOT NULL THEN
        EXECUTE format('ALTER TABLE ext_mail_outgoing DROP CONSTRAINT %I', con);
    END IF;
    ALTER TABLE ext_mail_outgoing ADD CONSTRAINT ext_mail_outgoing_status_check CHECK (status IN
        ('queued', 'sending', 'sent', 'failed', 'ambiguous', 'held', 'discarded'));
END
$do$;

-- queued     waiting for a worker
-- sending    a worker holds the lease
-- sent       the provider accepted it (final 2xx reply recorded)
-- failed     definitively not delivered (permanent rejection / retries exhausted)
-- ambiguous  we cannot know whether the provider accepted it (the connection died
--            AFTER the message body was sent). NEVER retried automatically unless
--            the provider's Sent folder proves it was not accepted; otherwise the
--            member decides (resend or discard).
-- held       the org/member is not entitled right now; resumes on reinstatement
-- discarded  the member chose not to resend an ambiguous message
ALTER TABLE ext_mail_outgoing ADD COLUMN IF NOT EXISTS message_id text;       -- RFC 5322 id, plaintext token
ALTER TABLE ext_mail_outgoing ADD COLUMN IF NOT EXISTS size_bytes bigint NOT NULL DEFAULT 0;
-- Stamped BEFORE the message body is written to the SMTP connection. A row found
-- 'sending' with this set was (possibly) delivered; without it, the server never
-- received the message and retrying is safe.
ALTER TABLE ext_mail_outgoing ADD COLUMN IF NOT EXISTS data_started_at timestamptz;
ALTER TABLE ext_mail_outgoing ADD COLUMN IF NOT EXISTS provider_code int;
ALTER TABLE ext_mail_outgoing ADD COLUMN IF NOT EXISTS provider_reply_enc bytea;
ALTER TABLE ext_mail_outgoing ADD COLUMN IF NOT EXISTS resolution text;

CREATE INDEX IF NOT EXISTS idx_ext_mail_outgoing_owner ON ext_mail_outgoing (owner_user_id, created_at DESC);

CREATE TABLE IF NOT EXISTS ext_mail_send_attempts (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL,
    outgoing_id uuid NOT NULL REFERENCES ext_mail_outgoing (id) ON DELETE CASCADE,
    attempt     int  NOT NULL,
    started_at  timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    -- sent | rejected | temporary | auth | tls | network | ambiguous | held | found_in_sent
    outcome     text NOT NULL DEFAULT 'running',
    smtp_code   int,
    reply_enc   bytea,           -- the server's reply text, encrypted: it can echo recipient addresses
    data_sent   boolean NOT NULL DEFAULT false
);
CREATE INDEX IF NOT EXISTS idx_ext_mail_send_attempts_outgoing ON ext_mail_send_attempts (outgoing_id, attempt);

-- ── 4. Outgoing attachments (staged until the message is queued) ─────────────
-- Staged bytes are held ENCRYPTED IN THIS TABLE (org DEK, RLS-protected), not in the
-- blob store: that store is content-addressed and shared with chat attachments, so
-- removing a staged blob could delete the bytes of an identical chat file, and a
-- file on disk would sit outside the org crypto-shred. Here a staged file is gone
-- atomically with its row, and with the org. Rows are kept for the audit trail even
-- when a file was REJECTED (an infected upload keeps its sha256 and verdict but NO
-- bytes — nothing suspicious is ever retained).
CREATE TABLE IF NOT EXISTS ext_mail_staged_attachments (
    id               uuid PRIMARY KEY,
    org_id           uuid NOT NULL,
    owner_user_id    uuid NOT NULL,
    account_id       uuid NOT NULL,
    filename_enc     bytea NOT NULL,
    content_type     text NOT NULL,
    size_bytes       bigint NOT NULL,
    sha256           bytea NOT NULL,
    bytes_enc        bytea,
    state            text NOT NULL DEFAULT 'staged' CHECK (state IN ('staged', 'used', 'rejected')),
    verdict          text,
    scanner          text,
    used_outgoing_id uuid,
    created_at       timestamptz NOT NULL DEFAULT now(),
    expires_at       timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ext_mail_staged_owner ON ext_mail_staged_attachments (owner_user_id, state);
CREATE INDEX IF NOT EXISTS idx_ext_mail_staged_expiry ON ext_mail_staged_attachments (expires_at) WHERE state = 'staged';

-- staged_bytes (the "attachment storage" quota) is maintained by trigger, like the
-- mirror counters, so expiry, use, deletion and org purge are all counted.
CREATE OR REPLACE FUNCTION ext_mail_staged_trg() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE delta bigint := 0; o uuid;
BEGIN
    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        o := NEW.org_id;
        IF NEW.state = 'staged' THEN delta := delta + NEW.size_bytes; END IF;
    END IF;
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        o := OLD.org_id;
        IF OLD.state = 'staged' THEN delta := delta - OLD.size_bytes; END IF;
    END IF;
    IF delta <> 0 THEN
        INSERT INTO ext_mail_org_usage (org_id, staged_bytes) VALUES (o, greatest(delta, 0))
            ON CONFLICT (org_id) DO UPDATE
               SET staged_bytes = greatest(ext_mail_org_usage.staged_bytes + delta, 0), updated_at = now();
    END IF;
    RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END $$;
DROP TRIGGER IF EXISTS ext_mail_staged_usage ON ext_mail_staged_attachments;
CREATE TRIGGER ext_mail_staged_usage AFTER INSERT OR UPDATE OR DELETE ON ext_mail_staged_attachments
    FOR EACH ROW EXECUTE FUNCTION ext_mail_staged_trg();

-- ── RLS (same org_isolation policy as every org table) ───────────────────────
DO $rls$
DECLARE
    t text;
    tables text[] := ARRAY['ext_mail_org_state', 'ext_mail_org_usage', 'ext_mail_send_attempts', 'ext_mail_staged_attachments'];
BEGIN
    FOREACH t IN ARRAY tables LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);
        IF NOT EXISTS (
            SELECT 1 FROM pg_policies
            WHERE policyname = 'org_isolation' AND tablename = t AND schemaname = current_schema()
        ) THEN
            EXECUTE format($pol$
                CREATE POLICY org_isolation ON %I
                    USING (
                        org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                        OR current_setting('app.bypass_rls', true) = 'on'
                    )
                    WITH CHECK (
                        org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                        OR current_setting('app.bypass_rls', true) = 'on'
                    )
            $pol$, t);
        END IF;
    END LOOP;
END
$rls$;
