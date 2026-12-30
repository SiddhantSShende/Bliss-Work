# Phase E - Secret / entropy finding triage (Agent S) - 2026-12-29

Scope: the 6,608 OPEN ledger rows with kind=SAST that are secret detections (engines detect-secrets,
gitleaks, trufflehog, plus the two KICS generic-secret rules baee238e... / 487f4be7...). Read-only analysis; no
source file was edited, nothing was run against any service, no credential was tested. No secret value appears in
this report (values are described by shape/length or masked to 4 characters).

Disposition file: `docs/security/ledger/dispositions/agent_s_secrets.jsonl` (6,600 rows).
Verified with `build_ledger.py <scratch> with_osv`: 0 rows rejected from this file.

## Result

| Status | Rows |
|---|---|
| FALSE_POSITIVE_VERIFIED | 6,600 |
| OPEN (still) | 0 of mine; 8 KICS rows belong to Agent P (see below) |
| POSSIBLE REAL CREDENTIAL found | 0 |

By path category: test 4,679; docs 1,796; i18n/asset 123; prod 2.

By rule (all FALSE_POSITIVE_VERIFIED): hex-high-entropy 3,987; base64-high-entropy 1,798; secret-keyword 642;
basic-auth-credentials 118; gitleaks generic-api-key 24; trufflehog Postgres 16, PhraseAccessToken 5, Dockerhub 1;
detect-secrets private-key 4, aws-access-key 2, json-web-token 1; kics 2.

Overlap: 8 of the 10 KICS "prod" rows (ci.yml:447 and 7 compose rows) were already dispositioned in
`agent_p_prod.jsonl`; I skipped them to avoid duplicate/conflicting records. I did the 2 left over
(`docker-compose.prod.yml` 1108 and 1756). If Agent P later adds those two, drop mine.

## Method

1. Loaded the ledger rows; read the cited `path:line` for every row with a script (`/tmp/claude-1000/s/163009519635/scratchpad/agent_s/`:
   `run_all.py`, `hexcls.py`, `b64cls.py`, `kw.py`, `cls.py`, `corpus.py`). Scratch is not durable; the rules are restated below.
2. Built a "production token index" from 3,207 files of the app tree plus `.github/`, excluding test/fixture/evidence/docs
   paths and, for Rust, everything after the first `#[cfg(test)]`; it includes `.env`, `.env.prod`, `.env.example`,
   `.env.prod.example`, compose, infra, non-test source. A second index holds only literal values assigned to secret-named keys
   or URL passwords in `.env.prod` and `docker-compose.prod.yml` (39 values; never printed). A literal that appears in either
   index cannot be a plain fixture and would have been left OPEN with "POSSIBLE REAL CREDENTIAL". None remained after
   explaining the legitimate hits (see Reuse findings).
3. Line numbers: the scan used git HEAD. Only `docker-compose.yml` and `docker-compose.prod.yml` differ from HEAD among the cited
   files, so those two were read via `git show HEAD:<path>`; all other files are unchanged vs HEAD.
4. Each row is FALSE_POSITIVE_VERIFIED only if every candidate token/pair on the line was explained by a rule below;
   otherwise it stays OPEN. Unexplained rows during development were inspected by hand and either given a specific rule
   (listed in "Hand-reviewed") or left to fail.

## Classifier rules (per finding family)

Hex (3,987)
- 3,421 rows `bliss-crypto/tests/data/{rust,python}_generated.json`: outputs (blind-index digests, wrapped DEKs, blob ciphertext) of a
  generated interop corpus. Verified: every KEK passphrase/salt/blind-index secret in both files (18 fields) is a synthetic
  string (`rust-*`, `py-*`, unicode/`x`/`p` fillers) and none occurs in either production index; generator scripts are in the
  same directory (`emit_rust_corpus.rs`, `interop/gen_python_corpus.py`).
- 372 rows `Cargo.lock.handedited-corrupt`: `checksum = "<64 hex>"` (crate archive sha256).
- 126 rows `"sha256": "<64 hex>"` fields in evidence/golden JSON (binary-verification.json, doc-converter parity goldens): content digests.
- 1 row `py_migration_checksums.json`: 180 sha256 values keyed by migration file name; recomputed against the repo files
  (177 match exactly, 2 differ because the migrations changed since the fixture was written, 1 file absent); all are digests of public SQL.
