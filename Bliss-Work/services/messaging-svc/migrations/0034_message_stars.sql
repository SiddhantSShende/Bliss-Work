-- 0034_message_stars.sql — "Star" a message: a personal bookmark.
--
-- IDEMPOTENT and ADDITIVE, like every migration here: Store.Migrate re-runs a
-- file whose checksum is not in the ledger, and prod runs old and new replicas
-- side by side during a rollout. Nothing the previous release reads is touched.
--
-- ── Per user, not per message ────────────────────────────────────────────────
-- A star belongs to ONE person: it is that person's bookmark, invisible to
-- everyone else in the conversation (no event is published when one is set, for
-- the same reason a "delete for me" is not broadcast — it would leak one
-- member's reading habits). That is why this is a join table keyed on
-- (message_id, user_id) and NOT a column on the message the way `pinned_at` is:
-- a pin is a fact about the message for the whole channel, a star is a fact
-- about one reader.
--
-- ── One table for DMs and channels ───────────────────────────────────────────
-- Same reasoning as `message_hides` and `message_reactions` (0014/0022): a
-- message id is a uuid from one v7 space, neither table carries a foreign key
-- to `messages`/`channel_messages`, so one bare `message_id uuid` covers both
-- kinds of message. A message starred from the channel screen is therefore the
-- same row the Channel Info screen lists — one source of truth, nothing to keep
-- in sync.
--
-- Deleting a message does NOT delete its stars: deletion is soft here (a
-- tombstone), and the read side skips tombstones. Deleting a CHANNEL does
-- (store.DeleteChannel), and PurgeOrg covers the org-wide case.
CREATE TABLE IF NOT EXISTS message_stars (
    message_id uuid        NOT NULL,
    user_id    uuid        NOT NULL,
    org_id     uuid        NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (message_id, user_id)
);

-- "Everything I have starred", newest first: the read the Starred Messages list
-- serves. Per-user, so it stays small however large the channel is.
CREATE INDEX IF NOT EXISTS idx_message_stars_user
    ON message_stars (user_id, created_at DESC);

-- RLS comes from the one shared definition (0026) — enforced by
-- scripts/check-migrations.mjs for every new org-bearing table.
SELECT apply_org_isolation('message_stars');
ALTER TABLE message_stars FORCE ROW LEVEL SECURITY;
