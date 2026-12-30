//! A small Redis client with the failure behaviour the services rely on.
//!
//! What the legacy Python/Go code does, and so what this does:
//!
//! * **Lazy**: opening never connects. A service starts, serves health and degrades per its own
//!   policy while Redis is down (redis-py connects on first command).
//! * **Hard limits**: 250 ms to connect and 250 ms per command ([`RedisConfig::guard`]). The authz
//!   guard sits on every authenticated request, so this is a latency SLO, not a tuning knob: a
//!   longer default would silently lengthen every request during a Redis incident.
//! * **No retries**: one attempt, then the error. The caller decides what a failure means (the
//!   guard fails closed for privileged requests; the rate limiter fails open).
//! * `redis://` and `rediss://` (TLS via rustls + ring and the system roots), user, password and
//!   database taken from the URL.
//!
//! Only the commands the code exercises are here: `MGET`, `GET`, `SCAN MATCH`, `PING`. More are
//! added with the first service that needs them, with a test against a real Redis.

use std::sync::Once;
use std::time::Duration;

use redis::AsyncCommands;
use redis::aio::MultiplexedConnection;
use tokio::sync::Mutex;

/// Why a command did not complete. The text never contains the URL (it may carry a password).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct RedisError(String);

impl RedisError {
    fn from_redis(e: &redis::RedisError) -> Self {
        // `RedisError`'s Display is the server/IO message; it does not include the connection URL.
        Self(e.to_string())
    }

    fn timeout(what: &str) -> Self {
        Self(format!("redis {what} timed out"))
    }

    /// True when the server REFUSED the command for a reason about the command or its key (a key of the
    /// wrong type), so repeating it will fail the same way, as opposed to an availability or capacity
    /// failure that clears by itself. Narrower than Go's `durable.Rejected`, which also counts a generic
    /// `ERR ` reply: only `WRONGTYPE` is recognised here, because this error type carries only text. The
    /// narrower rule parks LESS (a generic ERR is retried until the policy's age rule applies), never more.
    pub fn is_rejected(&self) -> bool {
        let text = self.0.to_ascii_lowercase();
        text.contains("wrongtype") || text.contains("wrong kind of value")
    }
}

#[derive(Clone, Debug)]
pub struct RedisConfig {
    pub url: String,
    pub connect_timeout: Duration,
    pub response_timeout: Duration,
}

impl RedisConfig {
    /// The authz guard's settings: 250 ms to connect, 250 ms per command.
    pub fn guard(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            connect_timeout: Duration::from_millis(250),
            response_timeout: Duration::from_millis(250),
        }
    }
}

fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Err means another provider is already the process default: fine.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// `TB_ENV` (trimmed, lower-cased) is `production` or `prod` (same rule as `bliss_config::py::is_production`,
/// which this crate does not depend on).
fn is_production_env(tb_env: &str) -> bool {
    matches!(tb_env.trim().to_lowercase().as_str(), "production" | "prod")
}

/// True when the URL itself turns certificate verification off (`rediss://host/#insecure`).
fn url_disables_verification(url: &str) -> bool {
    matches!(
        redis::IntoConnectionInfo::into_connection_info(url).map(|info| info.addr().clone()),
        Ok(redis::ConnectionAddr::TcpTls { insecure: true, .. })
    )
}

/// For callers that open their own `redis::Client` instead of going through [`Redis`]: refuses a
/// `rediss://…#insecure` URL (certificate verification off) when `TB_ENV` is `production`/`prod`.
pub fn refuse_insecure_url_in_production(url: &str) -> Result<(), RedisError> {
    let tb_env = std::env::var_os("TB_ENV")
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    refuse_insecure_url_in_env(url, &tb_env)
}

fn refuse_insecure_url_in_env(url: &str, tb_env: &str) -> Result<(), RedisError> {
    if is_production_env(tb_env) && url_disables_verification(url) {
        return Err(RedisError(
            "insecure TLS verification (a `#insecure` URL) is not permitted when TB_ENV is production".to_owned(),
        ));
    }
    Ok(())
}

pub struct Redis {
    client: redis::Client,
    cfg: RedisConfig,
    conn: Mutex<Option<MultiplexedConnection>>,
}

