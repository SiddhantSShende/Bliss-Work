# Redis usage inventory (spec input for the Rust `bliss-redis` crate)

Read-only research, derived from source under `services/` and `docker-compose*.yml`. No `.env*`, `keys/`, network or docker access. Citations are `path:line` (paths relative to the repo root `Bliss-Work/`). "not found" means a grep of `services/` found nothing. Statements about slowapi/`limits`/redis-py/go-redis internals are library knowledge (no vendored copy exists locally) and are marked **[lib]**.

## 1. Which services use Redis at all

| Service | Uses Redis? | How |
|---|---|---|
| auth-svc | YES (writer + reader) | authz publisher (`authz_publish.py`), authz guard, slowapi store, sensitive-route limiter, captcha store |
| task-svc | YES | authz guard (`task-svc/app/auth.py:48`), slowapi store (`rate_limit.py:42`), `suspended_orgs()` sweeps (`deadlines.py:221`, `schedule_worker.py:252`) |
| sticky-svc | YES | authz guard (`auth.py:48`) + slowapi store (`rate_limit.py:38-39`). Nothing else |
| telemetry-svc | YES | authz guard (`auth.py:60`), slowapi store (`rate_limit.py:42`). `sessions.py` mentions Redis only in a comment |
| integrations-svc | YES | authz guard (`auth.py:50`), slowapi store (`rate_limit.py:42`) |
| billing-svc | YES (guard only) | `guard_from_env("billing-svc")` `app/auth.py:38`; no limiter (`redis==5.2.1` pinned, `requirements.txt:59`) |
| email-worker | YES | presence read (`app/presence.py`), no authz guard |
| messaging-svc (Go) | YES | authz guard via jwtauth, read cache `mc:*`, token-bucket limiter `rl:*`, `orgSuspended` for signed links |
| notification-svc (Go) | YES (guard only) | jwtauth -> authzver; `AllowAdminsWhenOrgSuspended()` (`cmd/server/main.go:74`) |
| ws-gateway / delivery-svc / outbox-redrive (Go) | YES (heaviest) | presence, replay outbox, node registry, authz guard + pub/sub subscriber |
| sticky-relay, graph-gw, region-bridge, doc-converter | NO | sticky-relay explicitly "no Redis client" (`sticky-relay/internal/emit/producer.go:4-7`); other three: no match |

Redis servers in compose: single `redis:7.4-alpine`, `--requirepass`, `--appendonly yes`, `--maxmemory 2gb --maxmemory-policy noeviction`, TLS flags commented out (`docker-compose.prod.yml:606-700`). Dev: `redis-server --appendonly yes`, no auth (`docker-compose.yml:44-47`). noeviction means a full outbox also fails presence/node/rate-limit writes (`docker-compose.prod.yml:631-682`). The actual `REDIS_URL` values come from `env_file` (not read); the compose comment says `rediss://:${REDIS_PASSWORD}@redis:6379/0` (`:611`) but TLS is not enabled on the bundled server, so the real scheme is **not found**.

## 2. Key and channel inventory

Types: S=string, Z=zset, H=hash. "Writer" is who creates it.

| Key / channel | Type | Value | TTL | Writer -> readers | Source |
|---|---|---|---|---|---|
| `authz:v:{userId}` | S | decimal ASCII int (latest `users.authz_version`) | 7200 s, refreshed on every reconcile | auth-svc -> all guards | `authz_publish.py:41,110`, `authz_version.py:58` |
| `authz:ready` | S | `str(int(db_epoch_now))`; readers test only presence | 90 s, set every ~20 s after a full pass | auth-svc -> all guards | `authz_publish.py:46,166`, `authz_version.py:61` |
| `orgsusp:{orgId}` | S | `"1"` | 600 s, refreshed every reconcile; DEL on restore | auth-svc -> all guards, task-svc sweeps, messaging signed links | `authz_publish.py:44,134`, `authz_version.py:59` |
| channel `authz:changed` | pubsub | `"{userId}:{version}"` | n/a | auth-svc -> ws-gateway | `authz_publish.py:115`, `authzver.go:43,281-291` |
| channel `orgsusp:changed` | pubsub | `"{orgId}:1"` suspended / `"{orgId}:0"` restored | n/a | auth-svc -> ws-gateway | `authz_publish.py:143-145`, `authzver.go:48,321-333` |
| `authrl:{METHOD}:{path}:{ip}` | S (int) | INCR counter | window s (60; 300 for `/auth/invites/batch`) set on first INCR | auth-svc | `auth-svc/app/rate_limit.py:224-232` |
| `captcha:{captchaId}` | H | `h`=32-byte SHA-256 raw bytes, `a`=attempt int | `CAPTCHA_TTL_SECONDS` default 300 | auth-svc | `captcha_service.py:85-87`, `config.py:176` |
| slowapi/limits buckets (key text **not found** in repo) | S counters | managed by `limits` | per window | auth-, task-, sticky-, telemetry-, integrations-svc | see section 6 |
| `presence:u:{userId}` (cluster: `presence:u:{<userId>}`) | Z | member `"{nodeId}:{connId}"`, score = epoch ms of last heartbeat (float) | 600 s; refreshed on first heartbeat and every 4th | ws-gateway -> ws-gateway, delivery-svc, email-worker | `presence.go:72,85-86,139-153` |
| `presence:o:{orgId}` (cluster: tagged) | Z | member `userId`, score epoch ms | 600 s | ws-gateway | `presence.go:73,174-176` |
| `outbox:user:{userId}` (cluster: tagged) | Z | member = raw event bytes (JSON, or 33-byte compact ref `0x01`+eventId(16)+messageId(16)), score = `occurredAt` epoch ms | 86400 s refreshed on every append; trimmed to newest 100 | ws-gateway, delivery-svc, outbox-redrive | `outbox.go:22,56,58,75-84`, `contract/compact.go:11-18,44-60` |
| `node:{nodeId}` (cluster: tagged) | S | base URL of the gateway pod | 30 s, re-SET every 10 s | ws-gateway (only if `WS_ADVERTISE_ADDR` set) -> delivery-svc, peers | `noderegistry.go:36,41,59,69`, `ws-gateway/cmd/ws-gateway/main.go:132` |
| `mc:up:{orgId}:{userId}` | S | JSON `{"u":username,"d":displayName}` | 600 s (`UserTTL`) | messaging-svc | `readcache.go:122,237`, `channels.go:938-941,979` |
| `mc:mail:{orgId}:{mailId}:{readerUserId}` | S | JSON `MailDTO` (never DRAFT) | 300 s (`MailTTL`) | messaging-svc | `readcache.go:257,264`, `mail_read.go:27-36`, `mail.go:109-127` |
| `rl:{key}` where key = `ip:{ip}`, `{name}:{ip}`, `user:{uid}:r`, `user:{uid}:w`, `preview:{uid}` | H | fields `n` (tokens, float), `ts` (Redis TIME seconds float) | 300 s | messaging-svc | `ratelimit_shared.go:45,184`, `ratelimit_http.go:14,37,59-65`, `media_preview.go:111` |

