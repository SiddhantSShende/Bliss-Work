-- 0031_audit_integrity — a gapless per-org sequence, a database-enforced chain,
-- and a single audited write path for audit_log.
--
-- BEFORE: each audit row hashed its predecessor (tamper-EVIDENT), but nothing in
-- the database stopped a writer from forking the chain, and a DELETEd tail row was
-- indistinguishable from "nothing happened yet".
--
-- NOW (new rows, hash_version = 2):
--   * `seq` — per-org, starts at 1, gapless. Deleting or reordering a row leaves
--     a hole a verifier (and the external archive) can see.
--   * entry_hash also covers `seq` (app/service.py), so a row cannot be renumbered.
--   * a BEFORE INSERT trigger refuses any row whose seq is not last+1 or whose
--     prev_hash is not the previous entry_hash — for EVERY inserter, so no
--     application path, older replica or SQL session can fork the chain.
--   * audit_append() is the one function the application calls. Until
--     scripts/provision-audit-roles.sql is run it is an ordinary function; after,
--     it is SECURITY DEFINER owned by a role the application cannot become, and
--     the application loses INSERT/UPDATE/DELETE on audit_log altogether.
--   * audit_purge_org() is the only deletion path (an already-purged org only).
-- Legacy rows (hash_version = 1) are untouched and still verify as before; the
-- first v2 row chains from the last legacy entry_hash.
--
-- Re-runnable AFTER provisioning: once the objects below belong to the audit
-- role, `auth_user` cannot (and need not) touch them, so every step is guarded by
-- an existence check instead of CREATE OR REPLACE / ALTER.
DO $mig$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_name = 'audit_log' AND column_name = 'seq') THEN
        ALTER TABLE audit_log ADD COLUMN seq bigint;
        ALTER TABLE audit_log ADD COLUMN hash_version smallint NOT NULL DEFAULT 1;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_indexes WHERE indexname = 'audit_log_org_seq') THEN
        CREATE UNIQUE INDEX audit_log_org_seq ON audit_log (org_id, seq) WHERE seq IS NOT NULL;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_proc WHERE proname = 'audit_log_chain_guard') THEN
        CREATE FUNCTION audit_log_chain_guard() RETURNS trigger AS $fn$
        DECLARE
            last_seq  bigint;
            last_hash bytea;
        BEGIN
            IF NEW.hash_version < 2 THEN
                IF EXISTS (SELECT 1 FROM audit_log WHERE org_id = NEW.org_id AND hash_version >= 2) THEN
                    RAISE EXCEPTION 'audit chain: a legacy-format entry cannot follow a sequenced one'
                        USING ERRCODE = 'check_violation';
                END IF;
                RETURN NEW;
            END IF;
            -- Same key service.write_audit takes, so concurrent writers queue here too.
            PERFORM pg_advisory_xact_lock(hashtext('audit:' || NEW.org_id::text)::bigint);
            SELECT a.seq, a.entry_hash INTO last_seq, last_hash
              FROM audit_log a WHERE a.org_id = NEW.org_id
             ORDER BY a.seq DESC NULLS LAST, a.id DESC LIMIT 1;
            IF NEW.seq IS DISTINCT FROM COALESCE(last_seq, 0) + 1 THEN
                RAISE EXCEPTION 'audit chain: sequence must continue from %', COALESCE(last_seq, 0)
                    USING ERRCODE = 'check_violation';
            END IF;
            IF NEW.prev_hash IS DISTINCT FROM COALESCE(last_hash, decode(repeat('00', 32), 'hex')) THEN
                RAISE EXCEPTION 'audit chain: prev_hash does not match the previous entry'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF NEW.entry_hash IS NULL OR length(NEW.entry_hash) <> 32 THEN
                RAISE EXCEPTION 'audit chain: entry_hash must be a 32-byte digest'
                    USING ERRCODE = 'check_violation';
            END IF;
            RETURN NEW;
        END;
        $fn$ LANGUAGE plpgsql;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgname = 'audit_log_chain_guard') THEN
        CREATE TRIGGER audit_log_chain_guard
            BEFORE INSERT ON audit_log
            FOR EACH ROW EXECUTE FUNCTION audit_log_chain_guard();
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_proc WHERE proname = 'audit_append') THEN
        CREATE FUNCTION audit_append(
            p_id uuid, p_org uuid, p_actor uuid, p_action text, p_target text, p_meta jsonb,
            p_at timestamptz, p_seq bigint, p_prev_hash bytea, p_entry_hash bytea
        ) RETURNS void AS $fn$
            INSERT INTO audit_log (id, org_id, actor_id, action, target, meta, at, seq, prev_hash, entry_hash, hash_version)
            VALUES (p_id, p_org, p_actor, p_action, p_target, p_meta, p_at, p_seq, p_prev_hash, p_entry_hash, 2);
        $fn$ LANGUAGE sql;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_proc WHERE proname = 'audit_purge_org') THEN
        -- The append-only trigger (0027) still refuses this unless the org is purged.
        CREATE FUNCTION audit_purge_org(p_org uuid) RETURNS bigint AS $fn$
            WITH d AS (DELETE FROM audit_log WHERE org_id = p_org RETURNING 1) SELECT count(*) FROM d;
        $fn$ LANGUAGE sql;
    END IF;
END
$mig$;
