//! Capture a service's real behaviour as golden exchange files.
//!
//! A [`Scenario`] describes one request precisely. [`capture`] sends it over a raw
//! TCP connection to a running service and records what came back as a
//! [`response_diff::Exchange`], which `response-diff` and the parity runner consume.
//!
//! Safety: this tool sends whatever a scenario says to whatever URL it is given.
//! Pointing it at a production service with a mutating scenario mutates production.
//! Run it against an isolated stack (see `docs/migration/rust/`).

pub mod scenario;
pub mod wire;

use std::time::Duration;

use response_diff::model::{Body, Exchange, Header, RecordedRequest, RecordedResponse};

pub use scenario::{Scenario, ScenarioError};
pub use wire::{WireError, WireResponse};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error(transparent)]
    Scenario(#[from] ScenarioError),
    #[error("scenario `{scenario}` against {base}: {source}")]
    Wire {
        scenario: String,
        base: String,
        source: WireError,
    },
    #[error("unsupported base URL `{0}`: only http://host:port is supported")]
    BaseUrl(String),
}

/// `http://host:port[/]` -> `host:port`.
pub fn authority(base: &str) -> Result<String, CaptureError> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| CaptureError::BaseUrl(base.to_owned()))?;
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() || rest.contains('/') {
        return Err(CaptureError::BaseUrl(base.to_owned()));
    }
    Ok(rest.to_owned())
}

/// Build the exact request head and the request line / headers to record.
fn build_head(s: &Scenario, host: &str, body_len: usize) -> (Vec<u8>, String, String, Vec<Header>) {
    if let Some(raw) = &s.request.raw_head {
        let mut lines = raw.split("\r\n");
        let first = lines.next().unwrap_or_default();
        let mut parts = first.splitn(3, ' ');
        let method = parts.next().unwrap_or_default().to_owned();
        let target = parts.next().unwrap_or_default().to_owned();
        let headers = lines
            .filter(|l| !l.is_empty())
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| Header::new(n.trim(), v.trim()))
            .collect();
        return (raw.clone().into_bytes(), method, target, headers);
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    if !s
        .request
        .headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("host"))
    {
        headers.push(("Host".into(), host.to_owned()));
    }
    for (n, v) in &s.request.headers {
        let v = if n.eq_ignore_ascii_case("content-length") && v == "auto" {
            body_len.to_string()
        } else {
            v.clone()
        };
        headers.push((n.clone(), v));
    }
    let mut head = format!("{} {} HTTP/1.1\r\n", s.request.method, s.request.target);
    for (n, v) in &headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let recorded = headers.iter().map(|(n, v)| Header::new(n, v)).collect();
    (
        head.into_bytes(),
        s.request.method.clone(),
        s.request.target.clone(),
        recorded,
    )
}

/// Run one scenario against `base_url` and record the exchange (unredacted).
pub async fn capture(
    s: &Scenario,
    base_url: &str,
    implementation: &str,
    timeout: Duration,
) -> Result<Exchange, CaptureError> {
    let addr = authority(base_url)?;
    let body = s.body_bytes()?;
    let (head, method, target, req_headers) = build_head(s, &addr, body.len());
    let sent_body = if s.request.send_body {
        body.clone()
    } else {
        Vec::new()
    };

    let resp = wire::exchange(
        &addr,
        head,
        body,
        s.request.send_body,
        method.eq_ignore_ascii_case("HEAD"),
        timeout,
    )
    .await
    .map_err(|source| CaptureError::Wire {
        scenario: s.name.clone(),
        base: base_url.to_owned(),
        source,
    })?;

    Ok(Exchange {
        scenario: s.name.clone(),
        implementation: implementation.to_owned(),
        redactions: vec![],
        request: RecordedRequest {
            method,
            target,
            headers: req_headers,
            body: Body::from_bytes(&sent_body),
        },
        response: RecordedResponse {
            status: resp.status,
            reason: resp.reason,
            headers: resp
                .headers
                .iter()
                .map(|(n, v)| Header::new(n, v))
                .collect(),
            body: Body::from_bytes(&resp.body),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenario(json: &str) -> Scenario {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn authority_accepts_http_only() {
        assert_eq!(
            authority("http://127.0.0.1:9000/").unwrap(),
            "127.0.0.1:9000"
        );
        assert!(authority("https://x:1").is_err());
        assert!(authority("http://x:1/path").is_err());
        assert!(authority("x:1").is_err());
    }

    #[test]
    fn content_length_auto_and_host_are_filled_in() {
        let s = scenario(
            r#"{"name":"a","request":{"method":"POST","target":"/c?k=1","headers":[["Content-Length","auto"],["X-Y","z"]],"body":{"text":"hello"}}}"#,
        );
        let (head, method, target, headers) = build_head(&s, "h:1", 5);
        assert_eq!(
            String::from_utf8(head).unwrap(),
            "POST /c?k=1 HTTP/1.1\r\nHost: h:1\r\nContent-Length: 5\r\nX-Y: z\r\n\r\n"
        );
        assert_eq!((method.as_str(), target.as_str()), ("POST", "/c?k=1"));
        assert_eq!(headers[1], Header::new("content-length", "5"));
    }

    #[test]
    fn explicit_framing_is_never_second_guessed() {
        // No Content-Length header requested -> none is added, even with a body.
        let s = scenario(r#"{"name":"a","request":{"method":"POST","body":{"text":"x"}}}"#);
        let (head, ..) = build_head(&s, "h:1", 1);
        assert!(
            !String::from_utf8(head)
                .unwrap()
                .to_ascii_lowercase()
                .contains("content-length")
        );
        // A malformed length is passed through verbatim.
        let s = scenario(r#"{"name":"a","request":{"headers":[["Content-Length","abc"]]}}"#);
        assert!(
            String::from_utf8(build_head(&s, "h:1", 0).0)
                .unwrap()
                .contains("Content-Length: abc\r\n")
        );
    }

    #[test]
    fn raw_head_is_sent_verbatim_and_parsed_for_the_record() {
        let s = scenario(
            r#"{"name":"a","request":{"raw_head":"POST /convert?kind=docx HTTP/1.1\r\nHost: x\r\nContent-Length: +5\r\n\r\n"}}"#,
        );
        let (head, method, target, headers) = build_head(&s, "h:1", 0);
        assert!(
            head.starts_with(b"POST /convert?kind=docx HTTP/1.1\r\n")
                && head.ends_with(b"\r\n\r\n")
        );
        assert_eq!(
            (method.as_str(), target.as_str()),
            ("POST", "/convert?kind=docx")
        );
        assert_eq!(headers[1], Header::new("content-length", "+5"));
    }

    #[tokio::test]
    async fn captures_a_full_exchange_from_a_live_socket() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).await.unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).starts_with("POST /e HTTP/1.1\r\n"));
            s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\npong",
            )
            .await
            .unwrap();
        });
        let s = scenario(
            r#"{"name":"echo","request":{"method":"POST","target":"/e","headers":[["Content-Length","auto"]],"body":{"text":"ping"}}}"#,
        );
        let ex = capture(
            &s,
            &format!("http://{addr}"),
            "test-impl",
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(ex.implementation, "test-impl");
        assert_eq!(ex.response.status, 200);
        assert_eq!(ex.response.body.bytes().unwrap().unwrap(), b"pong");
        assert_eq!(ex.request.body.len, 4);
        assert_eq!(
            ex.response.header_values("content-type"),
            vec!["text/plain"]
        );
    }
}