Legacy/abandoned: `presence:user:`/`presence:org:` (SET type) are intentionally dead (`store.go:156-164`); `rtc:user:*` PSUBSCRIBE and the `presence:events` channel no longer exist (`noderegistry.go:238-252`, `presence/presence.go:228-234`). No `PUBLISH`/`SUBSCRIBE` calls exist outside `authz_publish.py` (publish) and `authzver.go` (subscribe) (grep).

Key id formats: `userId`, `orgId`, `sub` are canonical lower-case hyphenated UUID strings as stored by Postgres (`str(r.id)` `authz_publish.py:102`); guard keys are built from the verified JWT `sub`/`org_id` strings verbatim (`authz_version.py:185`, `authzver.go:176`). `captchaId` = `uuid6.uuid7()` string (`auth-svc/app/service.py:53-54`). ws-gateway presence uses the PER-MEMBERSHIP user id (`m.UserID`) per org (`conn.go:208-212`, `writeloop.go:148`).

## 3. Atomic operations

Not found anywhere in `services/`: `WATCH`, `SET NX` / `SETNX`, distributed locks, `EVALSHA` by hand (redis-py `register_script` and go-redis `Script.Run` do SHA caching), `Redis Streams`, `BLPOP`/queues. All Redis writes are idempotent or best-effort.

**3.1 `_SET_IF_NEWER` (auth-svc, `authz_publish.py:51-63`)** - monotonic version write, run via `register_script`; `KEYS`=`authz:v:{u}`..., `ARGV[1]`=ttl, `ARGV[i+1]`=version:
```lua
local ttl = tonumber(ARGV[1])
for i = 1, #KEYS do
  local cur = redis.call('GET', KEYS[i])
  local v = tonumber(ARGV[i + 1])
  if (not cur) or tonumber(cur) < v then
    redis.call('SET', KEYS[i], ARGV[i + 1], 'EX', ttl)
  else
    redis.call('EXPIRE', KEYS[i], ttl)
  end
end
return #KEYS
```
Multi-key (cluster-unsafe by design; single node only). Called with all changed users at once (`authz_publish.py:109-112`).

**3.2 Captcha validate-and-consume (auth-svc, `captcha_service.py:145-168`)**, `EVAL` with 1 key `captcha:{id}`, `ARGV[1]`=submitted SHA-256 (raw bytes), `ARGV[2]`=max attempts:
```lua
local key = KEYS[1]
local stored = redis.call('HGET', key, 'h')
if not stored then return 0 end
local attempts = tonumber(redis.call('HGET', key, 'a') or '0')
if attempts >= tonumber(ARGV[2]) then
    redis.call('DEL', key)
    return 0
end
local equal = (#stored == #ARGV[1])
local diff = 0
for i = 1, 32 do
    local a = string.byte(stored, i) or 0
    local b = string.byte(ARGV[1], i) or 0
    if a ~= b then diff = 1 end
end
if equal and diff == 0 then
    redis.call('DEL', key)
    return 1
end
attempts = redis.call('HINCRBY', key, 'a', 1)
if attempts >= tonumber(ARGV[2]) then redis.call('DEL', key) end
return 0
```
Constant-time-style 32-byte compare; result `1` = success, anything else/exception = fail. Hash field `h` stores raw binary (`hset(mapping={"h": bytes, "a": 0})` `captcha_service.py:86`); client is NOT `decode_responses` so replies are `bytes` (`:100`).

**3.3 `removeOrgPresenceIfEmptyScript` (ws-gateway, `store/presence.go:201-207`)**, `KEYS[1]`=`presence:u:{user}`, `KEYS[2]`=`presence:o:{org}`, `ARGV[1]`=stale cutoff (float string `%f`), `ARGV[2]`=userId:
```lua
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', '(' .. ARGV[1])
if redis.call('ZCARD', KEYS[1]) > 0 then
  return 0
end
return redis.call('ZREM', KEYS[2], ARGV[2])
```
Cluster mode replaces it with a non-atomic reap/ZCARD/ZREM/re-check sequence (`presence.go:235-267`) because the two keys are in different slots.

