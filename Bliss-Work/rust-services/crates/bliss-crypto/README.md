# bliss-crypto

At-rest column encryption, **byte-compatible** with `services/shared/crypto/crypto.py` (Python) and `services/messaging-svc/internal/crypto/crypto.go` (Go). A row written by any of the three is readable by the others; the format is fixed by data already in production.

| | |
|---|---|
| Ciphertext | `0x01 ‖ key_version (u16 BE) ‖ nonce (12) ‖ AES-256-GCM(ct ‖ tag)`, AAD = org id (UTF-8) |
| Envelope | per-org 32-byte DEK, wrapped by a KEK; wrapped dev DEK = `nonce(12) ‖ AES-256-GCM(dek)`, AAD = org id |
| Dev KEK | Argon2id, `t=3, m=64 MiB, p=4, len=32` (pinned) from `DATA_MASTER_PASSPHRASE` + salt (≥ 16 bytes) |
| Prod KEK | HashiCorp Vault Transit (`vault:vN:…` ciphertext stored verbatim) |
| Blind index | `HMAC-SHA256(key, strip(lower(value)))`, `key = SHA-256(DATA_BLIND_INDEX_KEY)` |

No cryptographic algorithm is implemented here; AES-GCM, Argon2id, HMAC and SHA-256 come from the RustCrypto crates. Secrets are zeroized on drop and never `Debug`-printed; every error message is a fixed string (at most an org id and a version).

## Pieces

* `envelope`, `kek`, `vault`, `blind`, `key`, `error` — the primitives.
* `Cryptor<K, S>` — per-org DEK management over a `KekProvider` and a `DekStore`: TTL cache (default 300 s), single-flight cold lookups, lazy rotation, `purge_org` for crypto-shredding, batch decrypt for connection-free hot paths, and the original's **cache-a-new-key-only-on-COMMIT** rule (a rollback must not leave a key that exists in no table).
* `pg::PgDekStore` (feature `postgres`) — the real `org_keys` table through [`bliss-db`](../bliss-db) transactions, with the same SQL and the same advisory-lock key (`hashtext('org_dek_rotate:<org>')`) as Python, so mixed Python/Rust replicas serialise first-key creation and rotation on one lock.
* `store::memory` (feature `test-support`) — an in-memory transactional store for tests.
* DEK-cache metrics with the Python/Go names (`dek_cache_hits_total`, `dek_cache_misses_total`, `dek_cache_lookup_duration_seconds{outcome}`).

## How compatibility is proven (not assumed)

1. **Fixed vectors** shared by the Python and Go test suites, extracted by a script that refuses to proceed unless the two languages agree (`tests/data/extract_interop_vectors.py`): the blob, tamper, v0/v65535 boundaries, the Argon2id KEK, the wrapped DEK — consumed and re-created byte for byte.
2. **The real, deployed Python `Cryptor`** (from the legacy `auth-svc` image; its `crypto.py` is verified byte-identical to the repo's) generates a corpus — key creation, two rotations, 198 ciphertexts across 3 KEK configurations including a non-ASCII passphrase and org id, 474 blind-index inputs each — that Rust must read; and Rust generates one that the production Python `Cryptor.decrypt` must read. Result: **0 mismatches both ways** (`tests/interop/run-interop.sh`).
3. **Exhaustive Unicode agreement**: blind indexes depend on `str.lower()`/`strip()`, which depend on the interpreter's Unicode table. CPython 3.13 is Unicode 15.1; Rust's tables are newer and would lowercase characters added since (e.g. U+1C89), silently stranding a stored login lookup. The normalisation is therefore **pinned to the legacy tables** (a generated table of code points unassigned in 15.1) and tested against CPython for **every code point**.

## Deliberate differences from the Python implementation

* DEKs must be exactly 32 bytes (Python would silently accept 16/24 and select AES-128/192).
* Vault failures are classified retryable-vs-permanent as in the Go implementation (`CryptoError::is_unavailable`), which the design names as the more mature; Python lumps them. As in Python, a 3xx is never followed (the token would go with it); here it is also tested.
* A key unwrap that yields a malformed value fails closed as `UnwrapFailed` (Python could raise an unclassified error).
* No process-global singleton: construct a `Cryptor` and share it (`Arc`).

## Known, inherited properties

* A `Cryptor` used with a transaction whose end cannot be observed does not cache a freshly generated key, but a *second* call in that same uncommitted transaction reads its own pending row and may cache it early (identical to Python). `bliss-db` transactions always report their end.
* First-key creation holds the process-local per-org lock while waiting for the database advisory lock, so a transaction that creates an org's first key and then calls `rotate_dek` on the same org from another task can deadlock against a concurrent creator (identical to Python).
* Constant-time comparison: this crate compares no secrets itself — GCM tag verification is constant-time inside `aes-gcm`, and blind indexes are compared by the database.

Out of scope here (later crates/services): password hashing (auth-svc), JWT, the audit hash chain, Razorpay HMAC.

## Testing

```bash
tools/dev/cargo.sh test -p bliss-crypto                 # 58 unit + 6 vector + 5 python-corpus tests, no database
crates/bliss-crypto/tests/interop/run-interop.sh        # both directions against the real Python crypto.py
crates/bliss-db/tests/run-db-tests.sh                   # + 8 tests over the real org_keys table (throwaway Postgres)
```