/// Extra TLS settings for `rediss://` (the Go gateway's `REDIS_CA_CERT` / `REDIS_TLS_SKIP_VERIFY`).
///
/// `rediss://` validates against the SYSTEM roots by default, so a private or self-signed Redis CA will not verify.
/// A PEM bundle given here is trusted in addition to the system roots; `insecure` disables verification entirely and is
/// for TESTING ONLY, never production. Both are ignored for a plain `redis://` URL.
///
/// STATUS: written without a compiler against the `redis` 1.x `TlsCertificates` / `build_with_tls` API; unverified.
#[derive(Clone, Debug, Default)]
pub struct TlsOptions {
    pub root_ca_pem: Option<Vec<u8>>,
    pub insecure: bool,
}

impl Redis {
    /// As [`Redis::open`], with the extra TLS settings above. Never connects.
    ///
    /// Refuses `insecure` (certificate verification off) when `TB_ENV` is `production`/`prod`
    /// (trimmed, case-insensitive), mirroring the Go gateway's `REDIS_TLS_SKIP_VERIFY` refusal, so no
    /// caller of this crate can disable verification in production by configuration alone.
    pub fn open_with_tls(cfg: RedisConfig, tls: TlsOptions) -> Result<Self, RedisError> {
        let tb_env = std::env::var_os("TB_ENV")
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self::open_with_tls_in_env(cfg, tls, &tb_env)
    }

    /// [`Redis::open_with_tls`] with the `TB_ENV` value passed in (tests cannot set process
    /// environment: `unsafe_code` is forbidden).
    fn open_with_tls_in_env(
        cfg: RedisConfig,
        tls: TlsOptions,
        tb_env: &str,
    ) -> Result<Self, RedisError> {
        if is_production_env(tb_env) && (tls.insecure || url_disables_verification(&cfg.url)) {
            return Err(RedisError(
                "insecure TLS verification (REDIS_TLS_SKIP_VERIFY or a `#insecure` URL) is not permitted when TB_ENV is production"
                    .to_owned(),
            ));
        }
        if tls.root_ca_pem.is_none() && !tls.insecure {
            return Self::open(cfg);
        }
        install_crypto_provider();
        let mut info = redis::IntoConnectionInfo::into_connection_info(cfg.url.as_str())
            .map_err(|_| RedisError("invalid redis URL".to_owned()))?;
        if tls.insecure
            && let redis::ConnectionAddr::TcpTls {
                host,
                port,
                tls_params,
                ..
            } = info.addr().clone()
        {
            info = info.set_addr(redis::ConnectionAddr::TcpTls {
                host,
                port,
                insecure: true,
                tls_params,
            });
        }
        let client = redis::Client::build_with_tls(
            info,
            redis::TlsCertificates {
                client_tls: None,
                root_cert: tls.root_ca_pem,
            },
        )
        .map_err(|_| RedisError("invalid redis TLS configuration".to_owned()))?;
        Ok(Self {
            client,
            cfg,
            conn: Mutex::new(None),
        })
    }

    /// Parse the URL. Never connects.
    ///
    /// A `rediss://…#insecure` URL (verification off) is refused when `TB_ENV` is production.
    pub fn open(cfg: RedisConfig) -> Result<Self, RedisError> {
        let tb_env = std::env::var_os("TB_ENV")
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self::open_in_env(cfg, &tb_env)
    }

    fn open_in_env(cfg: RedisConfig, tb_env: &str) -> Result<Self, RedisError> {
        if is_production_env(tb_env) && url_disables_verification(&cfg.url) {
            return Err(RedisError(
                "insecure TLS verification (a `#insecure` URL) is not permitted when TB_ENV is production"
                    .to_owned(),
            ));
        }
        install_crypto_provider();
        let client = redis::Client::open(cfg.url.as_str())
            .map_err(|_| RedisError("invalid redis URL".to_owned()))?;
        Ok(Self {
            client,
            cfg,
            conn: Mutex::new(None),
        })
    }

    async fn connection(&self) -> Result<MultiplexedConnection, RedisError> {
        let mut guard = self.conn.lock().await;
        if let Some(c) = guard.as_ref() {
            return Ok(c.clone());
        }
        let config = redis::AsyncConnectionConfig::new()
            .set_connection_timeout(Some(self.cfg.connect_timeout))
            .set_response_timeout(Some(self.cfg.response_timeout));
        let c = tokio::time::timeout(
            self.cfg.connect_timeout,
            self.client
                .get_multiplexed_async_connection_with_config(&config),
        )
        .await
        .map_err(|_| RedisError::timeout("connect"))?
        .map_err(|e| RedisError::from_redis(&e))?;
        *guard = Some(c.clone());
        Ok(c)
    }