**3.4 `tokenBucket` (messaging-svc, `ratelimit_shared.go:61-93`)**, 1 key `rl:{key}`, ARGV=`rate/sec (perMin/60.0)`, `burst (perMin)`, `ttl 300`; returns 1 allowed / 0 denied (comments removed here):
```lua
local key   = KEYS[1]
local rate  = tonumber(ARGV[1])
local burst = tonumber(ARGV[2])
local ttl   = tonumber(ARGV[3])
local t   = redis.call('TIME')
local now = tonumber(t[1]) + tonumber(t[2]) / 1000000
local state  = redis.call('HMGET', key, 'n', 'ts')
local tokens = tonumber(state[1])
local ts     = tonumber(state[2])
if tokens == nil or ts == nil then tokens = burst; ts = now end
local elapsed = now - ts
if elapsed < 0 then elapsed = 0 end
tokens = math.min(burst, tokens + elapsed * rate)
local allowed = 0
if tokens >= 1 then tokens = tokens - 1; allowed = 1 end
redis.call('HSET', key, 'n', tokens, 'ts', now)
redis.call('EXPIRE', key, ttl)
return allowed
```
Uses `redis.call('TIME')` (non-deterministic script; needs Redis >= 5 / effects replication - Redis 7.4 in prod).

**3.5 MULTI/EXEC (go-redis `TxPipeline`)** - ws-gateway only:
- `AddPresence`: `ZADD presence:u:{u} <nowMs> "{node}:{conn}"` + `EXPIRE 600s` (`presence.go:84-87`).
- `AddOrgPresence`: `ZREMRANGEBYSCORE presence:o:{o} -inf (<cutoff>` + `ZADD presence:o:{o} <nowMs> <user>` + `EXPIRE 600s`; `becameOnline = ZADD added>0` (`presence.go:173-183`). Cutoff formatted `"(%f"`.
- `OnlineUserIDs`: `ZREMRANGEBYSCORE ... -inf (<cutoff>` then `ZRANGEBYSCORE <cutoff> +inf` (`presence.go:279-286`).
- `AppendOutbox` (single user): `ZADD` + `ZREMRANGEBYRANK key 0 -101` + `EXPIRE 86400s` (`outbox.go:78-82`).
Non-transactional pipelines: `TouchPresence` (2 ZADD, plus 2 EXPIRE when `beat%4==1`, `presence.go:111-123,151-153`), `AppendOutboxMulti` (3 cmds/user, same as above, `outbox.go:103-115`), `NodesForUsers` (`ZRANGEBYSCORE presence:u:{u} <cutoff> +inf` per user, `noderegistry.go:100-108`), `OnlineAmong` (same with `LIMIT 0 1`, `presence.go:318-328`), `fetchNodeAddrs` (pipelined GET, not MGET, `noderegistry.go:216-220`), auth-svc `publish`/`sync_org_suspensions` (`pipeline(transaction=False)`, `authz_publish.py:113,132,140`).

**3.6 INCR+EXPIRE (auth-svc `SensitiveRateLimitMiddleware`, `rate_limit.py:224-236`)** - NOT atomic: `INCR k`; if result==1 `EXPIRE k window`; else `TTL k`, and if `ttl<0` `EXPIRE k window`. Allowed iff `count <= limit`. A crash between INCR and EXPIRE leaves a TTL-less key until the next request re-arms it (handled by the `ttl<0` branch).

**3.7 Other single commands**: `MGET` (guard), `EXISTS` (Go `OrgSuspended`), `GET orgsusp:{o}` (Py `org_suspended`), `SCAN MATCH orgsusp:* COUNT 500` (`authz_version.py:226`, `authz_publish.py:137`), `SET orgsusp:{o} 1 EX 600` pipelined (`authz_publish.py:134`), `SET authz:ready ... EX 90` (`:166`), `DEL orgsusp:{o}` (`:142`), `SET node:{id} addr EX 30` / `DEL` (`noderegistry.go:69,79`), `ZREM presence:u:{u} node:conn` (`presence.go:158`), `ZSCORE presence:o:{o} user` (`:360`), `ZRANGE outbox -100 -1`, `ZREVRANGEBYSCORE outbox <cursor> +inf LIMIT 0 100`, `ZRANGE outbox 0 0 WITHSCORES` (`outbox.go:233-248`), `ZCOUNT presence:u:{u} <cutoff> +inf` (email-worker `presence.py:49`), captcha `HSET`/`EXPIRE`/`HGETALL`/`HINCRBY`/`DEL` (`captcha_service.py:86-87,97,117,134`), messaging `GET`/`SET ... EX`/`DEL`.

## 4. Pub/Sub and invalidation flows

