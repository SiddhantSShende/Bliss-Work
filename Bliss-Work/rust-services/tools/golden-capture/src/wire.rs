//! A deliberately dumb HTTP/1.1 client over a raw TCP stream.
//!
//! It sends exactly the bytes it is told to and reports exactly what came back, so
//! malformed framing (a bad `Content-Length`, no length at all, a body that is
//! never sent) reaches the server unmodified. It also reads the response while the
//! request is still being written, because a server may legitimately answer (and
//! close) before consuming an oversized body.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("connecting to {addr}: {source}")]
    Connect {
        addr: String,
        source: std::io::Error,
    },
    #[error("no complete response within {0:?}")]
    Timeout(Duration),
    #[error("connection closed before a response head arrived")]
    NoResponse,
    #[error("malformed response: {0}")]
    Malformed(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct WireResponse {
    pub status: u16,
    pub reason: String,
    /// Names as received (not yet lower-cased), in order.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 512 * 1024 * 1024;

/// Send `head` then (if `send_body`) `body`, and read one response.
pub async fn exchange(
    addr: &str,
    head: Vec<u8>,
    body: Vec<u8>,
    send_body: bool,
    head_only_response: bool,
    timeout: Duration,
) -> Result<WireResponse, WireError> {
    let work = async {
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|source| WireError::Connect {
                addr: addr.to_owned(),
                source,
            })?;
        stream.set_nodelay(true)?;
        let (mut rd, mut wr) = stream.into_split();

        // Keep the write half open until the response is complete: closing it
        // early would look to the server like an aborted upload.
        let writer = tokio::spawn(async move {
            wr.write_all(&head).await?;
            if send_body && !body.is_empty() {
                wr.write_all(&body).await?;
            }
            wr.flush().await?;
            Ok::<_, std::io::Error>(wr)
        });

        let result = read_response(&mut rd, head_only_response).await;
        writer.abort();
        result
    };
    tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| WireError::Timeout(timeout))?
}

