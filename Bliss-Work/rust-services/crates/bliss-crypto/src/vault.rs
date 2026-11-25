//! Production KEK: HashiCorp Vault Transit. The master key never leaves Vault; the
//! wrapped DEK stored in `org_keys` is Vault's self-describing `vault:vN:...`
//! ciphertext string, so a Vault-side key rotation is transparent on decrypt.
//!
//! Behaviour follows the Python provider, with the error classification of the Go one
//! (which the design names as the more mature): failures to REACH the key service are
//! `unavailable` (retry), a rejected ciphertext is permanent.
//!
//! Hardening carried over: a 5 s bound on every call, a small connection pool (an
//! unbounded pool against a slow KEK service turns a Vault slowdown into a
//! connection storm that takes unrelated traffic down with it), no redirects
//! followed, and the token is marked sensitive and never appears in any error.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::HeaderValue;
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::error::CryptoError;
use crate::kek::KekProvider;
use crate::key::Dek;

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 10;
const MAX_KEEPALIVE: usize = 5;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub struct VaultTransitKekProvider {
    key: String,
    addr: String,
    token: HeaderValue,
    version: i64,
    client: reqwest::Client,
    /// The bulkhead: at most MAX_CONNECTIONS calls in flight to Vault.
    bulkhead: Semaphore,
    timeout: Duration,
}

impl std::fmt::Debug for VaultTransitKekProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VaultTransitKekProvider(<redacted>)")
    }
}

impl VaultTransitKekProvider {
    /// Same validation, in the same order, with the same messages as the Python
    /// `KMSKEKProvider` constructor.
    pub fn new(
        backend: &str,
        key_id: &str,
        vault_addr: &str,
        vault_token: &str,
        version: i64,
    ) -> Result<Self, CryptoError> {
        Self::with_limits(
            backend,
            key_id,
            vault_addr,
            vault_token,
            version,
            TIMEOUT,
            MAX_CONNECTIONS,
        )
    }

    pub(crate) fn with_limits(
        backend: &str,
        key_id: &str,
        vault_addr: &str,
        vault_token: &str,
        version: i64,
        timeout: Duration,
        max_connections: usize,
    ) -> Result<Self, CryptoError> {
        if key_id.is_empty() {
            return Err(CryptoError::Config(
                "DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms".into(),
            ));
        }
        if backend != "vault-transit" {
            return Err(CryptoError::Config(format!(
                "KMS backend '{backend}' not wired \u{2014} use vault-transit (or implement aws-kms/gcp-kms)"
            )));
        }
        if vault_addr.is_empty() || vault_token.is_empty() {
            return Err(CryptoError::Config(
                "VAULT_ADDR and VAULT_TOKEN are required for vault-transit".into(),
            ));
        }
        let mut token = HeaderValue::from_str(vault_token)
            .map_err(|_| CryptoError::Config("VAULT_TOKEN is not a valid header value".into()))?;
        token.set_sensitive(true);
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .pool_max_idle_per_host(MAX_KEEPALIVE)
            .redirect(Policy::none())
            .build()
            .map_err(|_| CryptoError::Config("cannot build the Vault HTTP client".into()))?;
        Ok(Self {
            key: key_id.to_owned(),
            addr: vault_addr.trim_end_matches('/').to_owned(),
            token,
            version,
            client,
            bulkhead: Semaphore::new(max_connections),
            timeout,
        })
    }

    fn unavailable(op: &'static str, status: Option<u16>) -> CryptoError {
        CryptoError::Kms {
            op,
            status,
            unavailable: true,
        }
    }

    fn permanent(op: &'static str, status: Option<u16>) -> CryptoError {
        CryptoError::Kms {
            op,
            status,
            unavailable: false,
        }
    }

    /// 5xx and 429 (overloaded, sealed, standby) and 401/403/404 (token, policy or key
    /// path misconfiguration - affects every request, fixed by an operator) mean the
    /// SERVICE is wrong; a 400 is Vault rejecting this one ciphertext and is permanent.
    fn status_is_unavailable(code: u16) -> bool {
        code >= 500 || matches!(code, 429 | 401 | 403 | 404)
    }