- `authz:changed`: PUBLISH only in `AuthzPublisher.publish` after the Lua write, one `PUBLISH` per changed user in a non-transactional pipeline (`authz_publish.py:113-116`). Subscribers: ws-gateway `verifier.Guard().Watch` -> `h.CloseUserBelow(userID, version)` (`ws-gateway/cmd/ws-gateway/main.go:237-243`). Payload parse = split at LAST `:`; version must parse as int >= 1 (`authzver.go:281-291`). Subscribe is a latency optimisation: the ping tick re-runs `CheckAuthz` (`writeloop.go:95`), so a missed message costs one tick. go-redis re-subscribes on reconnect (`authzver.go:244-246`).
- `orgsusp:changed`: PUBLISH `"{orgId}:1"` for newly suspended orgs and `"{orgId}:0"` for cleared flags (`authz_publish.py:141-146`). ws-gateway `WatchOrgs` acts only on suspended=true (`CloseOrg`) (`main.go:250-257`). Payload must be `"<id>:0|1"` with exactly one trailing digit (`authzver.go:321-333`).
- Python services never subscribe (grep: no `pubsub`/`subscribe` in `*.py` except Kafka consumers).
- Read-cache invalidation (messaging-svc): `DEL mc:up:{org}:{user}` AFTER the Postgres commit when the auth-svc user event is consumed (`store/outbox_projection.go:42`); `DEL mc:mail:...` after `MarkMailRead` commit (`mail_read.go:345`). The TTLs (600 s / 300 s) are the backstop for a lost DEL (`readcache.go:113-122,259-264,312-323`).
- authz publication is also write-through: `AuthzPublishMiddleware` publishes before any successful non-GET/HEAD/OPTIONS response leaves auth-svc, else responds 503 `AUTHZ_PROPAGATION_PENDING` with `Retry-After: 5` (`authz_publish.py:199-225`). Reconcile loop every 20 s republishes users with `authz_changed_at` in the last 900 s, then `sync_org_suspensions`, then refreshes the sentinel (`:160-168`, `:47-49`, `:170-180`). Billing paths `/v1/integrations/aeiv/`, `/auth/billing/` also trigger an immediate `sync_org_suspensions` (`:71,208-209`).

## 5. Presence semantics (ws-gateway; read by email-worker)

- Two zsets scored by last-heartbeat epoch ms. Stale cutoff `presenceStaleAfter = 120 s`, heartbeat `PresenceHeartbeatInterval = 45 s`, key TTL 600 s, TTL re-armed on beats 1,5,9... (`beat%4==1`) (`presence.go:54,64,69,139,151-153`). Reads reap before answering (`ZREMRANGEBYSCORE -inf (cutoff`).
- Connect: for each membership `ZADD presence:u:{m.UserID} now "{nodeId}:{connId}"`, `AddOrgPresence`; `presence.online` is announced only when `ZADD` added a new org member (`conn.go:207-224`, `presence.go:170-184`). Failures are logged and tolerated (8 s timeout, `conn.go:226-228`).
- Heartbeat: `TouchPresence` for every membership every 45 s; failure only logged (`writeloop.go:128-152`).
- Disconnect: `ZREM presence:u:{u} "{node}:{conn}"` then, after `WS_PRESENCE_OFFLINE_GRACE_MS` (default 5000, `config.go:240`), `RemoveOrgPresenceIfLast` (script 3.3) decides `presence.offline` (`conn.go:175-179`, `shutdown.go:14-34`). No startup sweep and no global delete (`main.go:73-85`).
- Online queries: `/presence` -> `OnlineUserIDs` (org zset), `POST /presence/query` -> `OnlineAmong` (<= 500 ids, per-user zsets, `ZRANGEBYSCORE ... LIMIT 0 1`) (`presence_http.go:22-40,59-100`). RTC peer check -> `IsOnlineInOrg` = `ZSCORE presence:o:{org} user >= cutoff` (`presence.go:358-367`), cached in-process by the dispatcher (`signal/dispatcher.go:145-165`).
- email-worker online test: `ZCOUNT presence:u:{recipient} (now_ms - 70000) +inf > 0`; ANY exception returns online=True (skip email, fail-open) (`presence.py:33,42-57`). It uses a 70 s window while ws-gateway uses 120 s (see hazards). The key it reads has NO hash tag, so it only works against a non-cluster keyspace.
- Fan-out routing: `NodesForUsers` reads `presence:u:{u}` members (`nodeId` = text before first `:`), `NodeAddrs` resolves `node:{id}` with a 10 s in-process cache (`nodeAddrCacheTTL = nodeTTL/3`), misses not cached (`noderegistry.go:44-55,93-146,173-202`).
- Replay outbox: `Replay(lastSeenSeq<=0)` = `ZRANGE -100 -1`; else `ZREVRANGEBYSCORE min=<seq> (INCLUSIVE) max=+inf LIMIT 0 100`, reversed to oldest-first, `truncated = oldest_score > lastSeenSeq` (`outbox.go:227-263`). Score = `contract.EpochMs(occurredAt)` (RFC3339Nano -> UTC ms; missing/invalid -> now) (`contract/score.go:13-22`). Member = `DeliveryPayload(raw)` (drops top-level `members` key; re-marshalled via `map[string]json.RawMessage`, i.e. keys sorted, only if `members` present, `payload.go:51-76`) or the compact ref for `message.created` with parseable UUIDs (`compact.go:36-60`).

## 6. Rate limiting and captcha

