-- 0046_ext_mail.sql — external mailboxes (Gmail, Outlook, generic IMAP/SMTP).
--
-- ADDITIVE and IDEMPOTENT: nothing existing is altered, so rolling the service
-- back leaves these tables as inert, unreferenced data (see
-- docs/external-mail/DEPLOYMENT.md for the full rollback). Store.Migrate
-- re-reads every file, so each statement guards re-execution.
--
-- ── Why separate tables instead of widening mail_messages ────────────────────
-- mail_messages (0023) models mail the PLATFORM owns: an author, per-person
-- deliveries, drafts, recipients resolved against the org directory. An
-- external message has none of that. It is owned by a connected ACCOUNT, is
-- identified by the provider's (folder, UIDVALIDITY, UID), and its read/starred
-- state is the provider's, not ours. Forcing both through one table would put
-- NULLs in half the columns of each and make "which rules apply to this row?" a
-- question every query has to answer. Classification (INTERNAL vs EXTERNAL) is
-- therefore simply WHICH TABLE a row came from — never an inspection of its
-- addresses.
--
-- ── Encryption posture ───────────────────────────────────────────────────────
-- Same as 0023: every field that carries content or identity (addresses,
-- subjects, bodies, snippets, usernames, passwords, folder names, filenames)
-- is ciphertext under the per-org DEK (KEK wrapped by Vault Transit/KMS in
-- production). Only routing/scheduling columns are plaintext: ids, hosts and
-- ports (needed to dial, and checked against the SSRF policy), folder role,
-- UIDs, flags, sizes and timestamps.
--
-- ── OAuth lives here, not in integrations-svc ───────────────────────────────
-- An OAuth account stores its REFRESH token in secret_enc (the same column a
-- password account keeps its password in, same org-DEK encryption) plus a cached,
-- short-lived access token. integrations-svc's provider model is built around chat
-- and Hub connections (a CHECK on its provider names, Hub UI listings, an
-- enterprise-only gate); mail would have had to be wedged into all of that and a
-- token-minting endpoint added between the services. Keeping the grant next to
-- the mailbox it unlocks keeps all mailbox secrets in one trust domain.
--
-- ── Local retention never touches the provider ───────────────────────────────
-- retention_days bounds how much we MIRROR. Pruning deletes local rows only; no
-- code path issues a delete/expunge to the provider as a consequence of
-- retention.