    /// One Transit call, returning the response's `data` object.
    async fn transit(&self, op: &'static str, payload: Value) -> Result<Value, CryptoError> {
        let _permit = match tokio::time::timeout(self.timeout, self.bulkhead.acquire()).await {
            Ok(Ok(p)) => p,
            _ => return Err(Self::unavailable(op, None)),
        };
        let url = format!("{}/v1/transit/{}/{}", self.addr, op, self.key);
        let mut resp = self
            .client
            .post(url)
            .header("X-Vault-Token", self.token.clone())
            .json(&payload)
            .send()
            .await
            .map_err(|_| Self::unavailable(op, None))?; // the error's own text carries the Vault URL
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            return Err(if Self::status_is_unavailable(status) {
                Self::unavailable(op, Some(status))
            } else {
                Self::permanent(op, Some(status))
            });
        }
        // Bounded read: a 2xx whose body cannot be read is a connection cut mid-response.
        let mut body = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(c)) => {
                    body.extend_from_slice(&c);
                    if body.len() > MAX_RESPONSE_BYTES {
                        return Err(Self::unavailable(op, None));
                    }
                }
                Ok(None) => break,
                Err(_) => return Err(Self::unavailable(op, None)),
            }
        }
        let mut parsed: Value =
            serde_json::from_slice(&body).map_err(|_| Self::unavailable(op, None))?;
        match parsed.get_mut("data").map(Value::take) {
            Some(d @ Value::Object(_)) => Ok(d),
            _ => Err(Self::permanent(op, None)),
        }
    }
}

impl KekProvider for VaultTransitKekProvider {
    async fn wrap(&self, _org_id: &str, dek: &Dek) -> Result<(Vec<u8>, i64), CryptoError> {
        let data = self
            .transit(
                "encrypt",
                json!({ "plaintext": STANDARD.encode(dek.as_bytes()) }),
            )
            .await?;
        match data.get("ciphertext").and_then(Value::as_str) {
            Some(ct) if !ct.is_empty() => Ok((ct.as_bytes().to_vec(), self.version)),
            _ => Err(Self::permanent("encrypt", None)),
        }
    }