async fn read_response(
    rd: &mut (impl AsyncReadExt + Unpin),
    head_only: bool,
) -> Result<WireResponse, WireError> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 16 * 1024];

    // 1. The response head.
    let (status, reason, headers, head_len) = loop {
        let mut raw = [httparse::EMPTY_HEADER; 128];
        let mut resp = httparse::Response::new(&mut raw);
        match resp
            .parse(&buf)
            .map_err(|e| WireError::Malformed(e.to_string()))?
        {
            httparse::Status::Complete(n) => {
                let headers = resp
                    .headers
                    .iter()
                    .map(|h| {
                        (
                            h.name.to_owned(),
                            String::from_utf8_lossy(h.value).into_owned(),
                        )
                    })
                    .collect::<Vec<_>>();
                break (
                    resp.code.unwrap_or(0),
                    resp.reason.unwrap_or("").to_owned(),
                    headers,
                    n,
                );
            }
            httparse::Status::Partial => {
                if buf.len() > MAX_HEAD {
                    return Err(WireError::Malformed("response head too large".into()));
                }
                let n = rd.read(&mut chunk).await?;
                if n == 0 {
                    return Err(WireError::NoResponse);
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        }
    };
    let mut body: Vec<u8> = buf.split_off(head_len);

    // 2. The body, framed the way the head says.
    let header = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let no_body = head_only || status / 100 == 1 || status == 204 || status == 304;
    if no_body {
        body.clear();
    } else if header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        body = read_chunked(rd, body).await?;
    } else if let Some(len) = header("content-length") {
        let len: usize = len
            .trim()
            .parse()
            .map_err(|_| WireError::Malformed(format!("bad Content-Length {len:?}")))?;
        if len > MAX_BODY {
            return Err(WireError::Malformed("response body too large".into()));
        }
        while body.len() < len {
            let n = rd.read(&mut chunk).await?;
            if n == 0 {
                return Err(WireError::Malformed(format!(
                    "body truncated at {} of {len} bytes",
                    body.len()
                )));
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(len);
    } else {
        loop {
            let n = rd.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
            if body.len() > MAX_BODY {
                return Err(WireError::Malformed("response body too large".into()));
            }
        }
    }
    Ok(WireResponse {
        status,
        reason,
        headers,
        body,
    })
}

async fn read_chunked(
    rd: &mut (impl AsyncReadExt + Unpin),
    mut pending: Vec<u8>,
) -> Result<Vec<u8>, WireError> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        match httparse::parse_chunk_size(&pending)
            .map_err(|_| WireError::Malformed("bad chunk size".into()))?
        {
            httparse::Status::Complete((used, size)) => {
                let size = size as usize;
                if size == 0 {
                    return Ok(out);
                }
                while pending.len() < used + size + 2 {
                    let n = rd.read(&mut chunk).await?;
                    if n == 0 {
                        return Err(WireError::Malformed("chunked body truncated".into()));
                    }
                    pending.extend_from_slice(&chunk[..n]);
                }
                out.extend_from_slice(&pending[used..used + size]);
                pending.drain(..used + size + 2);
            }
            httparse::Status::Partial => {
                let n = rd.read(&mut chunk).await?;
                if n == 0 {
                    return Err(WireError::Malformed("chunked body truncated".into()));
                }
                pending.extend_from_slice(&chunk[..n]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// Serve one canned byte string to the first client, after reading its request head.
    async fn serve_once(reply: &'static [u8], close_early: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            s.write_all(reply).await.unwrap();
            if close_early {
                drop(s);
            } else {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
        addr
    }

    async fn get(addr: &str) -> Result<WireResponse, WireError> {
        exchange(
            addr,
            b"GET / HTTP/1.1\r\nHost: x\r\n\r\n".to_vec(),
            vec![],
            true,
            false,
            Duration::from_secs(5),
        )
        .await
    }

    #[tokio::test]
    async fn reads_a_content_length_body_without_waiting_for_close() {
        let addr = serve_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX-A: b\r\n\r\nok",
            false,
        )
        .await;
        let r = get(&addr).await.unwrap();
        assert_eq!(
            (r.status, r.reason.as_str(), r.body.as_slice()),
            (200, "OK", b"ok".as_slice())
        );
        assert_eq!(r.headers[1], ("X-A".to_owned(), "b".to_owned()));
    }

    #[tokio::test]
    async fn reads_a_chunked_body() {
        let addr = serve_once(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n", false).await;
        assert_eq!(get(&addr).await.unwrap().body, b"abcde");
    }

    #[tokio::test]
    async fn reads_to_eof_when_unframed() {
        let addr = serve_once(b"HTTP/1.1 200 OK\r\n\r\nrest-of-stream", true).await;
        assert_eq!(get(&addr).await.unwrap().body, b"rest-of-stream");
    }

    #[tokio::test]
    async fn custom_reason_phrases_are_preserved() {
        let addr = serve_once(
            b"HTTP/1.1 501 Unsupported method ('PUT')\r\nContent-Length: 0\r\n\r\n",
            true,
        )
        .await;
        assert_eq!(
            get(&addr).await.unwrap().reason,
            "Unsupported method ('PUT')"
        );
    }

    #[tokio::test]
    async fn truncated_body_is_an_error_not_a_short_success() {
        let addr = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc", true).await;
        assert!(matches!(get(&addr).await, Err(WireError::Malformed(_))));
    }

    #[tokio::test]
    async fn connection_closed_without_a_response_is_reported() {
        let addr = serve_once(b"", true).await;
        assert!(matches!(get(&addr).await, Err(WireError::NoResponse)));
    }

    #[tokio::test]
    async fn answers_before_the_body_is_consumed_are_still_returned() {
        // The server replies and closes without reading a large body.
        let addr = serve_once(
            b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\n\r\n",
            true,
        )
        .await;
        let head = b"POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 20000000\r\n\r\n".to_vec();
        let r = exchange(
            &addr,
            head,
            vec![0u8; 20_000_000],
            true,
            false,
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        assert_eq!(r.status, 413);
    }

    #[tokio::test]
    async fn refused_connection_is_a_connect_error() {
        let r = get("127.0.0.1:1").await;
        assert!(matches!(r, Err(WireError::Connect { .. })), "{r:?}");
    }
}