CREATE TABLE IF NOT EXISTS ext_mail_accounts (
    id                  uuid PRIMARY KEY,                    -- uuidv7, app-side
    org_id              uuid NOT NULL,
    owner_user_id       uuid NOT NULL,

    provider            text NOT NULL CHECK (provider IN ('gmail', 'microsoft', 'imap')),
    auth_kind           text NOT NULL CHECK (auth_kind IN ('oauth', 'password')),

    email_enc           bytea NOT NULL,
    display_name_enc    bytea,
    username_enc        bytea NOT NULL,
    -- The password (auth_kind = 'password') or the OAuth REFRESH token ('oauth').
    secret_enc          bytea NOT NULL,
    -- OAuth only: cached access token and its expiry, so a sync every few minutes
    -- does not refresh every time (Microsoft rotates the refresh token on each use).
    access_token_enc    bytea,
    access_expires_at   timestamptz,

    imap_host           text NOT NULL,
    imap_port           int  NOT NULL CHECK (imap_port BETWEEN 1 AND 65535),
    -- No 'none': a plaintext mailbox connection is not representable.
    imap_security       text NOT NULL CHECK (imap_security IN ('tls', 'starttls')),
    smtp_host           text NOT NULL,
    smtp_port           int  NOT NULL CHECK (smtp_port BETWEEN 1 AND 65535),
    smtp_security       text NOT NULL CHECK (smtp_security IN ('tls', 'starttls')),

    status              text NOT NULL DEFAULT 'active'
                        CHECK (status IN ('active', 'needs_reauth', 'error', 'disabled')),
    -- A short machine code (auth_failed, tls_failed, blocked_host, unreachable,
    -- token_unavailable…). Never free text from a remote server: those can echo
    -- credentials.
    status_detail       text,

    retention_days      int  NOT NULL DEFAULT 90 CHECK (retention_days BETWEEN 1 AND 3650),
    sync_enabled        boolean NOT NULL DEFAULT true,

    -- Scheduling + lease. A worker claims an account by setting lease_until; a
    -- crashed worker's claim simply expires.
    next_sync_at         timestamptz NOT NULL DEFAULT now(),
    lease_owner          text,
    lease_until          timestamptz,
    consecutive_failures int NOT NULL DEFAULT 0,
    last_sync_at         timestamptz,
    last_success_at      timestamptz,

    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_ext_mail_accounts_owner
    ON ext_mail_accounts (org_id, owner_user_id);

-- The worker's "what is due" scan.
CREATE INDEX IF NOT EXISTS idx_ext_mail_accounts_due
    ON ext_mail_accounts (next_sync_at)
    WHERE sync_enabled AND status = 'active';

CREATE TABLE IF NOT EXISTS ext_mail_folders (
    id               uuid PRIMARY KEY,
    org_id           uuid NOT NULL,
    account_id       uuid NOT NULL REFERENCES ext_mail_accounts (id) ON DELETE CASCADE,
    remote_name_enc  bytea NOT NULL,
    -- sha256(account_id || 0x00 || name): lets us upsert by name without
    -- decrypting every folder, and is account-salted so equal names in
    -- different accounts do not collide or correlate.
    remote_name_hash bytea NOT NULL,
    role             text NOT NULL CHECK (role IN
                       ('inbox', 'sent', 'drafts', 'archive', 'trash', 'junk', 'all', 'other')),
    -- Only mirrored folders are synchronised. Default policy: inbox, sent,
    -- archive, trash, drafts. 'all' (Gmail's All Mail) is excluded because it
    -- would duplicate every message once per label.
    mirrored         boolean NOT NULL DEFAULT false,

    uidvalidity      bigint,
    highest_uid      bigint NOT NULL DEFAULT 0,
    highest_modseq   bigint,
    last_synced_at   timestamptz,
    last_error       text,

    created_at       timestamptz NOT NULL DEFAULT now(),
    UNIQUE (account_id, remote_name_hash)
);

CREATE TABLE IF NOT EXISTS ext_mail_messages (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL,
    account_id      uuid NOT NULL REFERENCES ext_mail_accounts (id) ON DELETE CASCADE,
    folder_id       uuid NOT NULL REFERENCES ext_mail_folders (id) ON DELETE CASCADE,
    -- Denormalised from the account so the unified listing and every
    -- authorisation check is one indexed lookup with no join.
    owner_user_id   uuid NOT NULL,

    uid             bigint NOT NULL,
    uidvalidity     bigint NOT NULL,
    -- RFC 5322 Message-ID. Plaintext (like mail_messages.external_message_id):
    -- an opaque token, not content. NOT unique — the same message legitimately
    -- exists in Inbox and Archive, and across accounts.
    rfc_message_id  text,
    in_reply_to     text,

    from_addr_enc   bytea,
    from_name_enc   bytea,
    to_enc          bytea,           -- JSON [{name,address}]
    cc_enc          bytea,
    subject_enc     bytea,
    snippet_enc     bytea,
    body_text_enc   bytea,
    -- SANITISED html only (mimeparse.SanitizeHTML). Raw sender HTML is never stored.
    body_html_enc   bytea,
    body_state      text NOT NULL DEFAULT 'full'
                    CHECK (body_state IN ('full', 'headers_only', 'failed')),

    received_at     timestamptz NOT NULL,
    size_bytes      bigint NOT NULL DEFAULT 0,
    is_read         boolean NOT NULL DEFAULT false,
    is_starred      boolean NOT NULL DEFAULT false,
    is_answered     boolean NOT NULL DEFAULT false,
    is_draft        boolean NOT NULL DEFAULT false,
    has_attachments boolean NOT NULL DEFAULT false,

    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),

    -- Idempotent ingestion: re-fetching a message is an upsert, never a duplicate.
    UNIQUE (folder_id, uidvalidity, uid)
);

-- The unified listing's keyset: one user's mail, newest first.
CREATE INDEX IF NOT EXISTS idx_ext_mail_messages_owner_recent
    ON ext_mail_messages (owner_user_id, received_at DESC, id DESC);
-- Per-folder / per-account listing.
CREATE INDEX IF NOT EXISTS idx_ext_mail_messages_folder_recent
    ON ext_mail_messages (folder_id, received_at DESC, id DESC);
-- Retention prune.
CREATE INDEX IF NOT EXISTS idx_ext_mail_messages_account_received
    ON ext_mail_messages (account_id, received_at);

CREATE TABLE IF NOT EXISTS ext_mail_attachments (
    id            uuid PRIMARY KEY,
    org_id        uuid NOT NULL,
    message_id    uuid NOT NULL REFERENCES ext_mail_messages (id) ON DELETE CASCADE,
    -- IMAP part path, dotted ("2", "2.1"). The bytes are NOT stored: a download
    -- fetches this part from the provider, validates and scans it, then streams
    -- it. That bounds our storage and leaves no malware at rest.
    part_path     text NOT NULL,
    filename_enc  bytea NOT NULL,
    content_type  text NOT NULL,
    content_id    text,
    encoding      text NOT NULL DEFAULT '',
    size_bytes    bigint NOT NULL DEFAULT 0,
    is_inline     boolean NOT NULL DEFAULT false,

    -- Result of the last download-time inspection, kept so the UI can say WHY an
    -- attachment is unavailable. 'unscanned' means exactly that: never claim
    -- 'clean' without a scanner verdict.
    verdict       text NOT NULL DEFAULT 'unscanned' CHECK (verdict IN
                    ('unscanned', 'clean', 'infected', 'blocked_type', 'type_mismatch',
                     'too_large', 'scan_unavailable')),
    scanned_at    timestamptz,
    scanner       text,
    UNIQUE (message_id, part_path)
);

CREATE TABLE IF NOT EXISTS ext_mail_sync_runs (
    id             uuid PRIMARY KEY,
    org_id         uuid NOT NULL,
    account_id     uuid NOT NULL REFERENCES ext_mail_accounts (id) ON DELETE CASCADE,
    started_at     timestamptz NOT NULL DEFAULT now(),
    finished_at    timestamptz,
    outcome        text NOT NULL DEFAULT 'running',
    new_count      int NOT NULL DEFAULT 0,
    updated_count  int NOT NULL DEFAULT 0,
    removed_count  int NOT NULL DEFAULT 0,
    error_code     text
);
CREATE INDEX IF NOT EXISTS idx_ext_mail_sync_runs_account
    ON ext_mail_sync_runs (account_id, started_at DESC);

-- Outgoing mail through a member's own SMTP. A queue rather than an inline send
-- so a slow or temporarily failing provider never holds an API request, and a
-- transient failure is retried without the user resubmitting.
CREATE TABLE IF NOT EXISTS ext_mail_outgoing (
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL,
    account_id      uuid NOT NULL REFERENCES ext_mail_accounts (id) ON DELETE CASCADE,
    owner_user_id   uuid NOT NULL,
    mail_from_enc   bytea NOT NULL,
    rcpts_enc       bytea NOT NULL,          -- JSON [address] (envelope, includes Bcc)
    raw_enc         bytea NOT NULL,          -- the composed RFC 5322 message
    status          text NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued', 'sending', 'sent', 'failed')),
    attempts        int  NOT NULL DEFAULT 0,
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    lease_until     timestamptz,
    last_error      text,                    -- machine code only
    -- Client-supplied key: a retried POST cannot queue (and so send) twice.
    idempotency_key text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    sent_at         timestamptz,
    UNIQUE (account_id, idempotency_key)
);
CREATE INDEX IF NOT EXISTS idx_ext_mail_outgoing_due
    ON ext_mail_outgoing (next_attempt_at) WHERE status IN ('queued', 'sending');

-- In-flight OAuth authorisations. Single-use and short-lived; the callback is a
-- public (no-JWT) route that resolves the state itself, so it reads this table
-- under bypass-RLS and explicitly checks the org it finds.
CREATE TABLE IF NOT EXISTS ext_mail_oauth_states (
    state_hash           bytea PRIMARY KEY,         -- sha256(state); the state itself is never stored
    org_id               uuid NOT NULL,
    user_id              uuid NOT NULL,
    provider             text NOT NULL CHECK (provider IN ('gmail', 'microsoft')),
    -- Set when re-authorising an existing account rather than adding one.
    account_id           uuid,
    code_verifier_enc    bytea NOT NULL,
    -- sha256 of a random value also set as an HttpOnly cookie on the browser that
    -- started the flow: a stolen state alone cannot complete someone's callback.
    browser_session_hash bytea NOT NULL,
    redirect_after       text,
    expires_at           timestamptz NOT NULL,
    created_at           timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_ext_mail_oauth_states_expiry ON ext_mail_oauth_states (expires_at);

-- Append-only record of security-relevant actions on external mailboxes. Holds
-- machine codes and ids only — no addresses, subjects or other content — so it can
-- outlive the account it describes (there is deliberately no FK to
-- ext_mail_accounts: disconnecting a mailbox must not erase the fact that it was
-- connected, or who disconnected it).
CREATE TABLE IF NOT EXISTS ext_mail_audit (
    id         uuid PRIMARY KEY,
    org_id     uuid NOT NULL,
    user_id    uuid NOT NULL,
    account_id uuid,
    action     text NOT NULL,   -- account.connected, account.disconnected, account.reauthorised,
                                -- oauth.denied, send.queued, attachment.served, attachment.refused, …
    detail     text,            -- machine code / verdict
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_ext_mail_audit_org_time ON ext_mail_audit (org_id, created_at DESC);

-- ── RLS ─ the same org_isolation policy as every org table (see 0007_rls.sql,
-- 0023_mail.sql). FORCE so the table owner is bound by it too.
DO $rls$
DECLARE
    t text;
    ext_tables text[] := ARRAY[
        'ext_mail_accounts', 'ext_mail_folders', 'ext_mail_messages',
        'ext_mail_attachments', 'ext_mail_sync_runs', 'ext_mail_outgoing', 'ext_mail_oauth_states',
        'ext_mail_audit'];
BEGIN
    FOREACH t IN ARRAY ext_tables LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);

        IF NOT EXISTS (
            SELECT 1 FROM pg_policies
            WHERE policyname = 'org_isolation'
              AND tablename  = t
              AND schemaname = current_schema()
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