- 68 rows: known-answer hashes (sha256/md5 of "", "abc", 80x"1234567890"), sequential values (`0123456789abcdef...`, ascending bytes
  00 01 02...), fuzz-string hex (doc-converter CSV fuzz alphabet), fixed public interop vectors (`interop_vectors.json`,
  Python/Go interop test files; the JSON self-documents "FIXED, PUBLIC, NON-PRODUCTION").

Base64 (1,798)
- 1,734 rows `docs/security/npm-remediation/baseline/package-lock.json.baseline`: `integrity` SRI field; each decodes to exactly 64 bytes (sha512).
- 18+18+7+1 `"b64"` fields of doc-converter parity goldens: decoded and identified by magic (ZIP/OOXML, PDF, OLE2, JSON/text).
- 1 row `bliss-auth/tests/data/python_golden.json:1` (3,687 tokens on one line; 1,238 auth-oracle cases): see JWT note below.
- Remaining ~40: alphabet/sequence placeholders (`abcdefghij...`, Crockford alphabet), patterned base64url test tokens (periodic
  character-class shape), hyphenated readable test phrases, a camelCase identifier (`looksLikeRefreshToken`), the RFC 7636
  Appendix B PKCE pair (script confirmed S256(verifier)==challenge), a character-set literal in a diff.

secret-keyword (642)
- 123 i18n locale JSON values (UI labels/messages for `passwordLabel`, `showPassword` ...), no digits/secrets.
- 519 other: extracted `key = value` pairs on the cited line (JSON, YAML, Python, Go, Rust, TS, shell, markdown) and judged the
  value: empty; env/config reference; natural-language text; identifier; placeholder vocabulary (change-me, test, secret-N, hunter2...);
  sequential pattern; readable words >=60% coverage (e.g. `correct-horse-9!`, `Str0ng!Passw0rd#1`); <=8 chars; protocol-injection test string.
  Distinct non-i18n values reviewed manually: 127 (all synthetic). 14 rows have the keyword only in prose/identifiers/comparisons.
  The `ident` rule is limited to <=24 chars or entropy <3.6 so a long lowercase random string cannot slip through; the placeholder
  rule is not accepted for values >24 chars with entropy >4.0 and <50% readable words.

basic-auth-credentials (118) + trufflehog Postgres (16)
- 134 URLs/DSNs of form `scheme://user:pw@host`: host is localhost/127.0.0.1/compose-internal (`postgres`, `db`, `h`, `host`, `{HOST}`, `$PG`,
  `*-test`...) or `example.com`; password is a variable or a short/readable synthetic. 1 row is an empty-host DSN (`u:p@/t`).
- `aeivinternational.com` and `play.google.com` appear with 1-2 char passwords (`p`, `pw`) in URL-sanitisation/billing-handover tests that assert
  userinfo URLs are rejected/stripped; real-looking hostnames but the credential is unusable.
- 19 DSN rows (dev-default password; the rest are `pw`/`p`/`realpw`-style) use the repo's self-labelled dev default DB passwords (`*_dev_pw`, 14-16 chars). See Reuse findings.

Others (39)
- gitleaks: 3 prose lines (no random token); 12 donation fail-closed matrix/patch lines (all long tokens are UPPER_SNAKE env var names, values `true`/`s`/`w`/`live`);
  Kafka partition keys in `relay_golden.json` (31 UUIDs, not in prod config); RFC 6455 handshake nonce (decodes to "the sample nonce");
  RFC 6238 TOTP secret (decodes to ASCII `12345678901234567890`); a test writing the word "fixture" to a file named `ed25519_private.pem`;
  an Idempotency-Key header test string.
- detect-secrets private-key (4): PEM armor templates (`{b64}` placeholder or the 4-char stub `AAAA`), no key body.
- aws-access-key (2): a 20-char AWS-shaped run inside a base64 OLE2 (D0CF11E0A1B11AE1) doc-converter fixture - coincidental.
- json-web-token (1): `wsticket/service_test.go:27` decoded offline: header `{"alg":"EdDSA"}`, payload `{"sub":"u1"}` (no iss/aud/exp), signature segment is the ASCII word "signature".
- trufflehog PhraseAccessToken (5): `sha256sum` manifest lines (`<hash>  ./path.rs`); Dockerhub (1): a repeated-digit synthetic UUID in a redis key name.
- kics (2): HEAD lines are compose variable references (`${AUTH_INTERNAL_TOKEN:-}`; `"${GRAFANA_ADMIN_PASSWORD:?...}"`), no literal secret.