- **Python slowapi (auth/task/sticky/telemetry/integrations)**: `Limiter(key_func=rate_limit_key, default_limits=[...], headers_enabled=True, storage_uri=SLOWAPI_STORAGE_URI or REDIS_URL or "memory://", swallow_errors=True)`. Default limits: auth `120/minute` (`auth-svc/app/rate_limit.py:56`), task/telemetry/integrations/sticky `600/minute`. Per-route `@limiter.limit`: task-svc `60/minute` x2 and `15/minute`; telemetry-svc `10/minute`, `60/minute` (greps above). Identity key = `user:{principal.user_id}` if the verified principal is set, else `ip:{client_ip}` where client_ip is the `trusted_proxy_hops`-th entry from the RIGHT of `X-Forwarded-For`, else the peer (`shared/client_ip/client_ip.py:54-89`). 429 body `{"error":{"code":"rate_limited","message":"too many requests","requestId":rid}}` with fixed `Retry-After: 60` (`sticky-svc/app/rate_limit.py:43-55`). Redis key names/algorithm are internal to `limits` (strategy not set in repo so the library default applies): **[lib]** keys look like `LIMITER/{key}/{scope}/{amount}/{multiple}/{granularity}`, fixed-window INCR+EXPIRE; whether the default-limit scope is the endpoint (per-route budgets) or global is NOT determinable from the repo (repo comments call it a "global per-key safety net", `sticky-svc/app/rate_limit.py:25`). Treat as unverified.
- **auth-svc sensitive routes** (`authrl:*`, section 2/3.6): table `_SENSITIVE_LIMITS` `(METHOD,path)->(max, window s)` at `rate_limit.py:93-168` (e.g. login 10/60, super-admin login 5/60, forgot 3/60, invites batch 5/300, captcha `captcha_rate_limit_per_minute`=20 `config.py:185`). Per-IP only (`client_ip`), Redis down -> falls back to in-process dict (per pod), never denies (`:237-239`).
- **Captcha** (`captcha:{id}`): put = `HSET {h,a=0}` then `EXPIRE ttl` (two commands, not atomic, `:86-87`). `get` = `HGETALL`; `validate_and_consume` = Lua 3.2. On Redis error: `put` degrades to the in-process dict; `get`/`validate`/`bump_attempts` FAIL CLOSED (returns None / False / max_attempts) (`:93-137,178-180`). `captcha_max_attempts`=5, ttl=300 (`config.py:176-180`).
- **messaging-svc** token buckets: defaults `IPPerMinute=300`, `UserReadsPerMin=600`, `UserWritesPerMin=120` (`ratelimit.go:43-47`); key list in section 2. Any Redis failure/timeout (100 ms) returns `ok=false` and falls back to the in-process bucket - never a denial (`ratelimit_shared.go:171-190`, `ratelimit.go:136-152`). Shared path does NOT also debit the local bucket.

## 7. authz version and org-suspension semantics

Decision (identical in Python `authz_version.py:164-201`, Go `authzver.go:154-201`):
1. any role == `super_admin` -> allow, no Redis.
2. guard disabled (no URL, non-prod) -> allow.
3. `av` claim not an int >= 1 (bool rejected in Py) or `sub` empty -> `StaleAuthorization` 401 `stale_authorization` (Py: `av` check first, then empty `sub`; Go: both in one test).
4. `strict = role contains "org_admin" OR method not in {GET,HEAD,OPTIONS}` (method default POST in Py).
5. fail-fast window: if now < `down_until` treat as Redis-unreachable.
6. one `MGET authz:ready authz:v:{sub} orgsusp:{org_id or "-"}` (3 keys, same call).
7. error (or len != 3) -> set `down_until = now + 1 s`, then degraded.
8. sentinel nil -> degraded (reason `sentinel_missing`).
9. `authz:v` present: parse int (failure -> degraded `corrupt_version`); `av < current` -> 401 `stale_authorization`. Absent key means "unchanged".
10. `orgsusp` present and not (`allow_admins` and role `org_admin`) -> 403 `organization_suspended`. (Flag only honoured after the sentinel check passed, i.e. never trusted alone.)
11. degraded(strict): strict -> 503 `authorization_unavailable` (FAIL CLOSED, metric `fail_closed_{reason}`); non-strict (member GET/HEAD/OPTIONS) -> allow, metric `degraded_allow_{reason}`.
`allow_admins` is set only by auth-svc (`auth_dep.py:55`) and notification-svc (`jwtauth.go:68-71`); sticky-svc uses default False.
Side helpers (no JWT): `org_suspended(org)` GET/EXISTS, FAILS OPEN, metric `org_flag_unavailable` (Py `:203-214`, Go `:207-217`); `suspended_orgs()` = SCAN `orgsusp:*` COUNT 500, FAILS OPEN to `[]` (`:216-229`), used by task-svc deadline/schedule sweeps; messaging-svc uses `Guard().OrgSuspended` to refuse signed-link routes (`api.go:109`, `org_suspension.go:13-21`). Metric `authz_check_total{service,result}` results: `ok`, `stale`, `missing_av`, `org_suspended`, `fail_closed_*`, `degraded_allow_*`, `org_flag_unavailable`; Prometheus alerts match `fail_closed_.*` / `degraded_allow_.*` (`infra/observability/prometheus/rules/authorization.yml:37-49`).
Service labels: Python `guard_from_env("<svc>")` (`sticky-svc`, `task-svc`, ...); Go jwtauth uses the fixed label `go-http` (`jwtauth.go:58`), ws-gateway `ws-gateway` (`auth.go:75`).

## 8. Connection configuration

