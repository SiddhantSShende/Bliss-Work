# Donation archive tool

BlissWork has no donation feature any more (see `docs/billing/DONATIONS.md`). The historical donation records are **personal and
financial data and are never destroyed**. This tool preserves them in one compact, checksummed, self-describing archive, proves the
archive complete, and only then removes the operational copies so migrations `billing-svc 0014` (kept in `services/billing-svc/migrations-deferred/`, applied by this tool, NOT at service boot) and `auth-svc 0043` can drop the
donation schema.

```
inventory  ->  export  ->  verify  ->  remove (dry-run)  ->  remove --execute  ->  [deploy images that carry 0014/0043]
                                                                     \-> restore   (rollback path, archive -> tables)
```

Nothing here is run by a timer, a service or a deploy. A human runs it, against a database they are authorised to change.

## Commands

| command | touches the database? | what it does |
|---|---|---|
| `inventory` | read-only | counts, sizes, date ranges, foreign keys; counts of generic-table rows that merely mention donations. Prints no row values. |
| `export` | read-only (REPEATABLE READ, `default_transaction_read_only`) | writes `<out>/<archive-id>/`. Needs **both** DSNs so the archive is whole. |
| `verify` | read-only | file checksums, counts, duplicate keys, relationships, receipts, mapping, duplicate archive ids, **read-back**; with DSNs also a row-for-row comparison with the source through a different SQL path (`to_jsonb`) and typed comparators (exact numeric scale, timestamps as instants). |
| `readback` | none | rebuilds every record in an isolated in-memory SQLite database (foreign keys enforced) and re-derives the per-table digests. Needs only the archive. |
| `remove` | **destructive** only with `--execute` | see below. Dry-run by default: it does everything, then rolls back. |
| `restore` | writes | reloads an archive into (re-created) tables and re-compares. |

`python3 donation_archive.py --help`. Requires Python ≥ 3.11 and `asyncpg` (both are in the billing-svc / auth-svc images).

## What counts as a donation record (exact discriminators)

| database | table | rows archived and removed |
|---|---|---|
| billing | `support_donations`, `support_donation_transitions`, `support_donation_refunds`, `support_donation_disputes`, `support_donation_provider_events` | every row (donation-only tables) |
| auth | `billing_events` | `WHERE event_type LIKE 'donation.%'` (AEIV `donation.*` events only) |
| auth | `billing_handover_tokens` | `WHERE purpose = 'donation'` (equivalent to `donation_id IS NOT NULL` by CHECK constraint) |

Razorpay is **not** a discriminator: `credit_purchases` (Razorpay credit purchases), the ledger, subscription events, subscription payments
and checkout/manage hand-over tokens are never matched. Rows that merely *mention* donations in generic tables (`audit_log.action`,
`outbox.topic`, …) are only counted by `inventory`; nothing wrote them, so they are reported, never deleted.

## The gated removal

`remove --execute --confirm-archive-id <id> --expect-billing-database <name> --expect-auth-database <name>`:

1. archive file checks (checksums, counts, relationships, receipts, mapping, duplicate ids) and read-back must pass;
2. one SERIALIZABLE transaction per database, `LOCK TABLE … SHARE ROW EXCLUSIVE` on every affected table;
3. **re-compare the archive with the locked source**, row for row; any difference aborts;
4. abort if any subscription row points at a donation event (`subscription_payments`, `subscription_transitions`, `aeiv_subscription_id`);
5. take an order-independent digest of every other table (and of the non-donation rows of the shared tables);
6. `DELETE` with the exact predicates; the deleted count must equal the archived count, nothing matching may remain, rows outside the predicate must be unchanged;
7. apply the forward migration (which itself refuses if any donation row is left) and write its `schema_migrations` row with the runner's checksum;
8. re-digest: every non-donation table must be byte-identical; a catalog scan must find **no** donation-named/-defined table, column, constraint, index, function, trigger, type or view;
9. only then `COMMIT` (both databases). Any error rolls both back.

Billing 0014 is in `migrations-deferred/`, so a deploy no longer trips on it: until this tool has run, billing keeps its (unused) donation tables.
Auth 0043 still runs at auth-svc boot and refuses (`RAISE EXCEPTION`, service stops) if a donation hand-over token row exists: fail-closed, never
silently dropping unarchived data. (It already applied on production on 2026-12-05 because there were none.) Run the tool before shipping 0043 anywhere else.

## Archive format (`blisswork-donation-archive` v1)

