-- 0043_remove_donation_schema -- BlissWork no longer supports donations. This FORWARD migration removes the
-- donation-only schema that 0036_donation_handover_tokens added to the SHARED table billing_handover_tokens:
-- the donation_id column, its purpose/donation CHECK constraints, and idx_handover_donation. The purpose
-- vocabulary returns to ('checkout', 'manage'). The table itself, its other columns, the RLS policy and every
-- checkout/manage row are subscription hand-over infrastructure and are NOT touched. 0036 stays as immutable history.
--
-- Historical donation rows are NOT discarded by this file. They are preserved first in the donation archive
-- (tools/donation-archive/donation_archive.py export -> verify -> remove) and removed from the shared tables
-- by that gated tool, with the exact predicates
--     billing_handover_tokens  WHERE purpose = 'donation'      (== donation_id IS NOT NULL, by constraint)
--     billing_events           WHERE event_type LIKE 'donation.%'
-- If ANY such row is still present, this migration REFUSES and auth-svc stops at startup: it never deletes or
-- orphans historical donation data that has not been archived. A database that never held a donation (fresh
-- install, CI, development) has none, so this file simply removes the column and constraints.
--
-- billing_events keeps its donation.* guard in application code (an AEIV `donation.*` event, if one ever arrives,
-- is recorded as `stale` and never applied). This migration neither changes billing_events nor deletes rows there.
--
-- Rollback: rollback/0043_remove_donation_schema_down.sql re-adds the (empty) column and constraints; the rows come
-- back only from the archive (donation_archive.py restore).

DO $$
DECLARE n bigint;
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
                WHERE table_schema = 'public' AND table_name = 'billing_handover_tokens' AND column_name = 'donation_id') THEN
        -- RLS: this migration runs as the table owner; bypass so every org's rows are counted.
        PERFORM set_config('app.bypass_rls', 'on', true);
        EXECUTE 'SELECT count(*) FROM billing_handover_tokens WHERE purpose = ''donation'' OR donation_id IS NOT NULL' INTO n;
        PERFORM set_config('app.bypass_rls', 'off', true);
        IF n > 0 THEN
            RAISE EXCEPTION
                'refusing to drop billing_handover_tokens.donation_id: % historical donation hand-over token row(s) are '
                'still present; archive them first (tools/donation-archive/donation_archive.py export, verify, remove)', n
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
END $$;

DROP INDEX IF EXISTS idx_handover_donation;
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_donation_purpose_check;
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_purpose_check
    CHECK (purpose IN ('checkout', 'manage'));
ALTER TABLE billing_handover_tokens DROP COLUMN IF EXISTS donation_id;
