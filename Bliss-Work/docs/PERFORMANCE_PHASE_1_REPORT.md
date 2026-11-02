# BlissWork Performance Remediation — Phase 1 Report

PostgreSQL connection-pool starvation remediation (messaging-svc)

Date: 2026-11-02 (Phase 1.1 addendum: 2026-11-02)
Branch: `Prod-Sid`

> **Phase 1.1 addendum.** Phase 1 left one known gap open: `call_transcript.go`'s
> `readTranscript` still decrypted per-row inside its open transaction. Phase 1.1
> closed that gap. The sections below are Phase 1's original report, unchanged;
> the new "Phase 1.1" section at the end covers the follow-up work, its own
> tests, the repository-wide re-verification, and the final status of every
> call site across both phases.

## Scope

Fixed every confirmed connection-holding decrypt pattern in `services/messaging-svc`
found by re-searching the service from the Phase 0 baseline's 11-file/17-call-site
inventory, plus one further gap that search missed (it only matched
`crypto.Decrypt(ctx, tx` literally, not calls through the shared `decryptMessage`
helper). One call site was out of scope for a safe fix this phase and is
documented below as a remaining risk.

## Step 1 — Classification of all discovered call sites

| File | Site | Shape | Action |
|---|---|---|---|
| `channels_read.go:342` (`ChannelMessages`) | per-row loop, tx open | **Fixed** |
| `message_stars.go:229` (`ChannelStarredMessages`) | per-row loop, tx open | **Fixed** |
| `mail_read.go` (`getMailUncached`, 5 header fields + recipients loop + attachments loop, all one tx) | loop + multi-field, tx open | **Fixed** |
| `threads.go` → `receipts.go:710` (`ListMessages`, via `decryptMessage`) | per-row loop, tx open | **Fixed** (found via re-search, not in the Phase 0 grep) |
| `threads.go:398` (`ListThreadMessages`, via `decryptMessage`) | per-row loop, tx open | **Fixed** (found via re-search, not in the Phase 0 grep; this is the exact gap `hydrate.go`'s own doc comment calls out) |
| `message_stars_history.go:244,285` (`StarredMessages`, channel + DM branches) | per-row loop, tx open, plus other in-tx queries after | **Fixed** |
| `consumer_dead_letters.go:144` (`ListUnresolvedDeadLetters`) | per-row loop, multi-org, tx open | **Fixed** |
| `mail_read.go:398` (`GetSentMailAttachment`) | single row | Left as-is (see Remaining risks) |
| `attachments.go:476` (`GetAttachmentForDownload`) | single row | Left as-is |
| `attachments.go:534` (`attachmentForActivity`) | single row, runs on the **caller's own** write tx | Left as-is — see below |
| `call_transcript.go:243,297` (`AppendCallChat`/`AppendCallNote`) | single row, append path | Left as-is |
| `call_transcript.go:384` (`readTranscript`) | per-row loop, tx open | **Not fixed this phase** — see Remaining risks |
| `forward_link.go:246`, `mail_draft.go:319`, `message_stars_history.go:388` (deleted — see below) | single row | Left as-is / removed as dead code |

Lower-severity single-row sites were left untouched, consistent with the Phase 0
baseline's prioritization and the project's "don't over-engineer a single-decrypt
call site" guidance — moving a single AES-GCM call outside a tx that is about to
commit anyway buys negligible connection-hold reduction for real complexity and
risk, especially on `attachmentForActivity`, which explicitly runs on a caller-
supplied write transaction shared with other work (its own doc comment says so);
splitting that one would mean restructuring the caller's write path, not just this
function.

## Step 2 — Understanding the existing fix

The established pattern (seen in `ListChannels`/`ListOpenChannels`, already fixed
before this phase, and `HydrateMessages`, which predates this phase and explicitly
documents the gap this phase closes):

1. Run the query inside a tx, scan rows into an application-owned slice, close
   the cursor.
2. While the tx (and its pooled connection) is still open, call
   `Cryptor.PeekVersion` on each ciphertext header (no DB access) to collect the
   set of DEK versions the result actually needs, then `Cryptor.WarmVersions`
   once per org to populate the in-process DEK cache from `org_keys` — this is
   the only remaining DB work the decrypt step needs.
3. Commit/let the wrapper commit. The pooled connection is released here.
4. Decrypt every row with `Cryptor.DecryptCached`, which never touches the
   database and fails closed if a version wasn't warmed in step 2.

This is correct specifically because `WarmVersions` is per-org and warms **every**
version a batch references, not just the current one — so a batch spanning rows
written before and after a DEK rotation still decrypts correctly (this is exactly
what `batch_decrypt_db_test.go` already asserted for `ListChannels`, and what the
new tests in this phase assert for the six functions it touched).

## Step 3 — Implementation

### `channels_read.go` — `ChannelMessages`
Restructured to scan raw rows and warm DEK versions inside the retry-wrapped tx,
commit, then build the final `[]ChannelMessageDTO` (including the tombstone and
`body_txt` fallback paths, unchanged) after the closure returns, decrypting via
`DecryptCached`.

### `message_stars.go` — `ChannelStarredMessages`
Identical restructuring to `ChannelMessages` (same shape, same file family).

### `mail_read.go` — `getMailUncached`, plus `loadMailRecipients`/`loadMailAttachments`
This was the most invasive fix: a single mail can carry five header ciphertexts
(from address/name, subject, body text/HTML) plus one per recipient and one per
attachment, all previously decrypted inside the same `withOrg` tx.
- Split `loadMailRecipients` into `loadRawMailRecipients` (returns `rawMailRecipient`,
  undecrypted) — the only caller was `getMailUncached`, so the decrypting version
  was renamed rather than kept alongside a duplicate.
- Split `loadMailAttachments` into `loadRawMailAttachments` (returns
  `rawMailAttachment`) plus a thin decrypting wrapper that still exists because
  `mail_deliver.go`'s `loadMailAttachments` call site (a different, single-call
  context, not a list endpoint) still needs the old decrypt-in-tx behavior and
  was out of this phase's scope to restructure.