```
<archive-id>/                       DA-YYYYMMDDTHHMMSSZ-xxxxxxxx   (mode 0700, files 0600)
  donation_archive.jsonl.gz         header line + one line per record: [table_index, v1, v2, …]
  source_to_archive_map.jsonl.gz    [table, primary key, line number in the data file, 64-bit row digest]
  manifest.json                     id, UTC time, tool/python/asyncpg versions, source database names, per-table source/archived/after-compaction
                                    counts, per-table digest, schema fingerprint, file sha256+bytes, transformations, signature slot
  data_dictionary.json / DATA_DICTIONARY.md   every table and every column: PostgreSQL type, nullability, encoding, meaning
  SHA256SUMS                        sha256 of all five files above
```

Why JSON Lines + gzip, not Parquet/CSV: the data is relational, small, and has JSON columns; JSONL keeps types and NULLs unambiguous,
needs nothing but `gzip` + `json` to read for decades, and Parquet would add a binary dependency (`pyarrow`) to read ~10⁴ rows. CSV cannot
carry JSON/NULL/embedded newlines without ambiguity.

Values are PostgreSQL's own text output under `TimeZone=UTC`, `DateStyle=ISO`, `extra_float_digits=3` (numeric and timestamps are *strings*, never
floats; timestamps are instants written in UTC with microseconds); integers and booleans are native JSON; `json/jsonb` is parsed JSON, or
`{"$json_text": "<exact text>"}` where a re-serialisation would not be byte-identical. Generated columns (`support_donations.amount_minor`) are archived as
values and recomputed on restore. Nothing is dropped, rounded, converted or de-duplicated; compaction is positional rows + gzip level 9.

## Where the archive lives — decisions this repository cannot make

The tool refuses to guess. Needed from the owner before the production run:

* **Location.** A dedicated directory **outside** the repository, the web roots and every compose bind mount, on a volume that is *not*
  the Postgres data volume, owned by a single operator account, mode `0700`. Never a public or object-store bucket without server-side encryption and a private ACL.
* **Encryption at rest.** The archive holds donor identifiers and payment references. The tool does not encrypt (it ships no key handling). Store it on an
  encrypted volume or encrypt the directory with the organisation's backup mechanism (`scripts/backup-db.sh` already encrypts DB dumps with `BACKUP_ENCRYPTION_KEY`; `scripts/backup-offsite.sh` ships ciphertext only).
  Key management follows `docs/BACKUPS.md`; **no key is created or printed here**.
* **Signing.** `manifest.json` has an empty `signature` slot. `gpg` exists on the host but no approved signing key is identified in the repository. Sign
  out-of-band, e.g. `gpg --detach-sign --armor manifest.json`, with a key owned by the data-protection owner.
* **Retention.** Existing policy found: DB backups are retained 14 days (`BACKUP_KEEP_DAYS`, `docs/BACKUPS.md`); that governs *backups*, not a permanent archive. No retention
  period or legal requirement for donation records is stated anywhere in the repository, and none is invented here. **Unresolved — owner/legal decision** (financial-record and data-protection obligations differ by jurisdiction).
* **Backup of the archive.** At least one second, offline or off-host copy, restored and re-verified (`verify --archive …`) at the same cadence as the DB restore test.
* **Access.** Operators with a documented need only; reads are logged by the host. Never place it in application logs, tickets or chat. Test reports and this tool print counts and ids, not donor or payment values.

## Integrity check, any time

```
cd <archive-id> && sha256sum -c SHA256SUMS
python3 donation_archive.py verify --archive <archive-dir>            # no database needed
python3 donation_archive.py readback --archive <archive-dir>
```

## Restore (rollback path)

`rollback/0014_remove_donation_schema_down.sql` and `rollback/0043_…_down.sql` restore **structure only**. Rows come back from the archive:

```
python3 donation_archive.py restore --archive <dir> --confirm-archive-id <id> --create-schema --billing-dsn … --auth-dsn …
```

It re-applies 0010–0012 (billing) and the 0043 down file (auth), inserts the rows, resets the `bigserial` sequences and compares every restored row with the archive.
Afterwards the databases again hold donation tables, so the *next* deploy of an image containing 0014/0043 will refuse until `remove` is run again.

## Tests

`tools/dev/python-svc-sandbox.sh billing-svc /repo/tools/donation-archive/tests -o addopts= -p no:cacheprovider` (disposable network-isolated PostgreSQL 17, synthetic data only).
