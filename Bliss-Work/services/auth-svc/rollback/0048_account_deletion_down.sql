-- Rollback of 0048. Run by hand, never by the startup runner. Drops the markers only: anonymised rows stay anonymised
-- (their personal data is already gone and cannot be restored by a rollback).
DROP TRIGGER IF EXISTS users_anonymised_guard ON users;
DROP FUNCTION IF EXISTS users_anonymised_guard();
ALTER TABLE users      DROP COLUMN IF EXISTS anonymised_at;
ALTER TABLE identities DROP COLUMN IF EXISTS deleted_at;