| Client | URL env | TLS | Auth | Timeouts / pool / retry | Source |
|---|---|---|---|---|---|
| Py authz guard (all Py services) | `AUTHZ_REDIS_URL` else `REDIS_URL`; unset in prod -> `RuntimeError` at import; unset in dev -> guard disabled | from URL scheme (`rediss://`), no CA option | in URL | `socket_timeout=0.25`, `socket_connect_timeout=0.25`, `health_check_interval=15`, `decode_responses=True`; no retry/pool args (redis-py defaults **[lib]**) | `authz_version.py:101-132` |
| Py authz publisher (auth-svc) | same | same | in URL | `socket_timeout=1.0`, `socket_connect_timeout=1.0`, `health_check_interval=15`, `decode_responses=True`; prod requires URL | `authz_publish.py:183-193` |
| Py slowapi (all 5) | `SLOWAPI_STORAGE_URI` or `REDIS_URL` (pydantic fields `slowapi_storage_uri`, `redis_url`) else `memory://` | URL scheme | in URL | slowapi/`limits` defaults; `swallow_errors=True` | e.g. `sticky-svc/app/rate_limit.py:38-39`, `config.py:48-49` |
| auth-svc sensitive limiter | `settings.redis_url or slowapi_storage_uri`, only if starts `redis://`/`rediss://` | scheme | in URL | `socket_timeout=0.25`, `socket_connect_timeout=0.25` (no decode) | `rate_limit.py:186-198` |
| auth-svc captcha | same URL rule | scheme | in URL | `socket_timeout=0.5`, `socket_connect_timeout=0.5` (no decode) | `captcha_service.py:72-80` |
| email-worker | `REDIS_URL`, default `redis://redis:6379/0` | scheme | in URL | NONE set: `Redis.from_url(url, decode_responses=True)` (library defaults, i.e. no socket timeout **[lib]**) | `config.py:103-106`, `presence.py:40` |
| Go authzver | `AUTHZ_REDIS_URL` else `REDIS_URL`; prod unset -> error | `redis.ParseURL` (scheme) | in URL | `DialTimeout=ReadTimeout=250ms`, `MaxRetries=0`; WriteTimeout/pool = go-redis defaults **[lib]**; fail-fast 1 s | `authzver.go:110-128` |
| ws-gateway/delivery-svc/outbox-redrive store | `REDIS_URL`, default `redis://redis:6379/0`; comma list => `ClusterClient` | `rediss://` via `ParseURL`; `REDIS_CA_CERT` (PEM path -> RootCAs), `REDIS_TLS_SKIP_VERIFY=1` (test only); cluster takes first URL's user/pass/TLS | in URL | NO client timeouts/pool/retry set (go-redis defaults **[lib]**, numbers not verified here); per-call ctx timeouts 3-8 s in callers (e.g. `conn.go:228`, `writeloop.go` ping timeout, `shutdown.go:16`); `Ping` at startup 5 s warn-only; `/readyz` Ping 3 s | `store/store.go:49-109`, `config.go:225`, `main.go:59-70`, `health.go:30-40` |
| messaging readcache | `REDIS_URL` (optional; empty -> nil cache that always misses) | `ParseURL` | in URL | Dial/Read/Write 50 ms, `PoolSize=150`; cluster supported | `readcache.go:82-181` |
| messaging rate store | `REDIS_URL` (optional) | `ParseURL` | in URL | Dial/Read/Write 100 ms, default pool | `ratelimit_shared.go:38-142` |

Cluster mode (comma-separated URLs) exists only in ws-gateway store, messaging readcache and rate store; only ws-gateway changes key names (hash tag `{id}`) (`store.go:165-188`). Messaging keys are untagged and single-key (`readcache.go:223-225`). Python and authzver clients are single-node only.
Startup posture: messaging-svc bad URL = exit 1, unreachable = warn (`main.go:130-180`); ws-gateway `store.New` error = exit, ping failure = warn (`main.go:59-70`); sticky-svc `/readyz` checks Postgres only (`main.go:141-157`) - Redis is not in readiness; ws-gateway `/readyz` is Redis ping only.

## 9. Failure behaviour per use

| Use | On Redis error/timeout | Fail mode |
|---|---|---|
| JWT authz guard, privileged or unsafe method | 503 `authorization_unavailable` | CLOSED |
| JWT authz guard, member GET/HEAD/OPTIONS | allowed, `degraded_allow_*` | open (bounded by 300 s token life) |
| Guard `org_suspended`, `suspended_orgs` | false / `[]` | OPEN |
| auth-svc authz publish (mutating request) | 503 `AUTHZ_PROPAGATION_PENDING` (change already committed) | CLOSED to caller |
| auth-svc reconcile loop | logged, retried in 20 s; sentinel not refreshed (-> readers go degraded after <= 90 s) | n/a |
| slowapi limiter | `swallow_errors=True`, request served | OPEN |
| auth-svc `authrl:*` | in-process fallback | degrade (per pod) |
| captcha `put` | in-process dict | degrade |
| captcha get/validate/bump | not found / false / exhausted | CLOSED |
| messaging token bucket | in-process bucket | degrade |
| messaging read cache | miss (all errors incl. unparsable JSON); `Set`/`Del` best-effort | miss, never errors |
| ws-gateway presence write/heartbeat | logged; user may appear offline after 120 s | log + continue |
| ws-gateway `Replay` | hello fails: `replay.failed` frame (retryable=true) to clients that advertise the capability; legacy clients get no frame (`replay.go:114-131`, `hello.go:88-103`); no partial replay | CLOSED (no events delivered) |
| ws-gateway outbox write (Kafka consumers) | retried with jittered backoff (inline write 20-200 ms policy, 5 s per attempt; consumer/router paths 100 ms..5 s); event parked to a Kafka topic only for repeated "rejected" replies (WRONGTYPE / generic `ERR`, not OOM/max-clients) or after `WS_FANOUT_PARK_AFTER_S` while Redis serves other writes; offset commit waits for durability | durable-or-retry |
| email-worker presence | returns online=True (skip email) | OPEN (suppresses mail) |

