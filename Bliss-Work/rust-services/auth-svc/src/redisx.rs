//! The Redis commands auth-svc WRITES that `bliss-redis` does not provide (publish, script, SCAN, pipelines,
//! INCR/EXPIRE/TTL). A thin wrapper over the `redis` crate with the legacy client's limits (1 s connect and
//! command timeouts for the authz publisher; 250 ms for the rate limiter). Never connects at construction;
//! any failure drops the connection so the next call reconnects.
//!
//! docs/migration/rust/SERVICE_MIGRATIONS.md (section "auth-svc") asks for these commands to move into `bliss-redis`; until then this module is auth-svc's own.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use redis::aio::MultiplexedConnection;
use tokio::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct RxError(pub String);

pub struct Rx {
    client: redis::Client,
    timeout: Duration,
    conn: Mutex<Option<MultiplexedConnection>>,
}

/// `SET key value EX ttl` + script: `set-if-newer` from `authz_publish._SET_IF_NEWER`.
pub const SET_IF_NEWER: &str = "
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
";

impl Rx {
    pub fn open(url: &str, timeout: Duration) -> Result<Self, RxError> {
        bliss_redis::refuse_insecure_url_in_production(url).map_err(|e| RxError(e.to_string()))?;
        let client =
            redis::Client::open(url).map_err(|_| RxError("invalid redis URL".to_owned()))?;
        Ok(Self {
            client,
            timeout,
            conn: Mutex::new(None),
        })
    }

    async fn connection(&self) -> Result<MultiplexedConnection, RxError> {
        let mut guard = self.conn.lock().await;
        if let Some(c) = guard.as_ref() {
            return Ok(c.clone());
        }
        let config = redis::AsyncConnectionConfig::new()
            .set_connection_timeout(Some(self.timeout))
            .set_response_timeout(Some(self.timeout));
        let c = tokio::time::timeout(
            self.timeout,
            self.client
                .get_multiplexed_async_connection_with_config(&config),
        )
        .await
        .map_err(|_| RxError("redis connect timed out".to_owned()))?
        .map_err(|e| RxError(e.to_string()))?;
        *guard = Some(c.clone());
        Ok(c)
    }

    async fn run<T>(
        &self,
        f: impl AsyncFnOnce(MultiplexedConnection) -> redis::RedisResult<T>,
    ) -> Result<T, RxError> {
        let conn = self.connection().await?;
        let outcome = tokio::time::timeout(self.timeout, f(conn)).await;
        match outcome {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => {
                *self.conn.lock().await = None;
                Err(RxError(e.to_string()))
            }
            Err(_) => {
                *self.conn.lock().await = None;
                Err(RxError("redis command timed out".to_owned()))
            }
        }
    }