    async fn unwrap(
        &self,
        _org_id: &str,
        wrapped: &[u8],
        _version: i64,
    ) -> Result<Dek, CryptoError> {
        let ct = std::str::from_utf8(wrapped).map_err(|_| CryptoError::UnwrapFailed)?;
        let data = self.transit("decrypt", json!({ "ciphertext": ct })).await?;
        let b64 = data
            .get("plaintext")
            .and_then(Value::as_str)
            .ok_or_else(|| Self::permanent("decrypt", None))?;
        let raw = zeroize::Zeroizing::new(
            STANDARD
                .decode(b64)
                .map_err(|_| CryptoError::UnwrapFailed)?,
        );
        Dek::from_slice(&raw).ok_or(CryptoError::UnwrapFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// What the mock saw, and how it answers.
    type Handler = Arc<dyn Fn(&str, &str, &str) -> (u16, String) + Send + Sync>; // (path, token, body) -> (status, json)

    struct Mock {
        addr: String,
        requests: Arc<AtomicUsize>,
        max_concurrent: Arc<AtomicUsize>,
    }

    /// A one-request-per-connection HTTP/1.1 mock of Vault. `delay` holds each request open.
    async fn mock(handler: Handler, delay: Duration) -> Mock {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let (requests, max_concurrent, current) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        let (rq, mc, cur) = (requests.clone(), max_concurrent.clone(), current.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                let (handler, rq, mc, cur) = (handler.clone(), rq.clone(), mc.clone(), cur.clone());
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let head_end = loop {
                        let n = s.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                    let len: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    while buf.len() < head_end + len {
                        let n = s.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    rq.fetch_add(1, Ordering::SeqCst);
                    let now = cur.fetch_add(1, Ordering::SeqCst) + 1;
                    mc.fetch_max(now, Ordering::SeqCst);
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_owned();
                    let token = head
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("x-vault-token: ")
                                .or_else(|| l.strip_prefix("X-Vault-Token: "))
                        })
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    let body = String::from_utf8_lossy(&buf[head_end..head_end + len]).into_owned();
                    tokio::time::sleep(delay).await;
                    let (status, out) = handler(&path, &token, &body);
                    cur.fetch_sub(1, Ordering::SeqCst);
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                        out.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        Mock {
            addr,
            requests,
            max_concurrent,
        }
    }

    fn provider(addr: &str) -> VaultTransitKekProvider {
        VaultTransitKekProvider::new(
            "vault-transit",
            "tenant-key",
            &format!("{addr}/"),
            "s3cr3t-token",
            3,
        )
        .unwrap()
    }

    fn ok_wrap() -> Handler {
        Arc::new(|path, token, body| {
            assert_eq!(path, "/v1/transit/encrypt/tenant-key");
            assert_eq!(token, "s3cr3t-token");
            let v: Value = serde_json::from_str(body).unwrap();
            assert_eq!(
                STANDARD
                    .decode(v["plaintext"].as_str().unwrap())
                    .unwrap()
                    .len(),
                32
            );
            (
                200,
                json!({"data": {"ciphertext": "vault:v1:abcDEF=="}}).to_string(),
            )
        })
    }

    #[tokio::test]
    async fn wrap_sends_the_documented_request_and_returns_vaults_ciphertext() {
        let m = mock(ok_wrap(), Duration::ZERO).await;
        let (wrapped, version) = provider(&m.addr)
            .wrap("org", &Dek::generate().unwrap())
            .await
            .unwrap();
        assert_eq!(
            (wrapped.as_slice(), version),
            (b"vault:v1:abcDEF==".as_slice(), 3)
        );
    }

    #[tokio::test]
    async fn unwrap_returns_the_dek_and_passes_the_ciphertext_verbatim() {
        let dek = Dek::from_slice(&[0x42; 32]).unwrap();
        let reply = json!({"data": {"plaintext": STANDARD.encode(dek.as_bytes())}}).to_string();
        let m = mock(
            Arc::new(move |path, _t, body| {
                assert_eq!(path, "/v1/transit/decrypt/tenant-key");
                assert_eq!(
                    serde_json::from_str::<Value>(body).unwrap(),
                    json!({"ciphertext": "vault:v2:xyz"})
                );
                (200, reply.clone())
            }),
            Duration::ZERO,
        )
        .await;
        let got = provider(&m.addr)
            .unwrap_dek_for_test(b"vault:v2:xyz")
            .await
            .unwrap();
        assert_eq!(got.as_bytes(), dek.as_bytes());
    }

    impl VaultTransitKekProvider {
        async fn unwrap_dek_for_test(&self, wrapped: &[u8]) -> Result<Dek, CryptoError> {
            KekProvider::unwrap(self, "org", wrapped, 1).await
        }
    }

    #[tokio::test]
    async fn status_codes_split_into_retry_later_and_never() {
        for (status, unavailable) in [
            (400u16, false),
            (200 + 202, false),
            (500, true),
            (502, true),
            (503, true),
            (429, true),
            (401, true),
            (403, true),
            (404, true),
            (302, false),
        ] {
            let m = mock(
                Arc::new(move |_, _, _| (status, "{}".into())),
                Duration::ZERO,
            )
            .await;
            let e = provider(&m.addr)
                .wrap("o", &Dek::generate().unwrap())
                .await
                .unwrap_err();
            assert_eq!(e.is_unavailable(), unavailable, "status {status}: {e}");
            assert_eq!(
                e.to_string(),
                format!("vault transit/encrypt failed status {status}")
            );
        }
    }

    #[tokio::test]
    async fn an_unreachable_vault_is_unavailable_and_the_error_leaks_nothing() {
        let p = VaultTransitKekProvider::new(
            "vault-transit",
            "k",
            "http://127.0.0.1:1",
            "TOKEN-VALUE",
            1,
        )
        .unwrap();
        let e = p.wrap("o", &Dek::generate().unwrap()).await.unwrap_err();
        assert!(e.is_unavailable());
        let text = format!("{e} {e:?}");
        assert!(
            !text.contains("127.0.0.1") && !text.contains("TOKEN-VALUE"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_hung_vault_is_cut_off_at_the_timeout() {
        let m = mock(ok_wrap(), Duration::from_secs(30)).await;
        let p = VaultTransitKekProvider::with_limits(
            "vault-transit",
            "tenant-key",
            &m.addr,
            "s3cr3t-token",
            1,
            Duration::from_millis(300),
            10,
        )
        .unwrap();
        let t = std::time::Instant::now();
        let e = p.wrap("o", &Dek::generate().unwrap()).await.unwrap_err();
        assert!(
            e.is_unavailable() && t.elapsed() < Duration::from_secs(5),
            "{e} after {:?}",
            t.elapsed()
        );
    }

    #[tokio::test]
    async fn malformed_replies_fail_closed() {
        // (body, expect unavailable?) for a 200 reply to wrap
        for (body, unavailable) in [
            ("not json", true),
            ("", true),
            ("{}", false),
            ("{\"data\": 5}", false),
            ("{\"data\": {}}", false),
            ("{\"data\": {\"ciphertext\": \"\"}}", false),
        ] {
            let b = body.to_owned();
            let m = mock(Arc::new(move |_, _, _| (200, b.clone())), Duration::ZERO).await;
            let e = provider(&m.addr)
                .wrap("o", &Dek::generate().unwrap())
                .await
                .unwrap_err();
            assert_eq!(e.is_unavailable(), unavailable, "{body:?}: {e}");
        }
        // unwrap: bad base64, and a plaintext that is not exactly 32 bytes
        for pt in [
            "!!!not base64!!!".to_owned(),
            STANDARD.encode([1u8; 16]),
            STANDARD.encode([1u8; 33]),
            String::new(),
        ] {
            let m = mock(
                Arc::new(move |_, _, _| {
                    (200, json!({"data": {"plaintext": pt.clone()}}).to_string())
                }),
                Duration::ZERO,
            )
            .await;
            assert_eq!(
                provider(&m.addr)
                    .unwrap_dek_for_test(b"vault:v1:x")
                    .await
                    .unwrap_err(),
                CryptoError::UnwrapFailed
            );
        }
        let m = mock(
            Arc::new(|_, _, _| (200, json!({"data": {}}).to_string())),
            Duration::ZERO,
        )
        .await;
        assert!(
            provider(&m.addr)
                .unwrap_dek_for_test(b"vault:v1:x")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn redirects_are_never_followed() {
        let target = mock(
            Arc::new(|_, _, _| (200, json!({"data": {"ciphertext": "stolen"}}).to_string())),
            Duration::ZERO,
        )
        .await;
        let t = target.addr.clone();
        let m = mock(
            Arc::new(move |_, _, _| (302, format!("{{\"Location\":\"{t}\"}}"))),
            Duration::ZERO,
        )
        .await;
        let e = provider(&m.addr)
            .wrap("o", &Dek::generate().unwrap())
            .await
            .unwrap_err();
        assert!(!e.is_unavailable());
        assert_eq!(
            target.requests.load(Ordering::SeqCst),
            0,
            "the redirect target must never be contacted (the token would go with it)"
        );
    }

    #[tokio::test]
    async fn the_bulkhead_caps_concurrent_calls_to_vault() {
        let m = mock(ok_wrap(), Duration::from_millis(150)).await;
        let p = Arc::new(
            VaultTransitKekProvider::with_limits(
                "vault-transit",
                "tenant-key",
                &m.addr,
                "s3cr3t-token",
                1,
                Duration::from_secs(20),
                4,
            )
            .unwrap(),
        );
        let tasks: Vec<_> = (0..16)
            .map(|_| {
                let p = p.clone();
                tokio::spawn(async move { p.wrap("o", &Dek::generate().unwrap()).await })
            })
            .collect();
        for t in tasks {
            t.await.unwrap().unwrap();
        }
        assert_eq!(m.requests.load(Ordering::SeqCst), 16);
        assert!(
            m.max_concurrent.load(Ordering::SeqCst) <= 4,
            "saw {} concurrent calls",
            m.max_concurrent.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn construction_validates_in_the_legacy_order_with_the_legacy_messages() {
        let cfg = |b: &str, k: &str, a: &str, t: &str| {
            VaultTransitKekProvider::new(b, k, a, t, 1)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            cfg("vault-transit", "", "http://v", "t"),
            "DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms"
        );
        assert_eq!(
            cfg("aws-kms", "k", "http://v", "t"),
            "KMS backend 'aws-kms' not wired \u{2014} use vault-transit (or implement aws-kms/gcp-kms)"
        );
        assert_eq!(
            cfg("vault-transit", "k", "", "t"),
            "VAULT_ADDR and VAULT_TOKEN are required for vault-transit"
        );
        assert_eq!(
            cfg("vault-transit", "k", "http://v", ""),
            "VAULT_ADDR and VAULT_TOKEN are required for vault-transit"
        );
        // the key check comes first, even when the backend is also wrong
        assert_eq!(
            cfg("aws-kms", "", "", ""),
            "DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms"
        );
        assert_eq!(
            format!(
                "{:?}",
                VaultTransitKekProvider::new("vault-transit", "k", "http://v", "tok", 1).unwrap()
            ),
            "VaultTransitKekProvider(<redacted>)"
        );
    }
}
