# Deferred billing-svc migrations

Files here are **not** run by billing-svc's boot-time runner (it only globs `migrations/*.sql`; the Rust runner
likewise ignores sub-directories, and the Dockerfile does not copy this directory).

## 0014_remove_donation_schema.sql

Drops the donation tables. It refuses (`RAISE EXCEPTION`) while any donation row exists, which — when it lived in
`migrations/` — made billing-svc exit at startup. Production holds 2 pending `support_donations` rows (legacy,
never paid), so the 2026-12-05 deploy of `56f4525a` crash-looped billing-svc, failed the health gate and rolled back.

It is applied by `tools/donation-archive/donation_archive.py remove --execute` (after `export` + `verify`), which
empties the tables first and then runs this file and records its ledger row. Until that has been run on a database,
the donation tables simply stay in place, unused. Once every environment has been archived, a later release may move
this file back into `migrations/` (the runner will then see it already applied, or apply it to an empty schema).

Do not edit the file: its checksum is what the ledger records.