    pub async fn set_ex(&self, key: &str, value: &str, ttl_seconds: u64) -> Result<(), RxError> {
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

    /// `SET key "1" EX ttl` for many keys in one non-transactional pipeline.
    pub async fn set_many_ex(
        &self,
        keys: &[String],
        value: &str,
        ttl_seconds: u64,
    ) -> Result<(), RxError> {
        if keys.is_empty() {
            return Ok(());
        }
        self.run(async |mut c| {
            let mut pipe = redis::pipe();
            for key in keys {
                pipe.cmd("SET")
                    .arg(key)
                    .arg(value)
                    .arg("EX")
                    .arg(ttl_seconds)
                    .ignore();
            }
            pipe.query_async::<()>(&mut c).await
        })
        .await
    }

    /// Run the set-if-newer script for `(key, version)` pairs.
    pub async fn set_if_newer(
        &self,
        entries: &[(String, i64)],
        ttl_seconds: u64,
    ) -> Result<(), RxError> {
        if entries.is_empty() {
            return Ok(());
        }
        self.run(async |mut c| {
            let script = redis::Script::new(SET_IF_NEWER);
            let mut invocation = script.prepare_invoke();
            for (key, _) in entries {
                invocation.key(key);
            }
            invocation.arg(ttl_seconds);
            for (_, version) in entries {
                invocation.arg(*version);
            }
            invocation.invoke_async::<i64>(&mut c).await
        })
        .await
        .map(|_| ())
    }

    pub async fn publish_many(&self, messages: &[(String, String)]) -> Result<(), RxError> {
        if messages.is_empty() {
            return Ok(());
        }
        self.run(async |mut c| {
            let mut pipe = redis::pipe();
            for (channel, payload) in messages {
                pipe.cmd("PUBLISH").arg(channel).arg(payload).ignore();
            }
            pipe.query_async::<()>(&mut c).await
        })
        .await
    }

    /// `DEL key` + `PUBLISH channel payload` pairs in one pipeline.
    pub async fn del_and_publish(&self, items: &[(String, String, String)]) -> Result<(), RxError> {
        if items.is_empty() {
            return Ok(());
        }
        self.run(async |mut c| {
            let mut pipe = redis::pipe();
            for (key, channel, payload) in items {
                pipe.cmd("DEL").arg(key).ignore();
                pipe.cmd("PUBLISH").arg(channel).arg(payload).ignore();
            }
            pipe.query_async::<()>(&mut c).await
        })
        .await
    }

    /// `SCAN MATCH pattern COUNT n`, all pages.
    pub async fn scan(&self, pattern: &str, count: usize) -> Result<Vec<String>, RxError> {
        self.run(async |mut c| {
            let mut cursor: u64 = 0;
            let mut out: Vec<String> = Vec::new();
            loop {
                let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
                    .arg(cursor)
                    .arg("MATCH")
                    .arg(pattern)
                    .arg("COUNT")
                    .arg(count)
                    .query_async(&mut c)
                    .await?;
                out.extend(keys);
                if next == 0 {
                    break;
                }
                cursor = next;
            }
            Ok(out)
        })
        .await
    }

    pub async fn incr(&self, key: &str) -> Result<i64, RxError> {
        self.run(async |mut c| redis::cmd("INCR").arg(key).query_async::<i64>(&mut c).await)
            .await
    }

    pub async fn expire(&self, key: &str, seconds: i64) -> Result<(), RxError> {
        self.run(async |mut c| {
            redis::cmd("EXPIRE")
                .arg(key)
                .arg(seconds)
                .query_async::<i64>(&mut c)
                .await
        })
        .await
        .map(|_| ())
    }

    pub async fn ttl(&self, key: &str) -> Result<i64, RxError> {
        self.run(async |mut c| redis::cmd("TTL").arg(key).query_async::<i64>(&mut c).await)
            .await
    }

    pub async fn get(&self, key: &str) -> Result<Option<String>, RxError> {
        self.run(async |mut c| {
            redis::cmd("GET")
                .arg(key)
                .query_async::<Option<String>>(&mut c)
                .await
        })
        .await
    }

    pub async fn del(&self, key: &str) -> Result<(), RxError> {
        self.run(async |mut c| redis::cmd("DEL").arg(key).query_async::<i64>(&mut c).await)
            .await
            .map(|_| ())
    }
}

/// Hash + script commands used by the CAPTCHA store (`captcha:<id>` hash with fields `h` = SHA-256, `a` = attempts).
impl Rx {
    pub async fn hset_hash_attempts_expire(
        &self,
        key: &str,
        hash: &[u8],
        attempts: i64,
        ttl_seconds: i64,
    ) -> Result<(), RxError> {
        self.run(async |mut c| {
            let mut pipe = redis::pipe();
            pipe.cmd("HSET")
                .arg(key)
                .arg("h")
                .arg(hash)
                .arg("a")
                .arg(attempts)
                .ignore();
            pipe.cmd("EXPIRE").arg(key).arg(ttl_seconds).ignore();
            pipe.query_async::<()>(&mut c).await
        })
        .await
    }

    /// `HGETALL` as `(h, a)`; `None` when the hash is absent.
    pub async fn hget_hash_attempts(&self, key: &str) -> Result<Option<(Vec<u8>, i64)>, RxError> {
        self.run(async |mut c| {
            let map: std::collections::HashMap<String, Vec<u8>> =
                redis::cmd("HGETALL").arg(key).query_async(&mut c).await?;
            let Some(h) = map.get("h") else {
                return Ok(None);
            };
            let attempts = map
                .get("a")
                .and_then(|a| String::from_utf8_lossy(a).parse::<i64>().ok())
                .unwrap_or(0);
            Ok(Some((h.clone(), attempts)))
        })
        .await
    }

    pub async fn hincr_attempts(&self, key: &str) -> Result<i64, RxError> {
        self.run(async |mut c| {
            redis::cmd("HINCRBY")
                .arg(key)
                .arg("a")
                .arg(1)
                .query_async::<i64>(&mut c)
                .await
        })
        .await
    }

    /// `EVAL script 1 key arg1 arg2` returning an integer.
    pub async fn eval_int(
        &self,
        script: &str,
        key: &str,
        arg_bytes: &[u8],
        arg_int: i64,
    ) -> Result<i64, RxError> {
        self.run(async |mut c| {
            let script = redis::Script::new(script);
            script
                .key(key)
                .arg(arg_bytes)
                .arg(arg_int)
                .invoke_async::<i64>(&mut c)
                .await
        })
        .await
    }
}
