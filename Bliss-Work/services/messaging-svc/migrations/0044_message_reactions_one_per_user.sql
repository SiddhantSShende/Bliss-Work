-- ─────────────────────────────────────────────────────────────────────────────
-- message_reactions: ONE ROW PER (message, user), not per (message, user, emoji)
--
-- 0014 let a person react to the same message with several different emoji at
-- once ("👍 and ❤️ both active"). Product rule is now one active reaction per
-- user per message — picking a new emoji replaces whatever that user already
-- had on that message. Enforce it at the PK so the store layer's upsert has an
-- ON CONFLICT target and a stale duplicate can never reappear after this runs.
--
-- Existing rows may violate the new key (a user with 👍 AND ❤️ on the same
-- message), so dedupe before narrowing the PK: keep each user's most recent
-- reaction per message, drop the rest. This is a one-time, backward-compatible
-- cleanup — the deployment order doesn't matter because the old code only ever
-- wrote through the (message_id, user_id, emoji) uniqueness rule, which is a
-- subset of rows the new key also accepts for the surviving row.
-- ─────────────────────────────────────────────────────────────────────────────
DELETE FROM message_reactions mr
WHERE EXISTS (
    SELECT 1 FROM message_reactions newer
    WHERE newer.message_id = mr.message_id
      AND newer.user_id = mr.user_id
      AND (newer.created_at, newer.emoji) > (mr.created_at, mr.emoji)
);

ALTER TABLE message_reactions DROP CONSTRAINT message_reactions_pkey;
ALTER TABLE message_reactions ADD PRIMARY KEY (message_id, user_id);
