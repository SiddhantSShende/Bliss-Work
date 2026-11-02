# BlissWork Performance Remediation — Phase 0 Baseline

Date: 2026-11-02
Branch: `Prod-Sid`

## 1. Repository state

`git status` at the start of this phase:

```
Changes not staged for commit:
	deleted:    Bliss-Work/apps/mobile/.eslintrc.js
	modified:   Bliss-Work/apps/mobile/package.json
	modified:   Bliss-Work/package-lock.json
	modified:   Bliss-Work/package.json
	modified:   Bliss-Work/packages/shared/src/api/client.pathSafety.test.ts
	modified:   Bliss-Work/packages/shared/src/ws-client/WsClient.test.ts
	modified:   Bliss-Work/packages/shared/src/ws-client/WsClient.ts

Untracked files:
	Bliss-Work/apps/mobile/eslint.config.js
	Bliss-Work/docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md
```

**Ownership:** None of these files belong to this remediation effort. The mobile
eslint migration (`.eslintrc.js` → `eslint.config.js`, `package.json`/lockfile)
and the `WsClient`/`pathSafety` test changes are pre-existing, owned by other
(concurrent) work. The audit report is the prior phase's deliverable.
**None of these are touched or will be touched by remediation phases.**

No files relevant to performance remediation (messaging-svc Go source, Docker
Compose, go.mod files) have changed since the audit was written.

## 2. Verification of audit findings

### 2.1 Connection-pool starvation — CONFIRMED, more precisely scoped than the audit stated

`services/messaging-svc/internal/store/store.go` pins `pgxpool.MaxConns = 10` for
the primary pool and `= 5` for a secondary pool (`channels_membership.go:58`
comment). `internal/crypto/crypto.go:405-419` documents the exact problem: the
batch decrypt loop for `ListChannels`/`ListConversations`-style endpoints used
to run `Decrypt` (which can hit the DB on a DEK-version cache miss, and always
burns CPU on AES-GCM) once per row **while the SELECT's transaction/connection
was still open**, holding a pooled connection for the CPU-bound part too. The
documented fix is `PeekVersion` → `WarmVersions` → `DecryptCached`: read each
blob's key version without decrypting, warm every needed DEK while the
connection is open, commit/close, then decrypt the whole batch with **no**
connection held.

**Correction to the audit:** the fix is not binary "file has it or doesn't."
Verified by direct inspection:

- `internal/store/channels_read.go` has **both** patterns in the same file:
  - `ListChannels` (line ~104) and `scanRawChannelRows`/`decryptChannelRowCached`
    (lines 32-98) correctly use the warm-then-decrypt-after-commit pattern.
  - `ChannelMessages` (line 232) closes its `rows` cursor before decrypting
    (avoiding the "conn busy" pgx error), **but still calls
    `s.crypto.Decrypt(ctx, tx, orgID, r.bodyEnc)` in a per-row loop before
    `tx.Commit`** (line 342) — the transaction, and therefore the pooled
    connection, is held for the entire decrypt loop. This is the same
    unfixed pattern the audit described, in the *same file* as the fix.