    async fn forget(&self) {
        *self.conn.lock().await = None;
    }

    /// Run one command attempt under the response limit; any failure drops the connection so the
    /// next call reconnects (a half-dead socket must not be reused).
    async fn run<T>(
        &self,
        f: impl AsyncFnOnce(MultiplexedConnection) -> redis::RedisResult<T>,
    ) -> Result<T, RedisError> {
        let conn = self.connection().await?;
        match tokio::time::timeout(self.cfg.response_timeout, f(conn)).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => {
                self.forget().await;
                Err(RedisError::from_redis(&e))
            }
            Err(_) => {
                self.forget().await;
                Err(RedisError::timeout("command"))
            }
        }
    }

    /// `MGET`: one value per key, in order; `None` for a missing key.
    pub async fn mget(&self, keys: &[&str]) -> Result<Vec<Option<String>>, RedisError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        self.run(async |mut c| c.mget::<_, Vec<Option<String>>>(keys).await)
            .await
    }

    pub async fn get(&self, key: &str) -> Result<Option<String>, RedisError> {
        self.run(async |mut c| c.get::<_, Option<String>>(key).await)
            .await
    }

    /// Every key matching `pattern` (`SCAN MATCH pattern COUNT count`, iterated to the end).
    /// Not atomic: keys added or removed during the scan may or may not appear, as with any SCAN.
    pub async fn scan_match(&self, pattern: &str, count: usize) -> Result<Vec<String>, RedisError> {
        // A whole scan is several round trips; the response limit applies to each, so run the
        // cursor loop here rather than under one `run`.
        let mut cursor: u64 = 0;
        let mut out = Vec::new();
        loop {
            let (next, mut keys): (u64, Vec<String>) = self
                .run(async |mut c| {
                    redis::cmd("SCAN")
                        .arg(cursor)
                        .arg("MATCH")
                        .arg(pattern)
                        .arg("COUNT")
                        .arg(count)
                        .query_async(&mut c)
                        .await
                })
                .await?;
            out.append(&mut keys);
            if next == 0 {
                break;
            }
            cursor = next;
        }
        out.sort();
        out.dedup(); // SCAN may return a key more than once
        Ok(out)
    }

    pub async fn ping(&self) -> Result<(), RedisError> {
        self.run(async |mut c| redis::cmd("PING").query_async::<String>(&mut c).await)
            .await
            .map(|_| ())
    }

    /// ZRANGEBYSCORE used by routed WebSocket presence and node routing.
    pub async fn zrangebyscore(
        &self,
        key: &str,
        min: f64,
        max: f64,
    ) -> Result<Vec<String>, RedisError> {
        self.run(async |mut c| {
            redis::cmd("ZRANGEBYSCORE")
                .arg(key)
                .arg(min)
                .arg(max)
                .query_async(&mut c)
                .await
        })
        .await
    }

    /// Add or refresh one expiring sorted-set member atomically.
    pub async fn zadd_with_expiry(
        &self,
        key: &str,
        score: i64,
        member: &str,
        stale_before: i64,
        ttl_seconds: u64,
    ) -> Result<(), RedisError> {
        const SCRIPT: &str = r#"
            redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', '(' .. ARGV[3])
            redis.call('ZADD', KEYS[1], ARGV[1], ARGV[2])
            redis.call('EXPIRE', KEYS[1], ARGV[4])
            return 1
        "#;
        self.run(async |mut c| {
            redis::Script::new(SCRIPT)
                .key(key)
                .arg(score)
                .arg(member)
                .arg(stale_before)
                .arg(ttl_seconds)
                .invoke_async(&mut c)
                .await
        })
        .await
        .map(|_: i64| ())
    }

    pub async fn zrem(&self, key: &str, member: &str) -> Result<(), RedisError> {
        self.run(async |mut c| {
            redis::cmd("ZREM")
                .arg(key)
                .arg(member)
                .query_async::<i64>(&mut c)
                .await
        })
        .await
        .map(|_| ())
    }

    pub async fn set_with_expiry(
        &self,
        key: &str,
        value: &str,
        ttl_seconds: u64,
    ) -> Result<(), RedisError> {
        self.run(async |mut c| {
            redis::cmd("SET")
                .arg(key)
                .arg(value)
                .arg("EX")
                .arg(ttl_seconds)
                .query_async::<String>(&mut c)
                .await
        })
        .await
        .map(|_| ())
    }

    pub async fn del(&self, key: &str) -> Result<(), RedisError> {
        self.run(async |mut c| redis::cmd("DEL").arg(key).query_async::<i64>(&mut c).await)
            .await
            .map(|_| ())
    }

    /// Read the legacy replay buffer in ascending score order, capped to its
    /// latest entries. Members are BYTES, not strings: an entry may be the 33-byte compact reference
    /// (`0x01` + two raw UUIDs) the Go delivery-svc writes for `message.created`, which is not valid UTF-8. A positive cursor is inclusive, matching Go's store.
    pub async fn replay_outbox(
        &self,
        key: &str,
        last_seen_seq: i64,
        max_entries: usize,
    ) -> Result<(Vec<Vec<u8>>, bool), RedisError> {
        if max_entries == 0 {
            return Ok((Vec::new(), false));
        }
        let limit = i64::try_from(max_entries).unwrap_or(i64::MAX);
        if last_seen_seq <= 0 {
            let start = -limit;
            let values = self
                .run(async |mut c| {
                    redis::cmd("ZRANGE")
                        .arg(key)
                        .arg(start)
                        .arg(-1)
                        .query_async(&mut c)
                        .await
                })
                .await?;
            return Ok((values, false));
        }

        let mut values: Vec<Vec<u8>> = self
            .run(async |mut c| {
                redis::cmd("ZREVRANGEBYSCORE")
                    .arg(key)
                    .arg("+inf")
                    .arg(last_seen_seq)
                    .arg("LIMIT")
                    .arg(0)
                    .arg(limit)
                    .query_async(&mut c)
                    .await
            })
            .await?;
        values.reverse();
        let oldest: Vec<(String, f64)> = self
            .run(async |mut c| {
                redis::cmd("ZRANGE")
                    .arg(key)
                    .arg(0)
                    .arg(0)
                    .arg("WITHSCORES")
                    .query_async(&mut c)
                    .await
            })
            .await?;
        let truncated = oldest
            .first()
            .is_some_and(|(_, score)| *score > last_seen_seq as f64);
        Ok((values, truncated))
    }

    /// Atomically increment a rate-limit bucket and assign its expiry on first use.
    ///
    /// The Lua script avoids the race between `INCR` and `EXPIRE`, which could
    /// otherwise leave an unbounded key behind if the process died between the
    /// two commands.
    pub async fn increment_with_expiry(
        &self,
        key: &str,
        ttl_seconds: u64,
    ) -> Result<u64, RedisError> {
        const SCRIPT: &str = r#"
            local count = redis.call('INCR', KEYS[1])
            if count == 1 then
                redis.call('EXPIRE', KEYS[1], ARGV[1])
            end
            return count
        "#;
        self.run(async |mut c| {
            redis::Script::new(SCRIPT)
                .key(key)
                .arg(ttl_seconds)
                .invoke_async(&mut c)
                .await
        })
        .await
    }

    /// Write one event into many users' replay outboxes in ONE pipelined round trip: per key `ZADD`,
    /// `ZREMRANGEBYRANK 0 -(max_entries+1)` and `EXPIRE`, exactly Go's `AppendOutboxMulti` (not a
    /// transaction: the keys are independent, and a partial write is repaired by the same at-least-once
    /// retry that covers a total failure).
    ///
    /// Returns one entry per key: `None` when all three commands succeeded, otherwise the first command
    /// error for that key. An `Err` is a failure of the whole pipeline (connection, timeout), in which
    /// case every key is still owed. The caller supplies already-tagged keys.
    pub async fn append_outbox_pipeline(
        &self,
        keys: &[String],
        score_ms: i64,
        raw: &[u8],
        max_entries: i64,
        ttl_seconds: u64,
    ) -> Result<Vec<Option<RedisError>>, RedisError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut pipe = redis::pipe();
        pipe.ignore_errors();
        for key in keys {
            pipe.cmd("ZADD").arg(key).arg(score_ms).arg(raw);
            pipe.cmd("ZREMRANGEBYRANK")
                .arg(key)
                .arg(0)
                .arg(-(max_entries + 1));
            pipe.cmd("EXPIRE").arg(key).arg(ttl_seconds);
        }
        let replies: Vec<redis::RedisResult<redis::Value>> = self
            .run(async |mut c| pipe.query_async(&mut c).await)
            .await?;
        if replies.len() != keys.len() * 3 {
            return Err(RedisError(
                "redis pipeline returned a short reply".to_owned(),
            ));
        }
        Ok(replies
            .chunks(3)
            .map(|three| {
                three
                    .iter()
                    .find_map(|reply| reply.as_ref().err())
                    .map(RedisError::from_redis)
            })
            .collect())
    }

    /// `ZRANGEBYSCORE key min +inf` for many keys in one round trip. A key whose command failed reads as
    /// empty (Go: `continue // this user has no live socket`); an `Err` is a failure of the whole pipeline.
    pub async fn zrangebyscore_pipeline(
        &self,
        keys: &[String],
        min: f64,
    ) -> Result<Vec<Vec<String>>, RedisError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut pipe = redis::pipe();
        pipe.ignore_errors();
        for key in keys {
            pipe.cmd("ZRANGEBYSCORE").arg(key).arg(min).arg("+inf");
        }
        let replies: Vec<redis::RedisResult<Vec<String>>> = self
            .run(async |mut c| pipe.query_async(&mut c).await)
            .await?;
        Ok(replies.into_iter().map(Result::unwrap_or_default).collect())
    }

    /// `GET` for many keys in one round trip (a pipeline, not `MGET`, which would fail with CROSSSLOT
    /// under a cluster). A failed or missing key reads as `None`.
    pub async fn get_pipeline(&self, keys: &[String]) -> Result<Vec<Option<String>>, RedisError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut pipe = redis::pipe();
        pipe.ignore_errors();
        for key in keys {
            pipe.cmd("GET").arg(key);
        }
        let replies: Vec<redis::RedisResult<Option<String>>> = self
            .run(async |mut c| pipe.query_async(&mut c).await)
            .await?;
        Ok(replies
            .into_iter()
            .map(|reply| reply.ok().flatten())
            .collect())
    }

    /// Idempotently append one replay-outbox record for a user.
    ///
    /// It preserves the Go store's ZADD + trim + EXPIRE sequence and uses a
    /// Lua script so a crash cannot separate ZADD from expiry. The caller
    /// supplies the already-hashed/clustered Redis key.
    pub async fn append_outbox(
        &self,
        key: &str,
        score_ms: i64,
        raw: &[u8],
        max_entries: i64,
        ttl_seconds: u64,
    ) -> Result<(), RedisError> {
        const SCRIPT: &str = r#"
            redis.call('ZADD', KEYS[1], ARGV[1], ARGV[2])
            redis.call('ZREMRANGEBYRANK', KEYS[1], 0, -(ARGV[3] + 1))
            redis.call('EXPIRE', KEYS[1], ARGV[4])
            return 1
        "#;
        self.run(async |mut c| {
            redis::Script::new(SCRIPT)
                .key(key)
                .arg(score_ms)
                .arg(raw)
                .arg(max_entries)
                .arg(ttl_seconds)
                .invoke_async(&mut c)
                .await
        })
        .await
        .map(|_: i64| ())
    }
}