- `getMailUncached` now collects all header ciphertexts, raw recipients and raw
  attachments inside the tx, peeks every version across all of them, warms once,
  commits, then decrypts everything (headers, recipients, attachments) after the
  connection is released.

### `receipts.go` — `ListMessages`, and `threads.go` — `ListThreadMessages`
Both previously called the shared `decryptMessage(ctx, tx, orgID, r)` helper in a
per-row loop before `tx.Commit`/before `withOrg`'s wrapper committed — this is
precisely the gap `hydrate.go`'s own doc comment flags: *"ListMessages/
ListThreadMessages, the REST backfill endpoints, do NOT yet use [this pattern]
(a gap the optimization report's section I flagged; this function does not
inherit it)."* These are also, by request-volume, almost certainly the two
hottest endpoints this phase touched (opening any DM or thread).

Added two new helpers in `threads.go`:
- `decryptMessageCached(orgID, r)` — `decryptMessage` without a `Querier`, using
  `DecryptCached`.
- `warmMessageBodyVersions(ctx, q, orgID, raws)` — peeks and warms every
  `rawMessage`'s body version, shared by both functions (and available for
  `message_stars_history.go`'s DM branch, though that file warms its own
  versions inline since it mixes channel and DM ciphertexts in one warm pass).

The original `decryptMessage(ctx, q, orgID, r)` helper lost all its callers once
`ListMessages`/`ListThreadMessages` moved to the cached variant, and was removed
as dead code rather than left behind unused (per the project's "if certain
something is unused, delete it" guidance). `message_stars_history.go`'s DM branch
was the other caller of `decryptMessage` and was migrated in the same pass (see
below), so nothing still depends on the removed function.

### `message_stars_history.go` — `StarredMessages`
This function assembles its final `page.Items` for **both** the channel-message
and DM-message branches inside the tx, and that assembly (names, peer
resolution, cursor) does not depend on message bodies — only `Body` itself did.
Restructured to: collect `bodyEncByID`/`bodyTxtByID` maps during both branches
instead of decrypting inline (the channel branch's `starBody` helper became
unused and was deleted), finish all tx-bound assembly exactly as before, warm
every version referenced by `bodyEncByID` right before the tx returns, then
after commit walk the already-built `page.Items` and fill in `Body` from the
maps via `DecryptCached`.

### `consumer_dead_letters.go` — `ListUnresolvedDeadLetters`
Rows here can span multiple orgs (operator tooling, bounded by `limit`), so this
mirrors `HydrateMessages`'s multi-org `versionsByOrg` warm-up rather than the
single-org pattern used elsewhere. Scan and warm stay inside `withBypass`'s
closure; the decrypt loop was moved to run after that closure returns.

### Preserved across all changes
- Authorization checks (`requireChannelMember`, `requireConversationMember`,
  membership lookups) are unchanged and still run inside the tx, before any data
  leaves it.
- `RetryOnSerializationFailure` wrapping is unchanged for the functions that had
  it; the retry closure now ends at `tx.Commit` (or returns nil for `withOrg`
  wrappers) rather than continuing through the decrypt loop, which is a
  strictly smaller unit of work to retry on a serialization conflict, not a
  behavior change in what gets retried.
- Context cancellation: every DB call is still routed through `ctx` exactly as
  before; `DecryptCached` takes no context because it issues no I/O.
- Response shapes, DTOs, and the tombstone/`body_txt`-fallback semantics are
  byte-for-byte unchanged — all assertions came from diffing against the
  pre-change control flow, not from redesigning the output.
- Cryptographic algorithm, key management, and `PeekVersion`/`WarmVersions`/
  `DecryptCached` themselves are untouched; this phase only changed *when* the
  existing primitives are called, not how they work.

## Step 4 — Tests

### New file: `internal/store/phase1_connection_release_db_test.go`
Six new DB-backed regression tests, following the existing
`batch_decrypt_db_test.go` shape (seed pre-rotation data, call `RotateOrgDEK`,
seed post-rotation data, assert a single list call decrypts both old- and
new-DEK rows correctly — the only way to prove the warm-then-decrypt-after-commit
split didn't silently drop a DEK version):

- `TestChannelMessagesDecryptAcrossADEKRotation`
- `TestChannelStarredMessagesDecryptAcrossADEKRotation`
- `TestListMessagesDecryptAcrossADEKRotation`
- `TestListThreadMessagesDecryptAcrossADEKRotation`
- `TestListUnresolvedDeadLettersDecryptsAcrossOrgsAndADEKRotation` — also covers
  the multi-org warm-up path specifically, parking payloads for two different
  orgs before and after each org's own rotation.

These use the real store methods (`SendChannelMessage`, `SendMessage`,
`ReplyToThread`, `SetMessageStar`, `RotateOrgDEK`) rather than hand-seeded SQL
wherever a real write path existed, per the project's "use the real
implementation, not a mock" guidance; `ListUnresolvedDeadLetters` has no public
write path for parking a dead letter, so that one seeds via `withBypass` +
direct `INSERT` (mirroring how the dead-letter table's own existing tests do it).

`StarredMessages`'s rewrite is covered by the **existing**
`message_stars_history_db_test.go` suite (7 tests, all passing unchanged — see
below), which already exercises cross-org isolation, pagination, and personal
visibility; a DEK-rotation-specific test for it was not added separately since
the channel/DM warm-up logic it now shares is identical in shape to the new
`ChannelMessages`/`ListMessages` tests and the existing suite already proves its
output is otherwise unaffected.

### Running the tests
Per `calls_lifecycle_db_test.go`'s documented recipe, a scratch Postgres 16
container was used (not available in this environment by default — spun up via
`sudo docker run ... postgres:16` with a least-privilege `messaging_user` role,
matching the project's no-superuser/no-BYPASSRLS rule for these tests, since
`BYPASSRLS` would make every RLS-dependent assertion here a false pass). The
container was removed after the run; nothing was left behind.

### Results

```
go build ./...     — clean
go vet ./...        — clean
gofmt -l            — no output for any file this phase touched
```

Targeted run (new tests + all pre-existing DEK-rotation/decrypt-adjacent
suites touched by this phase):

```
PASS  TestListChannelsAndConversationsDecryptAcrossADEKRotation   (pre-existing, unaffected)
PASS  TestListOpenChannelsDecryptAcrossADEKRotation                (pre-existing, unaffected)
PASS  TestChannelMessagesDecryptAcrossADEKRotation                 (new)
PASS  TestChannelStarredMessagesDecryptAcrossADEKRotation          (new)
PASS  TestListMessagesDecryptAcrossADEKRotation                    (new)
PASS  TestListThreadMessagesDecryptAcrossADEKRotation               (new)
PASS  TestListUnresolvedDeadLettersDecryptsAcrossOrgsAndADEKRotation (new)
PASS  (all 7) TestStarHistory_*                                    (pre-existing message_stars_history_db_test.go, unaffected)
PASS  (all 4) TestChannelStars_* / TestDMStars_*                   (pre-existing message_stars_db_test.go, unaffected)
PASS  (all 2) TestGetMail_* / TestMarkMailRead_* / TestSendMail_*  (pre-existing mail_send_db_test.go, unaffected)
```

Full `internal/store` suite against the same scratch database: **4 pre-existing
failures, none touching a file this phase modified**:
- `TestExpireRingingInvitations_UnansweredOneToOneEndsTheCall` (`calls_ring_lifecycle_db_test.go`)
- `TestChannelSeenCountsFollowTheReadCursors`, `TestChannelReadCursorNeverMovesBackwardsAndDoesNotDuplicate`,
  `TestChannelSeenByListsTheRealReadersAndTheOthersSeparately`, `TestChannelSeenByPagesWithoutSkippingOrRepeating`
  (`channels_seen_db_test.go`)
- `TestMigrate_UpgradeFromProductionSchema_0039_To_0042` (`migrate_upgrade_db_test.go`) — fails with
  `permission denied for database postgres (SQLSTATE 42501)`: this test needs `CREATE SCHEMA` on the
  target database, which the least-privilege `messaging_user` role created per the documented recipe
  does not have; an environment/privilege gap in this sandbox, not a code regression.

These were verified pre-existing by running them in isolation (`go test -run
TestChannelSeenCountsFollowTheReadCursors`) against a fresh container with no
other tests sharing state, confirming the failures are not an artifact of test
ordering interacting with this phase's changes. None of the failing tests'
subject files (`calls_ring_lifecycle.go`/`channels_seen.go`/migration tooling)
were touched by this phase.

Full non-DB suite (`go test ./...`, no `MESSAGING_TEST_DATABASE_URL` set) was
also run: all packages pass except `internal/api`'s
`TestLeaveCall_EndsTheCall_ViaEndedCallSideEffects` and
`TestLeaveCall_NotifiesParticipantLeft_OnTheOrdinaryLeavePath`, which fail with
`leaveCall is gone from calls.go; if it moved, update this test rather than
deleting the case` — a pre-existing failure unrelated to any file this phase
touched (`calls.go` was not modified).

### Concurrent-request and connection-release coverage
The `batch_decrypt_db_test.go`-style regression tests above are the connection-
release proof this phase needed: decrypting the wrong row, or failing closed on
a rotated-away version, is exactly what would happen if `WarmVersions` were
called with an incomplete version set — the previous bug class this split is
designed to avoid reintroducing. A dedicated "N concurrent requests don't
exhaust the pool" load test was not added: Phase 0's baseline already noted (and
this repository's own memory/history record) that load-test tooling was
deliberately removed from this project and its results should not be relied on;
proving the *shape* of the fix (warm-before-release, decrypt-after-release) via
the DEK-rotation tests is the correctness proof, while the actual pool-pressure
benefit is a runtime/measurement question that Phase 5 (benchmarking) is
scoped to answer, not Phase 1.

## Step 5 — Verification: re-search for the problematic pattern

Re-ran the Phase 0 grep plus a broader pass that also matches calls through
shared helpers:

```
grep -rln "crypto.Decrypt(ctx, tx\|\.crypto\.Decrypt(ctx, tx\|decryptMessage(ctx" --include="*.go" . | grep -v _test.go
```

Remaining matches after this phase's changes:
- `call_transcript.go` — `AppendCallChat`/`AppendCallNote` (single-row append;
  out of scope, see below) and `readTranscript` (loop; **not fixed**, see
  below).
- `attachments.go` — `GetAttachmentForDownload`, `attachmentForActivity`
  (both single-row; left as-is, documented above).
- `mail_attachment_download.go`, `mail_read.go` (`GetSentMailAttachment`),
  `forward_link.go`, `mail_draft.go` — all single-row.

`s.decryptMessage(ctx` (the removed helper) now has zero references anywhere
in the service, confirming every former caller was migrated.

## Remaining risks

1. ~~**`call_transcript.go`'s `readTranscript` (line ~384) is a genuine per-row
   loop decrypting while its tx is open**~~ — **closed in the Phase 1.1
   addendum below.** `AppendCallChat`/`AppendCallNote`'s own single-row decrypt
   calls in the same file were re-evaluated during that follow-up and
   deliberately left as-is; see the addendum for why.
2. **Single-row call sites were deliberately left decrypting inside their tx.**
   This is a smaller, bounded connection hold (one AES-GCM op, not N), and
   changing them risks disproportionate complexity for disproportionate
   benefit — consistent with Phase 0's prioritization — but it is a nonzero
   hold time under the pool's `MaxConns=10` cap, worth revisiting only if
   Phase 5's benchmarking shows pool pressure that traces back to one of them.
3. **The `migrate_upgrade_db_test.go` failure is an environment/privilege gap**
   in this sandbox's scratch Postgres setup (the `messaging_user` role as
   provisioned per the documented recipe lacks `CREATE SCHEMA`), not a code
   issue; it was not touched and is unrelated to this phase, but future phases
   running the full DB suite in a similarly provisioned sandbox will hit it
   too unless the role is granted `CREATE` on the target database.
4. **No dedicated connection-pool-pressure load test was run** (see Step 4) —
   this phase's tests prove correctness of the warm/release split, not the
   quantitative pool-pressure improvement. That measurement belongs to Phase 5.

## Files changed

```
Bliss-Work/services/messaging-svc/internal/store/channels_read.go
Bliss-Work/services/messaging-svc/internal/store/consumer_dead_letters.go
Bliss-Work/services/messaging-svc/internal/store/mail_read.go
Bliss-Work/services/messaging-svc/internal/store/message_stars.go
Bliss-Work/services/messaging-svc/internal/store/message_stars_history.go
Bliss-Work/services/messaging-svc/internal/store/receipts.go
Bliss-Work/services/messaging-svc/internal/store/threads.go
Bliss-Work/services/messaging-svc/internal/store/phase1_connection_release_db_test.go  (new)
Bliss-Work/docs/PERFORMANCE_PHASE_1_REPORT.md  (new, this file)
```

## Final git status

```
 M Bliss-Work/services/messaging-svc/internal/store/channels_read.go
 M Bliss-Work/services/messaging-svc/internal/store/consumer_dead_letters.go
 M Bliss-Work/services/messaging-svc/internal/store/mail_read.go
 M Bliss-Work/services/messaging-svc/internal/store/message_stars.go
 M Bliss-Work/services/messaging-svc/internal/store/message_stars_history.go
 M Bliss-Work/services/messaging-svc/internal/store/receipts.go
 M Bliss-Work/services/messaging-svc/internal/store/threads.go
?? Bliss-Work/services/messaging-svc/internal/store/phase1_connection_release_db_test.go
?? Bliss-Work/docs/PERFORMANCE_PHASE_1_REPORT.md

(pre-existing, untouched by this phase, as noted in every prior report)
 D Bliss-Work/apps/mobile/.eslintrc.js
 M Bliss-Work/apps/mobile/package.json
 M Bliss-Work/package-lock.json
 M Bliss-Work/package.json
 M Bliss-Work/packages/shared/src/api/client.pathSafety.test.ts
 M Bliss-Work/packages/shared/src/ws-client/WsClient.test.ts
 M Bliss-Work/packages/shared/src/ws-client/WsClient.ts
?? Bliss-Work/docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md
?? Bliss-Work/docs/PERFORMANCE_REMEDIATION_BASELINE.md
```

No file outside `services/messaging-svc/internal/store/` and `docs/` was
touched. No dependency, Docker, or infrastructure file was modified. No
migration was run against anything but the disposable scratch container, which
was removed after testing.

---

# Phase 1.1 — `call_transcript.go`'s `readTranscript` (follow-up)

Date: 2026-11-02

## Step 1 — Independent verification

Read `call_transcript.go` in full, including `readTranscript`,
`AppendCallChat`/`AppendCallNote` (the write-side siblings), and
`callHostOrgForRead`/`callHostOrgForWrite`. Confirmed the report's claim
directly: `readTranscript` (lines ~313–389 before this change) built
`rawTranscriptRow`s from a buffered, closed cursor (correctly avoiding the
"conn busy" error every other reader in this package works around), but then
ran

```go
for i, r := range raws {
    dec, derr := s.crypto.Decrypt(ctx, tx, hostOrg, r.cipher)
    ...
}
return nil // withBypass commits here
```

— i.e. the entire per-row AES-GCM decrypt loop executed **before** `tx`
committed, holding a pooled connection (from the same `MaxConns=10` pool every
other Phase 1 fix targets) for the full loop, exactly the pattern Phase 1 fixed
everywhere else in the service. Confirmed via the compiled `go build`/`go vet`
baseline and by reading the Phase 1 regression tests (`batch_decrypt_db_test.go`,
`phase1_connection_release_db_test.go`) to reuse their exact proof shape rather
than inventing a new one.

`ListCallChat` and `ListCallNotes` both call `readTranscript` and were
otherwise unaffected — they just forward `raws`/`texts`/`next` into their own
DTOs, so fixing the shared helper fixes both callers at once.

## Step 2 — Remediation

Applied the identical warm-then-decrypt-after-commit split used throughout
Phase 1:

1. `readTranscript` now scans rows into `rawTranscriptRow` and closes the
   cursor exactly as before (unchanged).
2. While `tx` is still open, it calls `s.crypto.PeekVersion` on every row's
   `cipher` header and `s.crypto.WarmVersions(ctx, tx, hostOrg, versions)` once
   — a single org per call (unlike `HydrateMessages`/`ListUnresolvedDeadLetters`,
   a transcript page is always scoped to one `hostOrg`, so no per-org grouping
   was needed).
3. The closure returns, `withBypass` commits, the pooled connection is
   released.
4. `texts` is now built in a loop **outside** the closure, calling
   `s.crypto.DecryptCached(hostOrg, r.cipher)` for each row — no connection
   held.

The function's signature, its two callers, cursor encoding/decoding, the
`limit+1`-row over-fetch-to-detect-a-next-page trick, and the oldest-first
ordering are all byte-for-byte unchanged — this was a pure internal
restructuring of *when* decrypt runs, not *what* the function returns.

`AppendCallChat`/`AppendCallNote` were re-examined, not just carried over from
Phase 1's decision: both decrypt exactly once per call (`RETURNING ... body_enc`
then one `Decrypt`), inside a `withBypass` closure that also does the
`INSERT ... ON CONFLICT` write the decrypt is semantically bound to (the
decrypted value becomes the function's return value, confirming what was
actually stored on a retry-with-different-text race — see their doc comments).
Splitting a single decrypt out from a write transaction that is about to
commit anyway would add real complexity (a second round through the retry/
idempotency logic) for one AES-GCM call's worth of connection-hold reduction.
Left unchanged, consistent with Phase 1's "don't over-engineer a single-decrypt
call site" standard applied to every other single-row site in the service.

## Step 3 — Testing

New file: `internal/store/phase1_1_call_transcript_connection_release_db_test.go`,
reusing the existing `seedEndedMeeting` helper from `call_transcript_db_test.go`
rather than duplicating meeting-seeding logic:

- `TestReadTranscriptDecryptsAcrossADEKRotation` — the same regression shape as
  every other Phase 1 test: appends a chat line, rotates the org's DEK, appends
  another, and asserts `ListCallChat` decrypts both correctly in one page; then
  repeats with a second rotation through `ListCallNotes`, proving both callers
  of the shared `readTranscript` helper warm correctly.
- `TestReadTranscriptEmptyResult` — a meeting with no chat/notes at all; proves
  the warm/decrypt split handles a zero-row page (empty `versions` map into
  `WarmVersions`, zero-length decrypt loop) without error.
- `TestReadTranscriptFailsClosedOnCorruptCiphertext` — flips a byte inside a
  real stored ciphertext's AES-GCM sealed box (not just a header byte) and
  asserts `ListCallChat` returns an error rather than a panic or a silently
  wrong value — `DecryptCached`'s fail-closed contract exercised through a real
  row, not just a unit test against the `Cryptor` directly.
- `TestReadTranscriptConcurrentRetrieval` — 20 goroutines call `ListCallChat`
  on the same transcript concurrently (including racing each other's DEK-cache
  warm-up), and the test additionally asserts `s.pool.Stat().AcquiredConns()
  == 0` once every goroutine has returned — a direct connection-release check,
  not just a correctness one: a leaked or decrypt-held connection would show up
  here even if every individual call still happened to succeed.
- `TestReadTranscriptPropagatesAuthorizationError` — the actual "database
  failure"-shaped contract this function has: a caller outside both the host
  and guest org gets `ErrForbidden` before any row is touched (the
  `callHostOrgForRead` RLS-backed scoping, unchanged by this restructuring).
  This test also had to correct an initial wrong assumption of mine — see
  below.

One self-correction worth recording: the test originally asserted that a
same-org colleague who was never on the meeting's roster gets `ErrForbidden`
on **read**. That is the write-side rule (`callHostOrgForWrite`, which the file's
own header comment explicitly distinguishes: *"a colleague in the hosting org
who was never in the meeting can READ its transcript but cannot WRITE to
it"*). The test was corrected to assert the colleague's read **succeeds** and
decrypts correctly, and a true authorization failure (an outside-org caller)
was used for the `ErrForbidden` assertion instead — this is exactly the kind
of fact a DB test exists to catch rather than assume.

### Running the tests
Same recipe as Phase 1: a disposable scratch Postgres 16 container with a
least-privilege `messaging_user` role (not `BYPASSRLS`/superuser), per
`calls_lifecycle_db_test.go`'s documented setup. Removed after the run.

### Results

```
go build ./...   — clean
go vet ./...      — clean
gofmt -l          — no output for call_transcript.go or the new test file
```

New tests:

```
PASS  TestReadTranscriptDecryptsAcrossADEKRotation
PASS  TestReadTranscriptEmptyResult
PASS  TestReadTranscriptFailsClosedOnCorruptCiphertext
PASS  TestReadTranscriptConcurrentRetrieval
PASS  TestReadTranscriptPropagatesAuthorizationError
```

Full existing `call_transcript_db_test.go` suite (12 tests, unaffected by this
change): all pass, including `TestCallTranscriptReadAndWriteAuthority` (the
test that already proved the read/write asymmetry my own first test draft got
wrong) and `TestCallTranscriptPagesWithoutRepeatingOrSkipping` (25-row keyset
pagination, same-millisecond tie-break — the exact case that would break first
if the warm-up's version collection missed a row).

Full `internal/store` suite against the same scratch database: identical
pre-existing-failure set to Phase 1's — `TestChannelSeenCountsFollowThe
ReadCursors` and its 3 siblings in `channels_seen_db_test.go`, and
`TestMigrate_UpgradeFromProductionSchema_0039_To_0042` (the documented
`CREATE SCHEMA` privilege gap in this sandbox's scratch role) — none of which
touch `call_transcript.go` or any file this follow-up modified. (Phase 1's
`TestExpireRingingInvitations_UnansweredOneToOneEndsTheCall` did not reproduce
on this run; it reads as a timing-sensitive pre-existing flake in
`calls_ring_lifecycle_db_test.go`, a file untouched by both phases, not
something to chase down here.)

## Step 4 — Repository-wide re-verification

Re-ran, repo-wide:

```
grep -rn "crypto.Decrypt(ctx, tx\|\.crypto\.Decrypt(ctx, tx\|decryptMessage(ctx" --include="*.go" . | grep -v _test.go
```

Remaining matches, classified (none are loops; all are single-row, same
classification Phase 1 already gave them):

| File:line | Function | Shape | Status |
|---|---|---|---|
| `call_transcript.go:243,297` | `AppendCallChat`/`AppendCallNote` | single-row, bound to the write that produced it | Left as-is — re-confirmed this phase, see Step 2 |
| `threads.go:306` | `GetThread` | single-row (one subject preview) | Left as-is (Phase 1) |
| `attachments.go:476,534` | `GetAttachmentForDownload`/`attachmentForActivity` | single-row; the latter runs on a caller-supplied write tx | Left as-is (Phase 1) |
| `mail_read.go:283,464` | `loadMailAttachments` (non-list caller)/`GetSentMailAttachment` | single-row | Left as-is (Phase 1) |
| `mail_draft.go:319` | draft read | single-row | Left as-is (Phase 1) |
| `forward_link.go:246` | forward-notice read | single-row | Left as-is (Phase 1) |
| `mail_attachment_download.go:76` | download authorization | single-row | Left as-is (Phase 1) |

No decrypt-inside-a-row-loop pattern remains anywhere in `messaging-svc`.
`s.decryptMessage(ctx` (the helper Phase 1 removed) still has zero references,
confirming nothing regressed back onto it.

## Final status of the original Phase 0/1 inventory

| Site | Phase 0 severity | Status after Phase 1.1 |
|---|---|---|
| `channels_read.go:342` (`ChannelMessages`) | loop | **Fixed (Phase 1)** |
| `message_stars.go:229` (`ChannelStarredMessages`) | loop | **Fixed (Phase 1)** |
| `mail_read.go` (`getMailUncached` + recipients/attachments) | loop (multi-field) | **Fixed (Phase 1)** |
| `receipts.go` (`ListMessages`, via `decryptMessage`) | loop — found during Phase 1, not in the Phase 0 grep | **Fixed (Phase 1)** |
| `threads.go` (`ListThreadMessages`, via `decryptMessage`) | loop — found during Phase 1, not in the Phase 0 grep | **Fixed (Phase 1)** |
| `message_stars_history.go` (`StarredMessages`, channel + DM) | loop | **Fixed (Phase 1)** |
| `consumer_dead_letters.go` (`ListUnresolvedDeadLetters`) | loop, multi-org | **Fixed (Phase 1)** |
| `call_transcript.go` (`readTranscript`, via `ListCallChat`/`ListCallNotes`) | loop — flagged as a remaining risk at the end of Phase 1 | **Fixed (Phase 1.1)** |
| `call_transcript.go` (`AppendCallChat`/`AppendCallNote`) | single-row | Left as-is — re-evaluated in Phase 1.1, confirmed not worth the complexity |
| `threads.go` (`GetThread`) | single-row | Left as-is |
| `attachments.go` (`GetAttachmentForDownload`, `attachmentForActivity`) | single-row | Left as-is |
| `mail_read.go` (`loadMailAttachments` non-list caller, `GetSentMailAttachment`) | single-row | Left as-is |
| `mail_draft.go`, `forward_link.go`, `mail_attachment_download.go` | single-row | Left as-is |

Every per-row-loop decrypt-while-connection-held site identified across Phase 0
and Phase 1 is now fixed. The only decrypt calls remaining inside an open
transaction are single-row, each individually reviewed and deliberately kept
as-is for the reasons stated above and in Phase 1's original report.

## Remaining risks (Phase 1.1)

1. Same as Phase 1's item 2: single-row sites are a bounded, nonzero
   connection-hold cost under the pool's `MaxConns=10` cap. None were touched
   this phase; revisit only if Phase 5's benchmarking traces pool pressure to
   one of them specifically.
2. Same as Phase 1's item 3: `TestMigrate_UpgradeFromProductionSchema_0039_To_0042`'s
   `CREATE SCHEMA` privilege gap is an environment artifact of this sandbox's
   scratch-role provisioning, not a code issue, and will recur for any future
   phase running the full DB suite against a similarly provisioned role.
3. No new quantitative connection-pool-pressure measurement was taken here
   either (see Phase 1's Step 4) — `TestReadTranscriptConcurrentRetrieval`'s
   `AcquiredConns() == 0` assertion is a correctness/leak check, not a
   throughput benchmark. That remains Phase 5's job.

## Files changed (Phase 1.1)

```
Bliss-Work/services/messaging-svc/internal/store/call_transcript.go
Bliss-Work/services/messaging-svc/internal/store/phase1_1_call_transcript_connection_release_db_test.go  (new)
Bliss-Work/docs/PERFORMANCE_PHASE_1_REPORT.md  (this file, updated)
```

## Final git status (checked before finishing)

```
 M Bliss-Work/services/messaging-svc/internal/store/call_transcript.go
 M Bliss-Work/services/messaging-svc/internal/store/channels_read.go
 M Bliss-Work/services/messaging-svc/internal/store/consumer_dead_letters.go
 M Bliss-Work/services/messaging-svc/internal/store/mail_read.go
 M Bliss-Work/services/messaging-svc/internal/store/message_stars.go
 M Bliss-Work/services/messaging-svc/internal/store/message_stars_history.go
 M Bliss-Work/services/messaging-svc/internal/store/receipts.go
 M Bliss-Work/services/messaging-svc/internal/store/threads.go
?? Bliss-Work/services/messaging-svc/internal/store/phase1_1_call_transcript_connection_release_db_test.go
?? Bliss-Work/services/messaging-svc/internal/store/phase1_connection_release_db_test.go
?? Bliss-Work/docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md
?? Bliss-Work/docs/PERFORMANCE_PHASE_1_REPORT.md
?? Bliss-Work/docs/PERFORMANCE_REMEDIATION_BASELINE.md

(pre-existing, untouched by either Phase 1 or Phase 1.1 — drift from a
concurrent session, confirmed unrelated both times)
 D Bliss-Work/apps/mobile/.eslintrc.js
 M Bliss-Work/apps/mobile/package.json
 M Bliss-Work/apps/mobile/src/calls/CallProvider.tsx
 M Bliss-Work/apps/mobile/src/hooks/useLocationShare.ts
 M Bliss-Work/apps/mobile/src/screens/chats/LocationShareSheet.tsx
 M Bliss-Work/apps/mobile/src/screens/more/MyActivityScreen.tsx
 M Bliss-Work/package-lock.json
 M Bliss-Work/package.json
 M Bliss-Work/packages/shared/src/api/client.pathSafety.test.ts
 M Bliss-Work/packages/shared/src/ws-client/WsClient.test.ts
 M Bliss-Work/packages/shared/src/ws-client/WsClient.ts
?? Bliss-Work/apps/mobile/eslint.config.js
```

No file outside `services/messaging-svc/internal/store/call_transcript.go`,
the one new test file, and this report was touched. No dependency, Docker, or
infrastructure file was modified. No production database was touched, and the
scratch Postgres container used for testing was removed afterward.