Sources: `authz_version.py:181-235`, `authzver.go:176-226`, `authz_publish.py:199-225`, `rate_limit.py:237-239`, `captcha_service.py:89-137`, `ratelimit_shared.go:177-189`, `readcache.go:65-69,277-331`, `writeloop.go:122-152`, `hello.go:88-103`, `durable/classify.go:43-66`, `router/consumer.go:36-64`, `fanout/fanout.go:80-134`, `presence.py:51-57`.

## 10. sticky-svc: exactly what it needs from Redis

Files that touch Redis in `services/sticky-svc`: only `app/auth.py` (guard), `app/rate_limit.py` (slowapi), `app/config.py` (two URL fields), `requirements.txt` (`redis==5.2.1`, `slowapi==0.1.9`, `../shared/authz_version`), `Dockerfile:45` (copies `shared/authz_version`). `consumer.py`, `outbox.py`, `jobs/`, `routes/` have no Redis code (grep); Kafka+Postgres only. No pub/sub, no Lua, no writes by sticky-svc to any Redis key other than whatever `limits` writes.

1. **Authz guard** (`auth.py:48`): `guard_from_env("sticky-svc")` at import, default `allow_admins=False`. In `verify_bearer` after JWT signature/claims succeed (requires `sub` and `org_id`, `auth.py:125-128`) it calls `_authz_guard.check(claims, method)` (`auth.py:130-134`); `AuthzError` -> HTTP `exc.status_code` with `detail=exc.code` (401 `stale_authorization`, 403 `organization_suspended`, 503 `authorization_unavailable`). One `MGET` of 3 keys per authed request. `org_suspended()` / `suspended_orgs()` are NOT used by sticky-svc.
2. **Call frequency**: `PrincipalMiddleware` calls `verify_bearer` for every request carrying a Bearer token, before slowapi (effective order CORS > body-size > security-headers > request-id > Principal > SlowAPI, `main.py:95-102`); the result is cached on `request.state` so a verified token costs one MGET (`middleware.py:110-127`, `auth.py:160-163`). A request the middleware rejected is re-verified in `require_principal` (second MGET on authz-rejected paths).
3. **Rate limiter** (`rate_limit.py:23-40`): `Limiter(key_func, default_limits=["600/minute"], headers_enabled=True, storage_uri=SLOWAPI_STORAGE_URI or REDIS_URL or "memory://", swallow_errors=True)`; no `@limiter.limit` decorators in sticky routes (grep). `SlowAPIMiddleware` + `app.state.limiter` + `RateLimitExceeded` handler (`main.py:91-95`). Bucket key `user:{user_id}` / `ip:{client_ip}` with `TRUSTED_PROXY_HOPS` default 1 (`config.py:34`). Responses carry `X-RateLimit-*` headers (headers_enabled) and a 429 envelope with `Retry-After: 60`.
4. **Env**: `REDIS_URL`, `SLOWAPI_STORAGE_URI`, `AUTHZ_REDIS_URL`, `TB_ENV`, `TRUSTED_PROXY_HOPS`. Prod validator does NOT require REDIS_URL (`config.py:63-79`), but the guard raises at import in production without `AUTHZ_REDIS_URL`/`REDIS_URL` (`authz_version.py:119-121`). Tests use a real Redis at `AUTHZ_TEST_REDIS_URL` (default `redis://127.0.0.1:55445/0`) and assert: stale -> 401 for all methods, missing `av` -> 401, flushed Redis -> admin GET 503 / member POST 503 / member GET allowed, dead Redis -> admin 503 (`sticky-svc/tests/test_authz_guard.py:47-87`).

## Minimal bliss-redis requirements for sticky-svc

Only what the code above actually exercises:

1. **Client**: async, single-node, URL-configured (`redis://` and `rediss://` with user/password/db from URL); resolve URL as `AUTHZ_REDIS_URL` else `REDIS_URL` for the guard; `SLOWAPI_STORAGE_URI` else `REDIS_URL` else in-memory for the limiter. Guard options to replicate: connect timeout 250 ms, command/read timeout 250 ms, health check 15 s, no retries, string values. Cluster, pub/sub, scripts, pipelines, hash/zset commands are NOT needed.
2. **Commands**: `MGET` (3 keys: `authz:ready`, `authz:v:{sub}`, `orgsusp:{org_id}`) returning `Option<String>` x3. That is the entire guard surface for sticky-svc. (If the Rust port keeps shared helpers: `GET`/`EXISTS orgsusp:{org}` and `SCAN MATCH orgsusp:* COUNT 500` exist in the shared module but sticky does not call them.)
3. **Guard logic** (section 7): super_admin bypass; disabled-when-unset (non-prod only) and hard error at startup in prod when no URL; `av` validation; strict = `org_admin` role or non-safe method; fail-fast window 1 s after any error; sentinel-missing/corrupt-version/unreachable -> degraded(strict ? 503 : allow); stale -> 401; org flag -> 403 (allow_admins=false); outcome counter `authz_check_total{service="sticky-svc",result}` with the exact result strings so the existing alerts keep matching.
4. **Rate limiter**: a per-key (`user:{uuid}` / `ip:{addr}`) 600 requests/minute budget shared across replicas (compose runs 2 sticky replicas per `rate_limit.py:28-32`), fail-open on any Redis error (log, never 500), 429 JSON envelope + `Retry-After: 60`, `X-RateLimit-Limit/Remaining/Reset` headers, XFF-from-right client-IP derivation with `TRUSTED_PROXY_HOPS=1`. Primitive needed: fixed-window `INCR`+`EXPIRE` (or one Lua/`SET EX`-based equivalent). Using slowapi-compatible key text is only necessary if Python and Rust replicas must share a bucket during a rolling cutover (see hazards). Falls back to in-process counters when no URL is configured.
5. **No other Redis access** in sticky-svc: no writes of authz keys, no publish/subscribe, no readiness dependency on Redis.

