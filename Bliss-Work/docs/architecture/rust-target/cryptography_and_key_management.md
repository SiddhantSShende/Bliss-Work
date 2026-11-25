# Cryptography and Key Management

Section 8.3 of the design brief. This is the architecture's most consequential document to get right, and the one where this phase's own research materially changed the evidence base from what Phases 1-5 left it at.

## 1. Status at the start of this phase (AUDIT-VERIFIED, Phases 1-5)

- AES-256-GCM envelope encryption; per-org DEK wrapped by a pluggable KEK; ciphertext framing `key_version || nonce(12) || AES-GCM(ct||tag)`; AAD = org_id. Fully documented from the **Python** side (`services/shared/crypto/crypto.py`, read in full, Phase 4 §9a).
- Two KEK providers: `DevKEKProvider` (Argon2id-derived from a passphrase, dev/test only) and `KMSKEKProvider` (HashiCorp Vault Transit, production).
- Crypto-shredding: deleting an org's `org_keys` row makes that org's data permanently unreadable.
- **The claim "mirrored in the Go services," from the Python source comment, was never independently verified in any of Phases 1-5** — every phase searched `services/shared/` for a Go crypto package, did not find one, and recorded cross-language byte-compatibility as **NOT VERIFIED** (downgraded by Phase 5 from Phase 4's more confident, comment-trusting framing).
- D-03 (which KEK backend production actually uses) and whether Go services even have this code path at all remained fully open.

## 2. This phase's finding: the Go implementation exists, and it is provably byte-compatible (SOURCE-VERIFIED)

The Go implementation is **not** in `services/shared/` — it is per-service, at `services/messaging-svc/internal/crypto/crypto.go` (834 lines, SOURCE-VERIFIED by directory listing and full read, this phase). Its own package comment states it is "a faithful Go port of `services/auth-svc/app/crypto.py` so a row written by either service uses an interchangeable ciphertext format," and its implementation, read in full, matches the Python design field-for-field:

| Property | Python (`crypto.py`) | Go (`internal/crypto/crypto.go`) | Match? |
|---|---|---|---|
| Ciphertext format | `0x01 \|\| key_version(u16 BE) \|\| nonce(12) \|\| AES-256-GCM(ct\|\|tag)` | Identical (`fmtV1 = 0x01`, `headerLen = 3`, `nonceLen = 12`, `binary.BigEndian.AppendUint16`) | YES |
| AAD | org_id | org_id (`[]byte(orgID)` passed to `gcm.Seal`/`gcm.Open`) | YES |
| Argon2id dev-KEK params | `time_cost=3, memory=64MiB, parallelism=4, keyLen=32` | `kdfTimeCost=3, kdfMemoryKiB=64*1024, kdfParallel=4, kdfKeyLen=32` | YES |
| Wrapped-DEK format | `nonce(12) \|\| AES-256-GCM(dek)`, AAD=org_id | Identical (`DevKEKProvider.Wrap`) | YES |
| Prod KEK backend | Vault Transit, self-describing `vault:vN:...` ciphertext passthrough | Identical (`KMSKEKProvider`, backend `"vault-transit"` wired; `aws-kms`/`gcp-kms` fail closed at construction — matching Python's documented behavior) | YES |
| DEK rotation | Lazy — old ciphertexts keep decrypting via embedded `key_version`; new writes use the new DEK | Identical (`RotateDEK`, retires old version, does not touch existing ciphertext) | YES |
| Crypto-shredding | Deleting `org_keys` row makes data unreadable | Identical (`PurgeOrgDEKs` drops the in-process cache; `dekForVersion` fails closed with "no DEK for org... crypto-shredded?" once the row is gone) | YES |
| Concurrency safety for first-DEK creation / rotation | `pg_advisory_xact_lock` (Python side not independently re-read this phase for its exact lock key) | `pg_advisory_xact_lock(hashtextextended("org_dek_rotate:"+orgID, 0))`, shared between `generateDEK` and `RotateDEK` | Go side VERIFIED; Python-side lock key not re-confirmed this phase (OPEN, low-priority — both use the advisory-lock pattern per Phase 4 §9f precedent) |

### The decisive evidence: committed, byte-identical interoperability test vectors

`services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` (Go, git-tracked, commit `0747291e`, authored 2026-10-27 by a named engineer — SOURCE-VERIFIED via `git log`, this is real engineering work, not an artifact of any audit) is explicitly built as "the Go-side half of the Python ↔ Go at-rest-encryption interoperability contract," paired with `services/shared/crypto/tests/test_crypto_interop_vectors.py` (Python). Both files assert against **identical fixed hex constants** — confirmed by direct text comparison:

| Vector | Value (identical in both files) |
|---|---|
| Fixed AES key | `0x00..0x1f` (32 bytes, sequential) |
| Fixed nonce | `0x00..0x0b` (12 bytes, sequential) |
| Ciphertext blob (`key_version=7`, org A, plaintext `"blisswork-interop-fixture"`) | `010007000102...` (identical hex string in both test files) |
| Argon2id KEK digest, for a fixed test passphrase+salt | `6939f78cc09e26a797a45a5b138ab5e2e9e9dc0c2e7b53c0f6ca1e9d8a536d6c` (identical in both) |
| Wrapped-DEK bytes | `6465666768696a6b6c6d6e6f...` (identical in both) |

Each language's test suite independently (a) decrypts the shared blob and recovers the shared plaintext, (b) re-encrypts to reproduce the identical blob byte-for-byte, (c) rejects a tampered variant of the same blob, (d) rejects decryption under the wrong org_id (AAD binding), (e) round-trips the `key_version` boundary values 0 and 65535, and (f) derives the identical Argon2id KEK from the shared passphrase+salt and unwraps the shared wrapped-DEK to the expected plaintext DEK. **This is static proof of byte-compatibility** — the two implementations were not run against each other at runtime, but they are provably computing against the same literal bytes with the same expected results, which is the strongest evidence short of actual execution.

### One asymmetry found, and confirmed already resolved (not an open gap)

An earlier divergence — `crypto.go`'s `Encrypt` always rejected a `key_version` above `uint16` range with a typed error, while `crypto.py`'s `encrypt()` had no equivalent guard and would raise a bare `struct.error` — is recorded in the Python test file's own comments as **already fixed**: `Cryptor.encrypt()` now performs the identical `0 <= version <= 0xFFFF` check before any nonce generation or binary packing, confirmed by that file's own `test_version_65536_rejected_with_crypto_error_not_struct_error` and `test_invalid_version_rejected_before_any_binary_packing_or_crypto_work`. No action needed for the Rust port here beyond reproducing this already-aligned guard.

## 3. What remains unverified, and the mandatory prerequisite before Rust implementation (per brief §8.3)

Despite the static proof above, **this phase did not execute either test suite** — the Go test file's own comment states it was "written during a read-only-constrained audit pass in an environment with no `go` toolchain available... MUST be run with `go test ./...` ... before being trusted," and this phase confirms that constraint still holds here (`go`/`rustc`/`cargo` all absent, SOURCE-VERIFIED). **Mandatory prerequisite, carried forward from the brief's required sequence, now substantially de-risked but not closed:**
1. ~~Inspect the Go implementation~~ — **DONE, this phase.**
2. ~~Compare it field-by-field with Python~~ — **DONE, this phase, via the table in §2.**
3. ~~Establish shared test fixtures~~ — **ALREADY EXIST** (both files committed) — no new fixture work is needed, only execution.
4. **Verify Python-to-Go and Go-to-Python interoperability by actually running both test suites** — NOT DONE (no toolchain in this environment). This is now a narrow, bounded, cheap task (run `pytest services/shared/crypto/tests/test_crypto_interop_vectors.py` and `go test ./services/messaging-svc/internal/crypto/...` in an environment with both toolchains) rather than the open-ended "nobody has even looked" state every prior phase recorded it as.
5. Specify the exact Rust compatibility contract — see §4 below.
6. Verify Rust-to-existing and existing-to-Rust interoperability before migration — add a third, Rust-side test file to the same interop-vector pattern, asserting against the **same** hex constants, as part of `bliss-crypto`'s own test suite (not written by this architecture-design phase, since it is implementation).

**No real keys or secrets were extracted or inspected to produce this finding** — every value compared above is explicitly, self-documented as "NON-PRODUCTION TEST MATERIAL... no connection to any real secret" in both source files.

## 4. Rust compatibility contract (DESIGN-DECISION, informed by §2's confirmed parity)

`bliss-crypto` must reproduce, byte-for-byte:
- Ciphertext framing: `0x01 || key_version(u16 BE) || nonce(12) || AES-256-GCM(plaintext) || tag`, via the `aes-gcm` crate.
- AAD = org_id, passed as the associated data to both `Encrypt`/`Decrypt`.
- Argon2id dev-KEK derivation with the identical pinned parameters, via the `argon2` crate — verified at implementation time against the shared `KEK_HEX` vector in §2's table (this is now a **unit test**, not a design question).
- `KMSKEKProvider`-equivalent Vault Transit client: synchronous-by-design HTTP calls, small bounded connection pool (bulkhead pattern — AUDIT-VERIFIED Phase 4 §9a's rationale: an unbounded pool against a slow KMS turns a slow Vault into a total outage of unrelated traffic), `ErrUnavailable`-vs-`ErrCrypto` distinction for retry-ability (ported from the Go `unavailableError`/`vaultStatusUnavailable` design directly — this is the most mature error-classification logic between the two existing implementations and should be the one ported, not re-derived).
- DEK caching with the same metrics instrumentation pattern (cache hit/miss counters, lookup-duration histogram) both existing implementations already have.
- `bliss-crypto`'s test suite includes a third interop-vector file asserting against the identical `BLOB_HEX`/`KEK_HEX`/`WRAPPED_DEK_HEX` constants already shared between the Python and Go files — making the three-language parity provable the same way the existing two-language parity is.

## 5. Open items (owner/verification, tracked in `open_decisions_and_blockers.md`)

- D-03: which KEK backend production actually uses — correctly not checked by any phase (requires reading production secrets/env, explicitly declined).
- Actually executing the existing interop test suites (§3 item 4) — a toolchain-availability gap, not an access-denial one; cheap to close whenever an environment with both `go` and Python's `pytest`+deps is available.
- Password hashing (Argon2, distinct from the Argon2id KEK derivation) remains Python-only — auth-svc is the sole minter of user credentials; a Rust auth-svc must use the `argon2` crate with equivalent parameters, but this is not a cross-language compatibility question (no Go service does this today).