- `internal/store/hydrate.go` (`HydrateMessages`, `threadsByIDs`) correctly
  decrypts only after `tx.Commit`/pool release (comment at line 174: "Decrypt
  with NO open connection at all").

Grep for `s.crypto.Decrypt(ctx, tx, ...)` (the connection-holding call,
as opposed to `DecryptCached`) across `internal/store/*.go` (excluding tests)
found **17 call sites across 11 files**:

| File | Line(s) | Loop over rows? |
|---|---|---|
| `channels_read.go` | 342 | Yes (per-message loop) |
| `mail_read.go` | 82, 169, 217, 398 | 169/217 are loops (recipients/attachments); 82/398 single-row |
| `message_stars.go` | 229 | Yes (loop) |
| `message_stars_history.go` | 388 | Single-row |
| `threads.go` | 306 | Likely loop (needs Step-1 re-check in Phase 1) |
| `attachments.go` | 476, 534 | 476 likely loop; 534 single-row |
| `mail_attachment_download.go` | 76 | Single-row |
| `mail_draft.go` | 319 | Single-row |
| `forward_link.go` | 246 | Single-row |
| `call_transcript.go` | 243, 297, 384 | 384 is in a loop (`readTranscript`); 243/297 single-row (append) |
| `consumer_dead_letters.go` | 144 | Likely loop (needs re-check) |

This supersedes the audit's "exactly 10 files" claim — the real count,
re-verified directly against current source, is **11 files, 17 call sites**,
not all of equal severity. Per-row-loop call sites (holding the connection for
N decrypts) are the higher-severity half; single-row call sites hold the
connection for one AES-GCM operation, which is lower severity but still an
avoidable hold under the documented policy.

**Phase 1 scope:** prioritize the loop call sites (`channels_read.go:342`,
`mail_read.go:169,217`, `message_stars.go:229`, `threads.go:306`,
`attachments.go:476`, `consumer_dead_letters.go:144`, `call_transcript.go:384`)
first; single-row sites are lower priority and should only be changed if doing
so doesn't add disproportionate complexity (per the project's coding-practices
guide — don't over-engineer a single-decrypt call site).

### 2.2 GOMAXPROCS / `automaxprocs` — AUDIT FINDING NEEDS RE-VERIFICATION, likely moot

All five Go services (`messaging-svc`, `notification-svc`, `region-bridge`,
`sticky-relay`, `ws-gateway`) declare `go 1.26` in `go.mod` and build from
`golang:1.26-alpine` in their Dockerfiles. None import `automaxprocs`.

This matters because Go's runtime became cgroup-aware for `GOMAXPROCS`
starting in Go 1.25 (the runtime now reads the container's CPU quota/period
and defaults `GOMAXPROCS` accordingly, without `automaxprocs`). Since every
service here is already on Go 1.26, **the audit's Phase-2 premise should be
re-verified against the actual Go 1.25/1.26 runtime behavior before adding a
new dependency** — introducing `uber-go/automaxprocs` on a runtime that
already handles this would be redundant complexity, contrary to the
"do not introduce unnecessarily" instruction already present in the original
Phase 2 prompt. Phase 2 should confirm this from the Go release notes/runtime
source before deciding whether any code change is needed at all.

### 2.3 messaging-svc resource allocation

`docker-compose.prod.yml` line ~447-448 gives `messaging-svc` `limits: {cpus:
2.00, memory: 1024M}` / `reservations: {cpus: 0.50, memory: 256M}` — the
highest CPU limit tier shared with only one or two other services in the file
(compose file has ~30 services total, most capped at 0.25-1.00 CPU / 128-512M).
This is a partial correction to the audit's "same allocation as lighter
services" framing — messaging-svc is *not* identical to the smallest services,
but Phase 3 should still check it against the service with the heaviest
resource grant in the file (`memory: 6144M` / `cpus: 2.00` at line ~562-563,
and `memory: 3G` at line ~680) to determine if messaging-svc is still
under-provisioned relative to its actual workload.

### 2.4 Observability baseline

Not re-verified in depth this phase; deferred to Phase 4 per the execution
order. The audit's claim of OTel/grpc deps being indirect-only (pulled by the
trace exporter, not real service-to-service gRPC) is consistent with there
being no `.proto` files found during the original audit and no `grpc.Dial`
calls across the Go services — Phase 4 should re-confirm this directly rather
than trusting the carry-over.

### 2.5 Tests/benchmarks baseline

Not run this phase (Phase 0 is read-only per the global rules). Phase 1 must
run `go test ./...` in `services/messaging-svc` before and after its changes
and record results in its own report.

## 3. Dependencies between phases / recommended execution order

Confirmed to match the brief's stated order — no changes recommended:

1. Phase 1 (Postgres pool) is independent of Phases 2-4 and should go first
   since it's the only "Critical" severity item with concrete, reproducible
   code evidence.
2. Phase 2 (GOMAXPROCS) depends on nothing from Phase 1; it should start by
   re-verifying whether it's needed at all per §2.2 above.
3. Phase 3 (resource allocation) should be informed by Phase 1's CPU-usage
   findings (decrypt-loop-while-holding-tx is also a CPU-bound hazard, not
   just a connection hazard) and by Phase 2's GOMAXPROCS conclusion.
4. Phase 4 (tracing) is independent but most useful *after* Phases 1-3 land,
   so the new spans have stable code to measure.
5. Phase 5 (benchmarking) must run after 1-4 to have both a fix and the
   instrumentation to measure it.
6. Phase 6 (final verification) last, as specified.

## 4. Open risks carried into Phase 1

- The decrypt-loop fix must preserve `RetryOnSerializationFailure` semantics
  (several of the affected functions wrap their tx in this retry helper) —
  moving decrypt outside the tx closure changes what gets retried on a
  serialization failure and must be done carefully per call site.
- `consumer_dead_letters.go` and `threads.go` call sites were identified by
  grep only in this phase, not read in full; Phase 1 Step 1 must read them
  before changing them, per the global "verify before trusting audit" rule.
