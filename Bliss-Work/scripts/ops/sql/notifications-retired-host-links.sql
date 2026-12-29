-- Re-point MEETING JOIN LINKS in historical notification text from a retired host to the canonical host.
-- Database: notificationdb.  Table: notifications.  Found 2026-12-29: 979 rows, 5 mention a retired host:
--   2 rows  "Join the meeting: https://<retired>/join?t=<token>"   -> re-pointed by this script (links; /join is a real route
--                                                                    on app.blissworknetwork.com; both invites are expired+revoked)
--   3 rows  a user's PASTED browser console errors ("GET https://<retired>/api/...") -> deliberately NOT touched: rewriting
--                                                                    would falsify what a person wrote, and there is no link to follow.
--
-- DEFAULT IS A DRY RUN (reports, then ROLLS BACK).   apply:  psql -v apply=1 -f this-file    undo:  psql -v undo=1 -f this-file
-- Reversible: original text of every changed row is kept in notifications_retired_host_backup_20261229 (id, original text).
-- Nothing is deleted. Only `text` of the matching rows changes. Idempotent.
\set ON_ERROR_STOP on
\if :{?undo}
  BEGIN;
  UPDATE notifications n SET text = b.text FROM notifications_retired_host_backup_20261229 b WHERE n.id = b.id;
  SELECT 'restored rows' AS what, count(*) FROM notifications_retired_host_backup_20261229;
  COMMIT;
  \quit
\endif
BEGIN;
SET LOCAL lock_timeout = '3s';
CREATE TABLE IF NOT EXISTS notifications_retired_host_backup_20261229 (id uuid PRIMARY KEY, text text NOT NULL, saved_at timestamptz NOT NULL DEFAULT now());
INSERT INTO notifications_retired_host_backup_20261229 (id, text)
  SELECT id, text FROM notifications WHERE text ~* 'https?://(communication|blisswork)\.rnrtechs\.com/join\?t='
  ON CONFLICT (id) DO NOTHING;
SELECT 'total notifications (must not change)' AS what, count(*) FROM notifications;
SELECT 'join links to re-point' AS what, count(*) FROM notifications WHERE text ~* 'https?://(communication|blisswork)\.rnrtechs\.com/join\?t=';
UPDATE notifications
   SET text = regexp_replace(text, '(https?://)(communication|blisswork)\.rnrtechs\.com(/join\?t=)', '\1app.blissworknetwork.com\3', 'gi')
 WHERE text ~* 'https?://(communication|blisswork)\.rnrtechs\.com/join\?t=';
SELECT 'join links still on a retired host (expect 0)' AS what, count(*) FROM notifications WHERE text ~* 'https?://(communication|blisswork)\.rnrtechs\.com/join\?t=';
SELECT 'rows still naming the zone (quoted user text, left as written)' AS what, count(*) FROM notifications WHERE text ~* 'rnrtechs';
\if :{?apply}
  COMMIT;
  \echo APPLIED
\else
  ROLLBACK;
  \echo DRY RUN - rolled back. Re-run with -v apply=1 to apply.
\endif