### JWT / key analysis (python_golden.json)
Decoded offline without verification. 1,238 cases; JWT header algs include EdDSA (~1,000), HS256-labelled (107; `oracle_py.py tok()` signs every token with an Ed25519 test key whatever the header says), none/ES256/RS256 negatives. Payloads: iss `task-board` (1,008), `other`, absent; aud mostly absent. About 1,056 decodable exp values
are after today (2026-12-29; golden clock is 1,800,000,000 = 2027-01-15) - so expiry alone does not neutralise them. What does: the JWKS public keys k1/k2 equal
the public keys of private keys derived from `sha256("k1")` / `sha256("k2")` (see `tests/oracle_py.py key(seed)`), i.e. throwaway keys whose
private halves are trivially reproducible; none of the JWKS `x` values equals `keys/ed25519_public.pem` nor any value in `.env.prod`/
`docker-compose.prod.yml`, and no golden JWT or key appears in the production index. Trust in prod is by key, not by `iss`.

## Reuse findings (test literal also present elsewhere) - none are real credentials, two are hygiene notes
1. Dev default DB passwords (`taskboard_dev_pw`, `billing_dev_pw`, `auth_dev_pw`...) are hard-coded as defaults in
   `services/*/app/config.py`, `rust-services/*/src/config.rs`, `docker-compose.yml`, `.env.example`, `infra/postgres/init/02-create-roles.sh`,
   and reused in 19 test DSN rows. They are NOT in `.env.prod` or `docker-compose.prod.yml`. Production guards exist:
   `services/auth-svc/app/config.py:336` rejects the dev password when `TB_ENV=production` (and `tests/test_config_failclosed.py` per service asserts it).
   Recommended hygiene: keep the guards; confirm each service has the equivalent check (only auth-svc was read here).
2. `minioadmin` (MinIO public default) is used in `services/messaging-svc/internal/blob/s3_integration_test.go` and in
   `.github/workflows/ci.yml:447` (CI throwaway container, `--network host`; KICS row owned by Agent P). Not in prod config.
3. Compose dev defaults `dev-root` (Vault dev token) and `dev-internal-token-sticky` exist only in `docker-compose.yml` / `.env.example`;
   absent from `docker-compose.prod.yml`, `.env.prod`, `.env.prod.example` (Agent P rows).
4. Short generic fixtures (`p`, `pw`, `secret-1`, `Password`) also occur as words in non-test code/UI; they are not credentials.

## Informational (outside this scope, not findings)
- `keys/ed25519_private.pem` and `infra/postgres/certs/ca.key` exist on this host's working tree; both are git-ignored and untracked
  (`.gitignore` `keys/*.pem`; `infra/postgres/certs/.gitignore`). Not scanned by the ledger; confirm they are the intended local copies and that backups of the VM exclude or encrypt them.
- `.env` and `.env.prod` are untracked and were read only to build the in-memory comparison index; no value was printed or persisted.

## Hand-reviewed (outliers read by eye)
Lines whose value did not satisfy an automatic rule on first pass and were then read: refresh-cookie.test.ts 4/33 (patterned base64url fixture),
macos-bundle.test.mjs:69 (9-char expected hash), the 0Oo1... character-set diff line, aeiv/super-admin test passwords (hyphenated readable words plus
a `0123456789abcdef...` segment), config_failclosed matrix line, `sandbox-test.sh` 80/81 and 4 diff/test DSNs whose 7-8 char passwords equal ordinary words.
A random sample of 45 non-bulk rows (seed 7) was printed masked and read: all agree with their basis.

## Limitations
- Per-row verification is scripted; I did not eyeball all 6,600 rows. Bulk families (3,421 crypto-corpus, 1,734 SRI, 372 Cargo checksums,
  ~120 i18n) are justified by file-level properties checked once (corpus KEKs synthetic and absent from prod; SRI length; lock-file shape;
  locale JSON) plus a per-line token check, not by decrypting or recomputing every digest.
- The crypto corpora are accepted as non-secret because their key material derives from synthetic KEK passphrases; I did not re-derive and decrypt the blobs.
- Fixtures proven not to equal `.env.prod`/compose-prod secret values; I could not prove they are absent from the live prod host's runtime secrets
  (vault, host env) which are outside the repo.
- Git history was not scanned; only HEAD/working-tree contents of the cited lines. Secrets that were committed and later removed are out of scope here.
- Scripts live in scratch (`/tmp/claude-1000/s/163009519635/scratchpad/agent_s/`); if the scratch is cleared, rerun from the rules above.
- Rows in docs/evidence copies (e.g. `changes-since-pre-validation-backup.diff`) are historical diffs; their disposition says the literal is a fixture, not that the code is current.