## Compatibility hazards (must not change)

1. **Key text is the contract**: `authz:v:{sub}`, `authz:ready`, `orgsusp:{org_id}` (literal `-` when org id absent), `authz:changed`, `orgsusp:changed`; id strings used verbatim from the JWT claim (no case-folding, no UUID re-formatting). Payloads `"{id}:{version}"` / `"{id}:{0|1}"` are parsed from the LAST colon.
2. **Value formats**: version is a decimal ASCII integer string written by `SET ... EX` inside Lua (a Rust reader must `parse::<i64>` the string; non-numeric = degraded `corrupt_version`, not "stale"); sentinel is any non-nil string; `orgsusp` value `"1"` but only existence matters; `av` JSON claim must be an integer >= 1 (floats like `2.0`: Go accepts integral float64; Python rejects non-int, `authz_version.py:171`; Go `jwtauth.go:116-121`) - decide deliberately.
3. **Fail posture is asymmetric and relied on by alerts**: strict -> 503 closed; member read -> open; org-flag helpers -> open; limiter -> open; captcha -> closed; email-worker presence -> open. Flipping any changes security or availability behaviour. Metric result label strings are matched by `fail_closed_.*` / `degraded_allow_.*` alert regexes.
4. **Sentinel semantics**: absent `orgsusp`/`authz:v` is trusted ONLY while `authz:ready` exists; the flag and version are never honoured without the sentinel being read in the same MGET.
5. **Divergence to resolve between the Python and Go guards**: the Python fail-fast branch raises inside the `try` and the `except` re-arms `_down_until = now + 1 s` on every rejected call (`authz_version.py:182-189`), so under continuous traffic (>= 1 req/s) the window is extended indefinitely and Redis is not re-probed; the Go guard returns early without re-arming (`authzver.go:169-171`), so it re-probes after 1 s. Pick Go's behaviour deliberately. Python also checks `av` before `sub`; Go folds both into one 401.
6. **Timeouts**: guard 250 ms is a latency SLO on every authed request; Rust must not use a longer default or enable retries (Go sets `MaxRetries=0`). email-worker and ws-gateway store currently set no timeouts (library defaults); do not copy that unintentionally.
7. **Rate-limit keys are NOT portable**: slowapi/`limits` key text and algorithm are library internals (not in repo). A Rust limiter on a different key scheme does not share budgets with still-running Python replicas (effective limit doubles during a mixed rollout). Budget semantics (600/min per `user:`/`ip:` key; per-route vs global scope unresolved, see section 6) should be pinned by a decision, not inherited by accident.
8. **Serialization details elsewhere (for later crates)**: presence cutoffs are formatted with `%f` and compared as zset scores (`(`-exclusive on reap, inclusive on read); outbox score is epoch ms as float64 (exact below 2^53); outbox member is the exact byte string (idempotent ZADD depends on byte-identical payloads, so re-marshalling field order matters; compact ref is binary, first byte `0x01`, 33 bytes); captcha `h` is raw 32 bytes (not hex) and read replies are bytes; messaging cache JSON uses field names `u`/`d` and the `MailDTO` json tags; `rl:*` hash fields `n`/`ts` are floats.
9. **Cluster key naming**: ws-gateway tags keys with `{id}` ONLY in cluster mode; single-node keys are untagged and must stay that way (`store.go:173-182`). email-worker reads `presence:u:{id}` untagged and would not see a cluster keyspace.
10. **Staleness windows are mismatched**: ws-gateway stale-after is 120 s (`presence.go:64`) while email-worker uses 70 s and its docstring says it mirrors ws-gateway (`presence.py:19,32-33`). Also `docker-compose.prod.yml:644-646` comments describe a 7-day outbox TTL and a 2000 cap, but the code is 24 h and 100 (`outbox.go:22,56`); code is authoritative.
11. **noeviction + 2 GiB**: every key class shares one keyspace; a full outbox makes authz/rate-limit/presence writes fail (`docker-compose.prod.yml:631-662`). `bliss-redis` must surface write errors (do not swallow OOM as success).
12. **Lua is multi-key only on single node**: `_SET_IF_NEWER` and the presence script cannot run on a cluster as written; do not "improve" them to cluster-tagged keys without a migration plan.

## Not found / unverified

- No `WATCH`, `SET NX`, locks, streams, `BLPOP`, `EVALSHA` in `services/`.
- Real `REDIS_URL` / `AUTHZ_REDIS_URL` / `SLOWAPI_STORAGE_URI` values and scheme in prod: in env files that were not read.
- slowapi 0.1.9 / `limits` key format, default strategy and default-limit scope: library internals, no vendored source locally.
- go-redis v9.7.3 / redis-py 5.2.x default timeouts, pool size and retry counts: library defaults, not in repo.
- notification-svc, messaging-svc, and other Go services' Redis use beyond the shared `authzver` guard (notification-svc has no other Redis code).
