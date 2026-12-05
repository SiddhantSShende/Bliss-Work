-- 0014_remove_donation_schema -- BlissWork no longer supports donations. This FORWARD migration removes the
-- donation-only operational schema that migrations 0010, 0011 and 0012 created (those files stay as immutable
-- history; their checksums are untouched):
--   support_donations (and with it every donation-only column, index, UNIQUE/CHECK constraint, the generated
--   amount_minor column), support_donation_transitions, support_donation_refunds, support_donation_disputes,
--   support_donation_provider_events, and support_donation_webhook_events (the inbox of an earlier, NEVER-RELEASED migration that
--   only dev/staging/test databases can have applied; absent elsewhere) -- with their foreign keys, indexes and bigserial sequences.
-- There are no donation-specific views, functions, triggers, enums or custom types to remove (verified by a
-- catalog scan in the disposable-database tests).
--
-- THE DATA IS NOT THROWN AWAY BY THIS FILE. The historical rows must first be preserved in the donation archive
-- (tools/donation-archive/donation_archive.py: export -> verify -> remove). `remove` deletes the archived rows,
-- re-checks them against the archive inside one transaction, and only then lets this migration drop the empty
-- tables. If ANY of those tables still holds a row, this migration REFUSES (RAISE EXCEPTION) and billing-svc
-- stops at startup: it never drops historical donation data that has not been archived. A database that never
-- held a donation (fresh install, CI, development) has empty tables, so this file simply drops them.
--
-- Rollback: rollback/0014_remove_donation_schema_down.sql recreates the EMPTY tables; the rows come back only
-- from the archive (donation_archive.py restore). See docs/billing/DONATIONS.md.
--
-- Not touched: the shared Razorpay purchase tables, the ledger, outbox, credit balances, and every table that
-- AEIV subscriptions use (those live in auth-svc's database).

DO $$
DECLARE
    t text;
    n bigint;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'support_donation_webhook_events', 'support_donation_provider_events', 'support_donation_disputes',
        'support_donation_refunds', 'support_donation_transitions', 'support_donations'
    ] LOOP
        IF to_regclass(format('public.%I', t)) IS NOT NULL THEN
            EXECUTE format('SELECT count(*) FROM public.%I', t) INTO n;
            IF n > 0 THEN
                RAISE EXCEPTION
                    'refusing to drop %: % historical donation row(s) are still present; archive them first '
                    '(tools/donation-archive/donation_archive.py export, verify, remove)', t, n
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
    END LOOP;
END $$;

-- Children first: every foreign key points at support_donations.
DROP TABLE IF EXISTS support_donation_webhook_events;
DROP TABLE IF EXISTS support_donation_provider_events;
DROP TABLE IF EXISTS support_donation_disputes;
DROP TABLE IF EXISTS support_donation_refunds;
DROP TABLE IF EXISTS support_donation_transitions;
DROP TABLE IF EXISTS support_donations;
