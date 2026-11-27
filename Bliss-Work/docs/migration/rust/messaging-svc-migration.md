# messaging-svc migration (inventory entry 7, Go -> Rust)

**Status: PARTIAL, SOURCE ONLY.** Everything under `rust-services/messaging-svc/` was written without a compiler and has never been
compiled, run or tested. Nothing here claims behavioural parity; "intended to match" means intended to match the cited legacy file.
Legacy reference: `services/messaging-svc` (Go, ~390 files, 50 migrations). Decision packet: `OWNER_DECISIONS_REGISTER.md` (section "Merged record: BW2-03 — Messaging 401 investigation and crypto compatibility")
(OPEN). Per the owner instruction, the legacy authentication and cryptography contract is ported EXACTLY (nothing redesigned, weakened or
added) and the pieces that depend on it sit behind named modules (`auth`, `crypto_boundary`).

## 1. Legacy map

### 1.1 Public routes (`internal/api/api.go`; JWT + per-IP then per-user limiter; 1 MiB body cap except upload; envelope `{"error":{code,message,requestId}}`)

| Group | Routes (legacy handler file) | Rust status |
|---|---|---|
| Infra | `GET /healthz`, `GET /readyz`, `GET /metrics` (`api.go`, `api_helpers.go`) | implemented (`app.rs`) |
| DM core | `POST /conversations/messages`, `POST /conversations`, `GET /conversations`, `POST /conversations/{id}/reply`, `/ignore`, `/clear`, `GET /conversations/{id}/messages`, `POST /conversations/{id}/read`, `GET /conversations/{id}/reactions`, `POST /conversations/{id}/messages/delete`, `POST /conversations/self`, `/self/share-task`, `GET /unread-counts` | IMPLEMENTED: send, open, self-chat, reply, ignore, `GET /conversations`, `GET /conversations/{id}/messages`, `/read`, `/clear`, `POST /conversations/{id}/messages/delete` (bulk delete-for-everyone), `GET /conversations/{id}/reactions`, `GET /conversations/{id}/stars`, `GET /unread-counts`. REMAINING: none in this group |
| Blocks | `POST/DELETE /users/{id}/block` | IMPLEMENTED (`store/dm_reads.rs`) |
| Task chat | `POST /tasks/{taskId}/discussion`, `GET /tasks/discussions`, `POST /tasks/{taskId}/discussion/messages`, `POST /conversations/self/share-task` | IMPLEMENTED (`store/threads.rs`) |
| Reactions / stars / hides | `PUT/DELETE /messages/{id}/reactions/{emoji}`, `/star`, `POST /messages/{id}/dismiss|hide`, `DELETE /messages/{id}` (+ `/channel-messages/...` twins incl. pin) | IMPLEMENTED (`store/message_actions.rs`, `store/channel_actions.rs`; dismiss/hide/delete behind the Idempotency middleware). `GET /stars` (cursor-compatible with Go) and `GET /channels/{id}/starred` IMPLEMENTED (`store/star_history.rs`, `store/channel_receipts.rs`) |
| Channels | `POST/GET /channels`, `GET /channels/open`, `/mine`, `PATCH/DELETE /channels/{id}`, `GET/POST /channels/{id}/messages`, `GET/POST /channels/{id}/members`, `/join`, `/leave`, `/clear`, `/read`, `/receipts[/summary]`, `/messages/{messageId}/seen-by`, `/members/roster`, `DELETE/PATCH /members/{userId}`, `POST/DELETE /blocks/{userId}`, `/reactions`, `/stars`, `/starred`, `/messages/delete`, `/channel-messages/{id}/...` | IMPLEMENTED: create, `GET /channels`, `GET /channels/open`, `PATCH|DELETE /channels/{id}`, `GET|POST /channels/{id}/messages`, `GET|POST /channels/{id}/members`, join, leave, `/clear`, `/read`, `GET /channels/{id}/reactions`, `/stars`, channel-message reactions/star/pin/hide/delete. ALSO IMPLEMENTED (third/fourth pass): `/channels/mine`, `/members/roster`, kick, role change, channel blocks (`store/channel_moderation.rs`), `/receipts`, `/receipts/summary`, `/messages/{messageId}/seen-by`, bulk `POST /channels/{id}/messages/delete`, `/starred` (`store/channel_receipts.rs`). REMAINING: none in this group |
| Inbox / threads | `GET /inbox`, `/inbox/peers` (graph-gateway contract), `POST /inbox/items/{kind}/{refId}/ignore|restore|read`, `GET /threads/{id}`, `/threads/{id}/messages`, `POST /threads/{id}/reply|ignore|read` | IMPLEMENTED (`store/threads.rs`, `store/inbox.rs`; ignore/restore/read behind the Idempotency middleware). `POST /inbox/items/MAIL/{refId}/read` answers 501 until the mail read state exists |
| Mail | `GET/POST /mail/drafts`, `PATCH|DELETE /mail/drafts/{id}`, `POST /mail/drafts/{id}/send` (Idempotency-gated), `GET /mail/{id}`, `POST /mail/{id}/read` (gated), `POST /mail/{id}/attachments/{attachmentId}/downloaded` | IMPLEMENTED (`store/mail_ops.rs`, `store/mail.rs`; `origin=mail` thread sends and `POST /inbox/items/MAIL/{id}/read` no longer 501). `DELETE /mail/drafts/{id}/attachments/{attachmentId}` also implemented |
| Forwards | `POST /messages/{id}/forward`, `/forward-link`, `POST /forwards` | IMPLEMENTED (`store/forwards.rs`, `api.rs`; outside the Idempotency group, idempotent on `clientMsgId` / derived ids) |
| Maps | `GET /maps/static`, `/maps/reverse`, `/maps/whereami` | IMPLEMENTED (`maps.rs`; `204` when `MAPS_STATIC_API_KEY` is unset) |
| Calls: reads | `GET /calls`, `/calls/{id}`, `/calls/ringing`, `/calls/history`, `/calls/range`, `/calls/on-call`, `GET /channels/{id}/calls` | IMPLEMENTED (`store/calls.rs`, `api.rs`) |
| Calls: signalling | `POST /channels/{id}/calls`, `POST /calls/direct` (1:1), `POST /calls/{id}/participants|start|share|share/stop|leave|decline|end` | IMPLEMENTED (`store/calls_write.rs`, `calls_api.rs`). `POST /calls/direct` with `peerIds` (ad-hoc conference) answers `501 not_implemented` |
| Calls: SFU | `POST /calls/{id}/token`, `POST /calls/{id}/telemetry`, `POST /livekit/webhook` | IMPLEMENTED (`livekit.rs`, `calls_api.rs`; HS256 room token, Twirp `DeleteRoom`, webhook JWT + body hash; 503 "calling is not configured" without `LIVEKIT_*`) |
| Calls: chat / notes | `POST|GET /calls/{id}/chat`, `/calls/{id}/notes` | IMPLEMENTED (`store/call_transcript.rs`; encrypted under the HOST org) |
| Meetings / series | `POST /meetings`, `GET|DELETE /meeting-series/{id}`, `PATCH /meeting-series/{id}` | IMPLEMENTED (`store/calls_meetings.rs`): one-off meetings, roster resolver, series get/cancel/edit (re-plan, keep/drop/add occurrences, seat reconcile). The ZONE-DEPENDENT branches, written against `recurrence::TimeZoneResolver`, answer `501 not_implemented` until the owner decides the time-zone library (D-T1): creating a recurring meeting, EVERY series edit that reaches the store (Go runs `recurrence.New` on each edit, even title-only), and the top-up. Request validation before the store call (nothing to change, ids, counts) answers normally |
| Invites / join-by-link / conference | `POST /calls/{id}/invites`, `DELETE .../invites/{inviteId}`, `POST /calls/join`, `POST /calls/direct` with `peerIds` | IMPLEMENTED (`store/calls_invites.rs`) |
| Meeting limits (delta 2026-11-25) | `GET /meetings/limits`; cap applied in `POST /channels/{id}/calls`, `POST /meetings`, and `POST /calls/direct` when scheduled or given a `durationMinutes` | IMPLEMENTED (`meeting_limits.rs`; free 60 / paid 180 minutes from auth-svc `GET /internal/v1/orgs/{id}/entitlement`, `400 meeting_duration_exceeds_plan` with `details{maxMinutes,requestedMinutes}`) |
| External mail (delta 2026-11-25) | `GET /mail/unified`, `/mail/ext/*`, `GET /ext-mail/oauth/callback/{provider}` (registered by Go only when `EXTMAIL_ENABLED`) | NOT PORTED, never registered: identical to Go with the feature off; `EXTMAIL_ENABLED=true` fails the boot |
| Recordings | `/calls/{id}/recording[/start|/stop]`, `GET /recordings/{id}` | REFUSED (`RECORDINGS_ENABLED` fails the boot; no route) |
| Attachments / media | `POST /attachments`, `/attachments/{id}/commit`, `/attachments/links`, signed `GET /media/{id}` | IMPLEMENTED (`media.rs`, `media_api.rs`, `store/attachments.rs`; filesystem backend, hand-written multipart reader, HMAC links compatible with Go's). `GET /media/{id}/preview` IMPLEMENTED (`preview.rs`). REMAINING: `GET /recordings/{id}` (calls slice) |
| Search | none in this service | n/a |

### 1.2 Internal routes (`X-Internal-Token` = `MESSAGING_INTERNAL_TOKEN`, constant-time, fail closed; per-IP budget 6000/min; 1 MiB cap)

| Route | Caller | Rust |
|---|---|---|
| `POST /internal/messages/delivered` | ws-gateway (batch ack, cap 256) | implemented (`internal.rs`, `store/delivery.rs`) |
| `POST /internal/messages/hydrate` | ws-gateway replay | implemented |
| `GET /internal/calls/blocked` | ws-gateway call.invite | implemented |
| `GET /internal/channels/{id}/members`, `POST /internal/channels`, `POST /internal/channels/{id}/members` | task-svc | implemented |
| `POST /internal/keys/rotate/{orgId}` | ops | implemented (BW2-03 boundary) |
| `GET /internal/calls/stints` | telemetry-svc | IMPLEMENTED (`store/call_stints.rs`, `internal.rs`; keyset on `(updated_at, id)`, cross-org read under the system scope) |
| `POST /internal/mail/inbound`, `PATCH /internal/mail/{mailId}/external-ref`, `POST .../hide-for-owner`, `POST .../read-for-owner` | email-worker, integrations-svc | IMPLEMENTED (`internal.rs`) |
| `GET /internal/mail/{mailId}/attachments/{id}` (file bytes for email-worker) | email-worker | IMPLEMENTED (`media_api.rs`) |

### 1.3 Kafka

* Producer: outbox -> topic `messaging.events.v1`, key = conversationId / channelId / callId (`internal/kafka/outbox.go`). Events and field order in `src/events.rs` (copied from `internal/events/events.go`).
* Consumer 1: `auth.events`, group `messaging-svc`: `user.created` (user_projection upsert, dedup `consumed_events`), `user.deactivated|reactivated|removed` (`active` flag), `org.deleted` (purge + DEK cache + blob removal). Implemented (`consumer.rs`, `store/purge.rs`).
* Consumer 2: `task.events.v1`, group `messaging-svc-inbox-tasks` (task projector -> `inbox_items` TASK rows, task-assignment mail, dedup `consumed_events_inbox_tasks`, `consumer_dead_letters` quarantine after 8 event failures). IMPLEMENTED (`task_projector.rs`, `store/inbox.rs`, `store/mail.rs`); the `messaging_consumer_lag` gauge is NOT (`cmd/redrive-dead-letters` is ported, below).
* Metrics/ops: `messaging_consumer_*`, `kafka` stuck tracker.

### 1.4 Workers and jobs

| Legacy | Rust |
|---|---|
| outbox poller (LISTEN `outbox_wake` + 500 ms poll, batch 500, quarantine >1 MiB-16 KiB, retry forever) | `outbox_poller.rs` (see differences) |
| `RunCallSweeper` (30 s), `RunRingSweeper` (2 s) | `calls_sweeper.rs` + `store/calls_sweep.rs` (every replica, `FOR UPDATE SKIP LOCKED`, stop at shutdown after the sweep in flight, handles awaited by `main`). The series top-up step is written but runs only when a time-zone resolver is configured |
| `cmd/prune-event-tables` | `src/bin/prune-event-tables.rs` |
| `cmd/gc-attachments` | `src/bin/gc-attachments.rs` (reaps expired uploads, unlinks unreferenced blobs, `GC_DRY_RUN`, `GC_BATCH_SIZE`) |
| `cmd/redrive-dead-letters` | `src/bin/redrive-dead-letters.rs` (dry run by default, `-apply`, `-consumer` must be `task_projector`, `-limit`; re-applies through `task_projector::reapply`, resolves with `redriven`) |
| `cmd/backfill-threads` | `src/bin/backfill-threads.rs` + `store/backfill.rs` (three stages, `LOOKBACK_DAYS`, `BATCH_SIZE`); encryption-aware, see differences |
| backlog / dead-letter / pool gauges | `metrics.rs` |
| `call.ending_soon` sweep step (delta) | `calls_sweeper.rs::warn_ending_soon` + `store/calls_sweep.rs::claim_ending_soon_calls` / `release_ending_warning` (runs after the overdue step, before hostless; claim via `calls.ending_warned_for`, migration 0048) |
| external-mail workers (`extmail.Build(...).Run`, `EXTMAIL_WORKERS`) | none: not started, and the process refuses to start with `EXTMAIL_ENABLED` on |

### 1.5 Tables (migrations 0001-0045)

Core: conversations, conversation_members, messages, message_delivery, message_reactions, message_hides, message_stars, message_forwards, threads, thread_members, inbox_items (64 hash partitions), channels, channel_members, channel_messages, channel_member_history, channel_blocks, task_discussions, attachments, mail_messages/recipients/deliveries, calls, call_participants, call_participant_stints, call_invites, call_screenshares, call_recordings, call_series, call_chat_messages, call_notes. Plumbing: outbox, consumed_events, consumed_events_inbox_tasks, consumer_dead_letters, idempotency_keys, user_projection, org_keys, schema_migrations. Delta 2026-11-25 adds migrations 0046-0048: `ext_mail_*` (external mail; empty and unused here, but listed in the org purge) and `calls.ending_warned_for` (0048). The Rust service reuses the legacy migrations unchanged (`/migrations` + `bliss_db::migrate`, same lock key and ledger as Go).

### 1.6 Rate limits, metrics, middleware

Token-bucket limiter (not slowapi, D-06 does not apply): per-IP 300/min, user reads 600/min, user writes 120/min, internal 6000/min, livekit 3000/min; key by LAST `X-Forwarded-For` entry counted from the right with `TRUSTED_PROXY_HOPS`; 429 + `Retry-After: 60`. Idempotency-Key middleware (Postgres `idempotency_keys`, stale claim 2 min, 64 KiB stored response) on the gated mutators. Metrics: Go `http_requests_total{method,path,status}`, `messaging_outbox_*`, `messaging_consumer_*`, `messaging_delivery_ack_latency_seconds`, `messaging_db_pool_*`, `dek_cache_*`, `messaging_call_*`.

## 2. Event contract (priority 1)

`src/events.rs` holds every event of `events.go` (`MessageCreated`, `ConversationIgnored`, `...Blocked/Unblocked`, `MessageRead`, `MessageDelivered`, `MessageDismissed`, `MessageDeleted`, `MessageReaction`, `MessageForwarded`, `Channel*`, `CallLifecycle`, `Mail*`) with the legacy JSON key names, field ORDER and omit rules (Go `omitempty`: empty string, zero number, false, nil pointer/empty slice omitted; `Members` has no `omitempty`). Rosters: DM events carry `members` = `[low, high]` (ignored/blocked) or a single `recipientId`; channel events carry `members` resolved server-side (cap 20 000). Unit tests pin the key sets.

## 3. Implemented slices (all unexecuted)

1. Contract: events, outbox insert with the 1 MiB-16 KiB cap, internal routes above.
2. Skeleton: config, Go error envelope, Go JSON decode/encode semantics, request id, security headers, CORS, per-IP/user limiter (in-process), body caps, Idempotency middleware, health/ready/metrics, auth shim, crypto boundary, worker lifecycle (outbox poller, auth consumer, shutdown), prune job.
3. Messaging core and projector (second to sixth pass):
   * `task_projector.rs`: all eight `task.*` events, infra-vs-event retry classification, park into `consumer_dead_letters`, assignment mail (`mail_messages`, `mail_recipients`, `mail_deliveries`, two `inbox_items` rows, `mail.delivered` with `members=[sender,assignee]`).
   * `store/dm_reads.rs`: conversation list, message pages (tombstones keep the row, never the body), mark-read (cursor, thread cursors, `message_delivery.read_at`, `message.read` to the peer), block/unblock (`conversation.blocked|unblocked`).
   * `store/channel_reads.rs`: channel list and message pages (tombstones drop `kind`, as Go does).
   * Seventh pass, calls (slices a-d and part of e): `store/calls.rs` (model, DTOs in Go order, the `lapsedSQL`/`effectiveStatusSQL`/ad-hoc SQL fragments, reads, history/range/on-call, transcript cursor), `store/calls_write.rs` (schedule/direct/add/join/claim/leave/decline/end/start/share, `AuthorizeCallAccess`, `EmitCallLifecycle` and the notify helpers), `store/calls_sweep.rs` + `calls_sweeper.rs`, `livekit.rs`, `calls_api.rs`, `store/call_transcript.rs`; new `StoreError::Call(CallFailure)` and `Unprocessable` with the Go `mapErr` answers; `AppState.livekit`; `LIVEKIT_*` config (all-or-none, secret 32+ chars, redacted); call metrics pre-registered like the Go `init`.
   * Seventh pass, second half: `GET /internal/calls/stints`, the `redrive-dead-letters` and `backfill-threads` binaries (Dockerfile ships all five binaries).
   * Seventh pass: forwards (`store/forwards.rs`: `POST /messages/{id}/forward`, `POST /forwards` batch with per-destination transactions and derived UUIDv5 client ids, `POST /messages/{id}/forward-link` WhatsApp deep-link record; `message_forwards` provenance with depth/path/root, depth cap 20, attachment re-scoping through the `U+001F` media envelope with Go-sorted-key re-marshalling, `channel_forward_notice` notices in LOCKED root channels, `message.forwarded` events; `dm.rs`/`channels.rs` appenders now take a pre-allocated id plus `is_forward`/`forwarded_from`/`forward_platform`), Office previews (`preview.rs`: `GET /media/{id}/preview` on the signed link, doc-converter client, singleflight, in-flight semaphore, remembered deterministic failures, `202 {"status":"pending"}`) and the map proxy (`maps.rs`: `GET /maps/static|reverse|whereami`, disk cache under `{MEDIA_ROOT}/maps`, key never logged).
   * Sixth pass: attachments and media (`media.rs` signer / MIME sniffing / filename and Content-Disposition rules / fs blob store / multipart reader, `store/attachments.rs`, `media_api.rs`), the `attachment_opened|downloaded` activity messages in DMs and channels (body authored from the sender's name and the attachment's filename, attachment must live in THIS scope), draft attachment removal, the internal mail attachment route and `gc-attachments`. No `501 not_implemented` answer remains.
   * Fifth pass: `store/mail_ops.rs` (draft create/list/save/discard, send with in-app fan-out and one `mail.outbound` per external envelope address, inbound delivery with duplicate detection, get with Bcc privacy, read state, mirrors for integrations-svc, attachment-download event), mail-origin thread sends (`upsert_thread_inbox_item`), the `/internal/mail/*` routes except the attachment bytes, and the Go mail error mappings (422 / 409).
   * Fourth pass: `store/threads.rs` (thread read/reply/ignore/mark-read, task discussions, share-task), `store/star_history.rs` (base64url cursor compatible with Go), `store/channel_moderation.rs`, `store/channel_receipts.rs` (pulled receipts, seen-by, bulk channel delete, starred), inbox list/peers/actions in `store/inbox.rs`; `dm.rs` now carries `task_id` and a general `reply_impl` (known thread / parent message / most-recent-thread fallback).
   * Third pass: `store/message_actions.rs` (hide, clear, dismiss, delete-for-everyone single and bulk, reactions, stars, unread-counts) and `store/channel_actions.rs` (open channels, rename, delete with fs blob unlink, clear, mark read, hide, delete-for-everyone with moderator rule, pin, reactions); the Idempotency middleware now gates dismiss/hide/delete on both surfaces.
   * First pass: `POST /conversations/messages`, `POST /conversations`, `POST /conversations/self`, `POST /conversations/{id}/reply` (chat origin; text, call_missed, screenshot_attempt kinds), `POST /conversations/{id}/ignore`; `POST /channels`, `POST /channels/{id}/messages`, `GET|POST /channels/{id}/members`, `/join`, `/leave`; org purge. Unported kinds/origins (`attachment_opened|downloaded`, `origin=mail`) answer `501 not_implemented` before any write.

## 3a. Legacy delta 2026-11-25 (snapshot `rust-migration-wc` -> current legacy; `messaging-svc.diff`)

PART A, ported (`cargo test -p messaging-svc`, unit level; no Postgres/Kafka/auth-svc was available):

* Meeting-length governance (`meeting_limits.rs`, `internal/api/meeting_limits.go`): `MeetingLimiter` (60 s cache, failures cached for a quarter of the TTL, cleared past 10 000 orgs), `minutes_for`, `cap_minutes`, `limit_schedule`, `apply_meeting_limit`, `GET /meetings/limits` (`{"maxMinutes","message","paid"}`, Go's sorted-key order), `AuthClient` for auth-svc (3 s timeout, 64 KiB body, `X-Internal-Token`, Go-JSON-compatible decoding of the reply). The Go test tables (`meeting_limits_test.go`) are translated one for one.
* Error envelope `details` (`writeAPIErrorDetails`): `apierror.rs::ApiError::with_details`, key order `code, message, requestId, details`, sorted detail keys.
* `call.ending_soon` (`events.TypeCallEndingSoon`) and `endsAt` on every `CallLifecycle` built from a full call (`EmitCallLifecycle`; `CallForNotify`-based events still omit it, as in Go); sweep step, claim and release as above.
* Config: `MEETING_AUTH_URL` / `MEETING_AUTH_INTERNAL_TOKEN` / `MEETING_PLAN_CACHE_SECONDS` (chain `MEETING_*` -> `EXTMAIL_AUTH_*` -> `AUTH_INTERNAL_TOKEN`, default `http://auth-svc:8001`, TTL 60 s floor 5 s). `main.rs` always builds the limiter.
* Org purge lists the twelve `ext_mail_*` tables, children first, in the Go position.
* gofmt-only hunks (`api.go`, `readcache.go`, `crypto_interop_vectors_test.go`) change nothing.

PART B (external mail, `internal/extmail/**`, `api/extmail*.go`, `store/extmail_*.go`, `0046`/`0047`) is NOT ported and is OFF in production. The Rust service reproduces the disabled behaviour: no `/mail/ext/*`, `/mail/unified`, `/ext-mail/oauth/callback/*` route and no worker exists (`GET /mail/unified` is therefore read by `GET /mail/{id}` as a mail id, exactly as Go does with the feature off; the other paths are the plain chi-style 404). `load_ext_mail` / `validate_ext_mail` reproduce `loadExtMail` / `validateExtMail` (same defaults, floors, messages, order inside `Load`), and a valid `EXTMAIL_ENABLED` (any of `1/true/yes/on`) then fails `Config::from_env` with `EXTMAIL_ENABLED is not implemented by the Rust messaging-svc ...`. The `user.deactivated|removed|reactivated` projection that the external-mail claim reads is already ported (it is the `user_projection.active` flag); nothing outside `internal/extmail` and `extmail*.go` changes the behaviour of a previously ported route while the feature is off (`store.InboxCursorFor`, the unified listing's helper, is unused without it).

## 4. Differences from legacy (deliberate or forced)

* Meeting limits: the Go code rewrites `schedule.EndsAt`; the Rust schedule carries `minutes` and PostgreSQL derives the end from the start (or from `now()` for "meet now"), so the cap rewrites `minutes`. A repeating meeting's series duration is that capped value (Go derives it from `EndsAt - start`).
* `EXTMAIL_ENABLED=true` is refused at boot (Rust-only), like `MEDIA_BACKEND=s3`.

* Outbox: row-level broker rejection (`row_rejections`, `next_attempt_at`) cannot be attributed because `bliss_kafka::Producer::publish` reports only batch success; the poller falls back to whole-batch failure accounting. Retry-forever and the 1 MiB-16 KiB quarantine are kept (the shared worker's 600-attempt quarantine is NOT used because the legacy messaging poller never quarantines on attempts, migration 0040).
* Shared rate-limit buckets in Redis (Lua token bucket) need a `bliss-redis` EVAL helper: the limiter is per pod until then (legacy degrades to the same when Redis is down).
* DB statement timeout 30 s (crate default); Go had none.
* `MEDIA_BACKEND=s3` and `RECORDINGS_ENABLED` are refused at boot (no S3 client crate / egress port), instead of half working.
* Task projector timestamps: `occurredAt` is validated syntactically (no date-time crate, D-C1) and cast by PostgreSQL; an unparsable one falls back to now like Go, but a calendar-impossible date that passes the syntax check is a handler failure where Go would fall back.
* Uploads are buffered in memory (Go streams to a temp file): up to `MEDIA_MAX_BYTES` + 64 KiB per concurrent upload. The stored MIME type comes from a reduced port of `http.DetectContentType` (inline-servable families plus common archives); types only Go's full table knows are stored as `application/octet-stream` (they are served as octet-stream either way). `Last-Modified` / `If-Modified-Since` are not emitted (ETag and single `Range` are).
* `GET /mail/{id}` is not cached in Redis (Go caches non-draft reads per reader for 10 min, key `mc:mail:{org}:{mail}:{reader}`); an uncached read is always correct.
* `mail.outbound` serialises empty `to`/`cc` as `null` like Go nil slices.
* A bad `GET /inbox` cursor is a 500 (Go does not map it to a 400) and `POST /channels/{id}/blocks/{userId}` truncates the reason to 280 bytes on a character boundary (Go slices bytes and can split a rune).
* Channel delete unlinks fs blobs after commit through `store::purge::remove_blob` (blob key validated: org UUID + 64 hex sha; derived `vN.pdf|json` variants removed). `GET /channels/open` reads the primary (Go may use the replica).
* Message/conversation/channel list reads decrypt inside the read transaction (Go releases the connection first).
* No panic recoverer (the Go `recoverer` answered 500 in the envelope; the workspace denies `panic`).
* UUIDs are normalised to canonical lowercase text in events/DB (Go echoed the client's spelling for ids it accepted in another form).
* Hydrate decrypts inside its transaction (Go decrypts after releasing the connection).
* `MESSAGING_DATABASE_REPLICA_URL` is accepted and ignored (the ported routes read the primary only).
* Unknown path answers `404 page not found` and a wrong method an empty `405`, plain, exactly as chi does (not JSON).
* Logs use the Go slog dialect via `bliss-observability`; no OpenTelemetry tracing.
* First-key DEK creation: Go commits it on a separate connection with advisory key `hashtextextended`; `PgDekStore` creates it in the caller's tx with `hashtext`. Safe for a Rust-only fleet; a mixed Go+Rust fleet does not serialise first-key creation (see blockers).

* Forwards: ids are parsed to `Uuid` but the caller's own spelling is kept for the derived batch client id, de-duplication and echoed `targetId`/`channelId`; the notice-channel exclusion compares parsed UUIDs. The re-scoped envelope is re-marshalled with sorted keys and HTML escaping like Go `json.Marshal(map[string]any)`, but numbers keep their JSON spelling (Go round-trips through `float64`, so `5.0` becomes `5` and integers above 2^53 lose precision there).
* Previews: the source blob and the artifact are buffered in memory (`reqwest` is locked without its `stream` feature; Go streams both ways), bounded by `PREVIEW_MAX_INPUT_BYTES` / `PREVIEW_MAX_OUTPUT_BYTES`; the per-user preview budget is the per-pod limiter; the conversion keeps running when every waiter disconnects (as Go's `context.Background()`).
* `backfill-threads`: the Go tool predates column encryption (migration 0006): it scans the plaintext `messages.body` / `threads.subject_preview` (a NULL there fails the stage in Go) and writes plaintext `threads.subject_preview` / `inbox_items.preview`. The Rust binary decrypts `body_enc` / `subject_preview_enc` (plaintext only as a fallback for a legacy row) and always writes `*_enc`, so it never creates plaintext previews; it also seeds `thread_members` for the thread that actually holds the root when the thread already existed (Go inserts them against a fresh id that the `ON CONFLICT DO NOTHING` insert may not have created). It reads `MESSAGING_DATABASE_URL` through the service config, not Go's `DATABASE_URL`. OWNER QUESTION: whether this one-shot tool is still needed at all (every deployed conversation has had threads since the thread rollout); if not, retire it instead of running it.
* `redrive-dead-letters`: the payload is decrypted inside the listing transaction (Go warms DEK versions, then decrypts after releasing the connection); the flag parser reproduces Go `flag` spellings for the three flags only.
* `GET /internal/calls/stints`: an `afterUpdatedAt` with a non-UTC offset is echoed back normalised to UTC when no row follows (Go echoes the parsed value in its own offset); a calendar-impossible date that passes the syntax check is a 500 here (Go: 400).
* Maps: `singleflight` leader runs in its own task (Go: in the first caller's context); `lat`/`lng` use Rust `f64::from_str` (Go `ParseFloat` also takes hex floats); cache hits are served without `Last-Modified`.

* Calls (see `store/calls.rs` module doc): Go widens ONE transaction to `app.bypass_rls` inside `rostersTx`, `endCallTx` and `clearLobbyTx` (participants of other organizations). `bliss_db::Tx` has no mid-transaction widening, so those statements run in a SECOND system-scope transaction: rosters are read after the caller-scoped read (two snapshots, only for ids the caller already saw), and `EndCall`/`LeaveCall`/`DeclineCall`/`StartCall` commit the caller-scoped part first and end the call / clear the lobby in a separate transaction. A crash between the two leaves a LIVE call that the hostless/abandoned sweepers end; DTOs returned from writes are read after commit. Shared-crate request 7 asks for a scoped widening so this can be one transaction again.
* Calls: `parseSchedule` is evaluated with PostgreSQL (`schedule_is_current`, `make_interval`) instead of Go `time`; the `call.*` events and `call_*` metrics keep Go names and labels; `StuckTracker` is not used for the sweepers (it measures Kafka consumer batches; the Go sweepers have no equivalent). `startRecordingAndReflect`/`stopRecording` are no-ops (recordings refused). `POST /livekit/webhook` without LiveKit configured answers 401 like Go's unconfigured recorder.
* Recurrence: the Go engine is NOT UTC-only (an occurrence is the anchor's wall-clock hour:minute on the matching local date of an IANA zone), unlike task-svc's schedule maths, so it cannot reuse `calendar.rs` as is. `recurrence.rs` ports the engine (validation messages, `After`, `Allows`, `planOccurrences`) against a `TimeZoneResolver` trait (`is_known_zone`, `to_local`, `to_utc` with `fold = 0`, the same contract as task-svc's); only `UnconfiguredResolver` exists, so recurring `POST /meetings` answers 501 and `top_up_due_series` is skipped. Unit tests use a fixed-offset resolver defined in the test module only. BLOCKED BY: owner decision D-T1 (time-zone library) / D-C1 (date-time crate); one `impl` plus `Store::with_time_zones(..)` in `main.rs` enables it. Whether Go's `time.Date` resolves an ambiguous (fall-back) wall time to its first occurrence like `fold = 0` must be confirmed by a differential run.
* Meetings: `CancelSeries`, `UpdateSeries` and the top-up run under the system scope with explicit `org_id`/`created_by` checks instead of RLS (same widening problem as above); invite tokens use two v4 UUIDs for 32 random bytes (no `rand` dependency); `ScheduleMeeting` reads its DTO after commit.
* Call chat/notes: timestamps use `to_timestamp(ms / 1000.0)` (microsecond precision) where Go uses `time.UnixMilli`.

## 5. Owner-decision blockers (BW2-03, OPEN)

* **Authentication (decision form item 4, hold the auth part):** `auth.rs` reproduces the Go verifier contract (case-sensitive `Bearer `, 401 `{"error":"missing bearer token"|"invalid token"}` via `http.Error`, guard errors with the authzver status and text, `go-http` metric label, `ProbeAfterWindow` policy, the temporary `authdiag` log lines, no token logging) on top of `bliss-auth`. Not changed: refresh rotation, reuse detection, token TTL. Blocked until a 401 is classified (or risk accepted): promoting this to production auth. Known unproven equivalences between `bliss-auth` (PyJWT semantics) and Go `jwx`: `kid`-less tokens, algorithm set, `exp:0`, `iat`/`sub` handling; the shim maps every verification failure to `invalid token` like Go.
* **Crypto (items 1-3 unblock porting):** `crypto_boundary.rs` uses `bliss-crypto` unchanged (envelope `0x01|ver|nonce|ct`, AAD = org id, per-org DEK, Vault Transit). Acceptance still needs the Go<->Rust<->Python corpus and the `org_keys` concurrency checks listed in BW2-03; none run.

## 6. Remaining, in priority order

0. Compile the crate, add the workspace member, run the unit tests, then PostgreSQL tests for delivered/hydrate/send/channels (none written).
1. (done in the second pass: task projector) Remaining projector items: lag gauge, redrive CLI.
2. (done) DM, thread, task-chat and star-history routes.
3. (done) Channel moderation, receipts, mine, starred, bulk delete.
4. (done, except attachment bytes and draft attachment removal, which follow the attachments slice.)
5. (done: attachments, signed links, MIME rules, fs blob store, Office previews, maps.) Still missing: call recordings download (`GET /recordings/{id}`, with the calls slice). `MEDIA_BACKEND=s3` stays refused at boot (no S3 client).
6. (done) Forwards.
7. Calls. LANDED: model + reads, signalling writes, both sweepers, LiveKit token + webhook, chat and notes, invites + join-by-link, ad-hoc conference, one-off meetings, roster resolver, series get/cancel, the recurrence engine behind `TimeZoneResolver`. REMAINING:
   a. A real `TimeZoneResolver` (owner decision D-T1/D-C1): enables recurring `POST /meetings` and the series top-up step.
   b. Recordings (`/calls/{id}/recording*`, `GET /recordings/{id}`, Egress): refused at boot.
8. Fleet-wide limiter (`bliss-redis` EVAL), tracing, `messaging_consumer_lag`. (CLIs: all four ported.)

## 7. Uncompiled files

All of `rust-services/messaging-svc/`: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `deploy/docker-compose.rust.yml`, `REQUESTS.md`,
`src/{lib,main,config,gojson,apierror,reqctx,slog,http,events,outbox,outbox_poller,metrics,crypto_boundary,auth,middleware,app,api,internal,consumer,task_projector}.rs`,
`src/{media,media_api,preview,maps,livekit,calls_api,calls_sweeper,recurrence}.rs`, `src/bin/{gc-attachments,redrive-dead-letters,backfill-threads}.rs`, `src/store/{forwards,call_stints,calls,calls_write,calls_sweep,call_transcript,calls_invites,calls_meetings,backfill,attachments,mod,users,delivery,dm,dm_reads,message_actions,threads,star_history,channels,channel_reads,channel_actions,channel_moderation,channel_receipts,inbox,mail,mail_ops,keys,purge}.rs`, `src/bin/prune-event-tables.rs`, `tests/contract.rs` (unit tests live inline in each module).
No PostgreSQL-backed (`#[ignore]`) tests were written; the legacy-vs-Rust differential, the Go<->Rust<->Python crypto corpus and the BW2-03 captured-401 work are all still to do. The workspace member `messaging-svc` is not yet in `rust-services/Cargo.toml` (see `REQUESTS.md`).
