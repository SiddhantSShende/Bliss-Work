-- 0051: converge the external-mail tables onto the service's single RLS helper (remediation FUNC-07).
--
-- 0046_ext_mail.sql and 0047_ext_mail_hardening.sql shipped with the org_isolation policy block copied inline (an EXECUTE-format
-- loop). Shipped migrations are never edited: the runner records a checksum per file and refuses to start when an applied file
-- changes. This later migration re-applies the canonical, schema-qualified policy via apply_org_isolation() (0026), which is
-- idempotent: ENABLE + FORCE row level security and CREATE POLICY only where org_isolation is missing. On every database that ran
-- 0046/0047 it changes nothing; on a fresh database it is equivalent to the inline blocks. Deliberately additive and rerunnable.
-- (scripts/check-migrations*.mjs recognises exactly this shape as the remediation of an already-shipped inline policy.)

-- tables created by 0046
SELECT apply_org_isolation('ext_mail_accounts');
SELECT apply_org_isolation('ext_mail_folders');
SELECT apply_org_isolation('ext_mail_messages');
SELECT apply_org_isolation('ext_mail_attachments');
SELECT apply_org_isolation('ext_mail_sync_runs');
SELECT apply_org_isolation('ext_mail_outgoing');
SELECT apply_org_isolation('ext_mail_oauth_states');
SELECT apply_org_isolation('ext_mail_audit');
-- tables created by 0047
SELECT apply_org_isolation('ext_mail_org_state');
SELECT apply_org_isolation('ext_mail_org_usage');
SELECT apply_org_isolation('ext_mail_send_attempts');
SELECT apply_org_isolation('ext_mail_staged_attachments');