/// Presence primitives, the Redis half of `services/ws-gateway/internal/store/presence.go`.
///
/// Presence is EXPIRING: both keys are sorted sets scored by the moment the connection was last heard from, so
/// a SIGKILL or a node partition (which run no deferred cleanup) ages out on its own and there is nothing global
/// to sweep. Keys are supplied already tagged (`presence:u:{id}` under a cluster); scores are unix MILLISECONDS
/// and `stale_before` is the score below which an entry is dead.
impl Redis {
    /// `ZADD` the connection member and `EXPIRE` the key in one MULTI/EXEC (`AddPresence`, single key).
    pub async fn presence_add(
        &self,
        user_key: &str,
        score_ms: i64,
        member: &str,
        ttl_seconds: u64,
    ) -> Result<(), RedisError> {
        let mut pipe = redis::pipe();
        pipe.atomic()
            .cmd("ZADD")
            .arg(user_key)
            .arg(score_ms)
            .arg(member)
            .ignore()
            .cmd("EXPIRE")
            .arg(user_key)
            .arg(ttl_seconds)
            .ignore();
        self.run(async |mut c| pipe.query_async::<()>(&mut c).await)
            .await
    }

    /// One heartbeat (`TouchPresence`): re-stamp the connection in the user's set and the user in the org's
    /// set, and on a fraction of beats (`refresh_ttl`) re-arm both TTLs. A plain pipeline, NOT MULTI/EXEC: the
    /// two keys hash to different slots, so a transaction would fail with CROSSSLOT under a cluster, and
    /// nothing is lost since the two writes are independent heartbeats.
    #[allow(clippy::too_many_arguments)]
    pub async fn presence_touch(
        &self,
        user_key: &str,
        org_key: &str,
        score_ms: i64,
        connection_member: &str,
        user_id: &str,
        refresh_ttl: bool,
        ttl_seconds: u64,
    ) -> Result<(), RedisError> {
        let mut pipe = redis::pipe();
        pipe.cmd("ZADD")
            .arg(user_key)
            .arg(score_ms)
            .arg(connection_member)
            .ignore()
            .cmd("ZADD")
            .arg(org_key)
            .arg(score_ms)
            .arg(user_id)
            .ignore();
        if refresh_ttl {
            pipe.cmd("EXPIRE")
                .arg(user_key)
                .arg(ttl_seconds)
                .ignore()
                .cmd("EXPIRE")
                .arg(org_key)
                .arg(ttl_seconds)
                .ignore();
        }
        self.run(async |mut c| pipe.query_async::<()>(&mut c).await)
            .await
    }

    /// Mark `user_id` online in the org set; `true` only on the absent-to-present transition (the user's FIRST
    /// live connection across all nodes). Reaps stale entries first, so a user whose previous entry belonged to
    /// a dead node IS a fresh transition (otherwise `ZADD` would report "already present" and no
    /// `presence.online` would ever go out). One Lua script: atomic, and single-key so cluster-safe.
    pub async fn presence_add_org(
        &self,
        org_key: &str,
        score_ms: i64,
        user_id: &str,
        stale_before_ms: i64,
        ttl_seconds: u64,
    ) -> Result<bool, RedisError> {
        const SCRIPT: &str = r#"
            redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', '(' .. ARGV[3])
            local added = redis.call('ZADD', KEYS[1], ARGV[1], ARGV[2])
            redis.call('EXPIRE', KEYS[1], ARGV[4])
            return added
        "#;
        let added: i64 = self
            .run(async |mut c| {
                redis::Script::new(SCRIPT)
                    .key(org_key)
                    .arg(score_ms)
                    .arg(user_id)
                    .arg(stale_before_ms)
                    .arg(ttl_seconds)
                    .invoke_async(&mut c)
                    .await
            })
            .await?;
        Ok(added > 0)
    }

    /// Atomic check-and-remove behind `RemoveOrgPresenceIfLast` on a single-node Redis: reap the user's stale
    /// connections and remove the user from the org set ONLY if none is left; `true` only when this call is
    /// what removed them. Atomicity is the point: issued as separate commands there is a window in which a
    /// page reload's NEW socket registers, sees the org entry still present (so announces nothing), and has it
    /// removed by the OLD socket's late `ZREM`, leaving a connected user shown offline.
    pub async fn presence_remove_org_if_last(
        &self,
        user_key: &str,
        org_key: &str,
        stale_before_ms: i64,
        user_id: &str,
    ) -> Result<bool, RedisError> {
        const SCRIPT: &str = r#"
            redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', '(' .. ARGV[1])
            if redis.call('ZCARD', KEYS[1]) > 0 then
              return 0
            end
            return redis.call('ZREM', KEYS[2], ARGV[2])
        "#;
        let removed: i64 = self
            .run(async |mut c| {
                redis::Script::new(SCRIPT)
                    .key(user_key)
                    .key(org_key)
                    .arg(stale_before_ms)
                    .arg(user_id)
                    .invoke_async(&mut c)
                    .await
            })
            .await?;
        Ok(removed > 0)
    }

    /// The cluster variant of [`Redis::presence_remove_org_if_last`]: the two keys hash to different slots, so
    /// one script cannot touch both (CROSSSLOT) and the two cannot be made atomic. It closes the same race by
    /// REPAIR: after removing the user from the org set it re-reads the connection set, and if a new socket
    /// registered in between it puts the user straight back and reports no transition.
    pub async fn presence_remove_org_if_last_clustered(
        &self,
        user_key: &str,
        org_key: &str,
        stale_before_ms: i64,
        now_ms: i64,
        user_id: &str,
    ) -> Result<bool, RedisError> {
        self.run(async |mut c| {
            redis::cmd("ZREMRANGEBYSCORE")
                .arg(user_key)
                .arg("-inf")
                .arg(format!("({stale_before_ms}"))
                .query_async::<i64>(&mut c)
                .await
        })
        .await?;
        let live = self.zcard(user_key).await?;
        if live > 0 {
            return Ok(false);
        }
        let removed: i64 = self
            .run(async |mut c| {
                redis::cmd("ZREM")
                    .arg(org_key)
                    .arg(user_id)
                    .query_async(&mut c)
                    .await
            })
            .await?;
        if removed == 0 {
            return Ok(false);
        }
        if self.zcard(user_key).await? > 0 {
            self.run(async |mut c| {
                redis::cmd("ZADD")
                    .arg(org_key)
                    .arg(now_ms)
                    .arg(user_id)
                    .query_async::<i64>(&mut c)
                    .await
            })
            .await?;
            return Ok(false);
        }
        Ok(true)
    }

    pub async fn zcard(&self, key: &str) -> Result<i64, RedisError> {
        self.run(async |mut c| redis::cmd("ZCARD").arg(key).query_async(&mut c).await)
            .await
    }

    /// `ZSCORE`; `None` when the member (or key) does not exist.
    pub async fn zscore(&self, key: &str, member: &str) -> Result<Option<f64>, RedisError> {
        self.run(async |mut c| {
            redis::cmd("ZSCORE")
                .arg(key)
                .arg(member)
                .query_async(&mut c)
                .await
        })
        .await
    }

    /// The org's online members (`OnlineUserIDs`): reap entries older than `stale_before_ms`, then read the
    /// fresh ones, atomically. Reap-then-read is the self-healing property the design rests on: `/presence` is
    /// polled every 20 s and consulted on every hello, so a dead node's ghosts are cleared by traffic that was
    /// happening anyway, with no background job to own.
    pub async fn presence_online_user_ids(
        &self,
        org_key: &str,
        stale_before_ms: i64,
    ) -> Result<Vec<String>, RedisError> {
        const SCRIPT: &str = r#"
            redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', '(' .. ARGV[1])
            return redis.call('ZRANGEBYSCORE', KEYS[1], ARGV[1], '+inf')
        "#;
        self.run(async |mut c| {
            redis::Script::new(SCRIPT)
                .key(org_key)
                .arg(stale_before_ms)
                .invoke_async(&mut c)
                .await
        })
        .await
    }

    /// "Which of THESE users are online" (`OnlineAmong`), reading per-user keys only (they are tagged by user
    /// id and shard evenly; the org-wide set is one key that lives on one node however many nodes exist). Each
    /// read is bounded to ONE entry: the question is "is there any live connection", not "how many". A key
    /// whose command failed or is absent reads as offline; an `Err` is a failure of the whole pipeline. The
    /// result keeps the order of `user_ids`.
    pub async fn presence_online_among(
        &self,
        user_keys: &[String],
        user_ids: &[String],
        stale_before_ms: i64,
    ) -> Result<Vec<String>, RedisError> {
        if user_keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut pipe = redis::pipe();
        pipe.ignore_errors();
        for key in user_keys {
            pipe.cmd("ZRANGEBYSCORE")
                .arg(key)
                .arg(stale_before_ms)
                .arg("+inf")
                .arg("LIMIT")
                .arg(0)
                .arg(1);
        }
        let replies: Vec<redis::RedisResult<Vec<String>>> = self
            .run(async |mut c| pipe.query_async(&mut c).await)
            .await?;
        Ok(replies
            .into_iter()
            .zip(user_ids)
            .filter(|(reply, _)| reply.as_ref().is_ok_and(|members| !members.is_empty()))
            .map(|(_, user_id)| user_id.clone())
            .collect())
    }
}

/// A dedicated pub/sub connection (`SUBSCRIBE`).
///
/// Used for the authorization announcements (`authz:changed`, `orgsusp:changed`): auth-svc publishes there the
/// moment a holder's role, standing or ownership changes, and a gateway that only re-checked on a timer would
/// keep a revoked socket open until the next tick. Delivery is at-most-once and best effort by nature of
/// pub/sub, so the announcement is the FAST path and the periodic re-check stays the backstop; callers must
/// treat a dropped subscription as a reason to reconnect (and, if they need certainty, re-check).
pub struct Subscription {
    stream: std::pin::Pin<Box<dyn futures_util::Stream<Item = (String, String)> + Send>>,
}

impl Subscription {
    /// The next `(channel, payload)`; `None` when the connection ended.
    pub async fn next(&mut self) -> Option<(String, String)> {
        futures_util::StreamExt::next(&mut self.stream).await
    }
}

impl Redis {
    /// Open a pub/sub connection and subscribe to `channels`. Never reuses the command connection: a
    /// subscribed connection can do nothing else.
    pub async fn subscribe(&self, channels: &[&str]) -> Result<Subscription, RedisError> {
        let mut pubsub =
            tokio::time::timeout(self.cfg.connect_timeout, self.client.get_async_pubsub())
                .await
                .map_err(|_| RedisError::timeout("connect"))?
                .map_err(|e| RedisError::from_redis(&e))?;
        for channel in channels {
            pubsub
                .subscribe(*channel)
                .await
                .map_err(|e| RedisError::from_redis(&e))?;
        }
        let stream = futures_util::StreamExt::map(pubsub.into_on_message(), |message| {
            let payload: String = message.get_payload().unwrap_or_default();
            (message.get_channel_name().to_owned(), payload)
        });
        Ok(Subscription {
            stream: Box::pin(stream),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_url_guard_refuses_insecure_only_in_production() {
        let bad = "rediss://cache.example:6380/#insecure";
        assert!(refuse_insecure_url_in_env(bad, "production").is_err());
        assert!(refuse_insecure_url_in_env(bad, " Prod ").is_err());
        assert!(refuse_insecure_url_in_env(bad, "development").is_ok());
        assert!(refuse_insecure_url_in_env("rediss://cache.example:6380/", "production").is_ok());
        assert!(refuse_insecure_url_in_env("redis://cache.example:6379/", "production").is_ok());
    }

    fn cfg(url: &str) -> RedisConfig {
        RedisConfig::guard(url)
    }

    fn insecure() -> TlsOptions {
        TlsOptions {
            root_ca_pem: None,
            insecure: true,
        }
    }

    fn refusal(result: Result<Redis, RedisError>) -> Option<String> {
        result.err().map(|e| e.to_string())
    }

    /// F-5 regression: insecure verification is refused in production, whatever the spelling of TB_ENV.
    #[test]
    fn insecure_tls_is_refused_in_production() {
        for env in [
            "production",
            "prod",
            "PRODUCTION",
            "Prod",
            " production ",
            "\tprod\n",
        ] {
            let message = refusal(Redis::open_with_tls_in_env(
                cfg("rediss://redis.example:6380"),
                insecure(),
                env,
            ));
            let message = message.unwrap_or_else(|| panic!("TB_ENV={env:?} was not refused"));
            assert!(message.contains("not permitted"), "{message}");
            assert!(!message.contains("redis.example"), "{message}");
        }
    }

    /// Other values (including an unset variable) keep the previous behaviour: insecure still builds a client.
    #[test]
    fn insecure_tls_is_unchanged_outside_production() {
        for env in ["", "development", "dev", "staging", "test", "productionish", "prod-like"] {
            assert!(
                Redis::open_with_tls_in_env(cfg("rediss://redis.example:6380"), insecure(), env)
                    .is_ok(),
                "TB_ENV={env:?} must not be refused"
            );
        }
    }

    /// Verified TLS (no insecure flag, with or without a private CA) is never refused, in production too.
    #[test]
    fn verified_tls_and_plain_urls_are_not_refused_in_production() {
        let default = TlsOptions::default();
        assert!(
            Redis::open_with_tls_in_env(cfg("rediss://redis.example:6380"), default, "production")
                .is_ok()
        );
        assert!(
            Redis::open_with_tls_in_env(
                cfg("redis://redis.example:6379"),
                TlsOptions::default(),
                "prod"
            )
            .is_ok()
        );
    }

    /// The `#insecure` URL fragment is the same switch spelled in the URL; refused in production.
    #[test]
    fn insecure_url_fragment_is_refused_in_production() {
        let url = "rediss://redis.example:6380/#insecure";
        assert!(refusal(Redis::open_in_env(cfg(url), "production")).is_some());
        assert!(
            refusal(Redis::open_with_tls_in_env(
                cfg(url),
                TlsOptions::default(),
                "prod"
            ))
            .is_some()
        );
        assert!(Redis::open_in_env(cfg(url), "development").is_ok());
    }
}
