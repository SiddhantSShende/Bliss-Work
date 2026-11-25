//! The real SMTP transport, on `lettre` 0.11 (async, tokio, rustls + ring + native roots). Compiled only with the
//! `smtp-lettre` feature (owner approval Q-LETTRE, 2026-11-25; features `builder smtp-transport tokio1 tokio1-rustls ring
//! rustls-native-certs`, no pool: one connection per send, like `aiosmtplib.send`). No SMTP protocol or MIME encoding is
//! hand-written: lettre does both. Certificate and hostname verification are lettre's defaults and are never relaxed.
//!
//! Mapping to the legacy `aiosmtplib.send(...)`:
//!   port 465            -> implicit TLS (`use_tls=True`)            -> `TlsMode::Wrapper`
//!   SMTP_STARTTLS / 587 -> STARTTLS required (`start_tls=True`)     -> `TlsMode::Required`
//!   otherwise           -> `start_tls=None`: upgrade if offered     -> `TlsMode::Opportunistic` (Mailpit: plain)
//!   envelope sender / recipient are explicit (`Envelope`), never derived from the headers.
//!   timeout 20 s; AUTH only when SMTP_USERNAME is set.
//!
//! INTENTIONAL SECURITY DEVIATION: configured credentials force STARTTLS (see [`tls_mode`]); legacy would send them in
//! cleartext to a server that did not offer it.
//!
//! STATUS: compiled, clippy-clean and unit-tested against an in-process loopback SMTP server (plaintext, AUTH refusal,
//! 5xx classification, refused connection). NOT yet exercised: a real STARTTLS / implicit-TLS handshake, AUTH success over
//! TLS, the 20 s timeout, and Mailpit/real relays (needs a TLS-capable test server on an isolated host).

use lettre::address::Envelope;
use lettre::message::header::{ContentType, HeaderName, HeaderValue};
use lettre::message::{Attachment, Mailbox, Mailboxes, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::mail::{MailTransport, OutgoingMail, SMTP_TIMEOUT, SmtpFailure};
use crate::ports::BoxFuture;

/// How the connection is secured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    /// Implicit TLS from the first byte (port 465).
    Wrapper,
    /// STARTTLS is mandatory: no TLS, no mail, no credentials.
    Required,
    /// Upgrade when the server offers it, else stay in plaintext (a local catcher such as Mailpit).
    Opportunistic,
}

/// Legacy mapping (`aiosmtplib.send`): 465 -> implicit TLS; `SMTP_STARTTLS` or 587 -> STARTTLS required; otherwise
/// opportunistic.
///
/// INTENTIONAL SECURITY DEVIATION FROM LEGACY: when SMTP credentials are configured, an "opportunistic" connection is
/// upgraded to STARTTLS-required. Legacy `aiosmtplib` would still log in on a server that did not offer STARTTLS, i.e.
/// send the password in cleartext; lettre behaves the same. A deployment that authenticates against a server without
/// STARTTLS must now fix the server (or use 465); there is no override on purpose.
pub fn tls_mode(implicit_tls: bool, starttls: bool, has_credentials: bool) -> TlsMode {
    if implicit_tls {
        TlsMode::Wrapper
    } else if starttls || has_credentials {
        TlsMode::Required
    } else {
        TlsMode::Opportunistic
    }
}

pub struct LettreTransport {
    transport: AsyncSmtpTransport<Tokio1Executor>,
}

impl LettreTransport {
    pub fn new(
        host: &str,
        port: u16,
        username: &str,
        password: &str,
        starttls: bool,
        implicit_tls: bool,
    ) -> Result<Self, String> {
        let params = TlsParameters::new(host.to_owned()).map_err(|e| format!("smtp tls: {e}"))?;
        let tls = match tls_mode(implicit_tls, starttls, !username.is_empty()) {
            TlsMode::Wrapper => Tls::Wrapper(params),
            TlsMode::Required => Tls::Required(params),
            TlsMode::Opportunistic => Tls::Opportunistic(params),
        };
        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .port(port)
            .tls(tls)
            .timeout(Some(SMTP_TIMEOUT));
        if !username.is_empty() {
            builder =
                builder.credentials(Credentials::new(username.to_owned(), password.to_owned()));
        }
        Ok(Self {
            transport: builder.build(),
        })
    }
}

fn mailbox(name: &str, address: &str) -> Result<Mailbox, String> {
    let addr: Address = address
        .parse()
        .map_err(|_| "unparseable From address".to_owned())?;
    Ok(Mailbox::new(
        if name.is_empty() {
            None
        } else {
            Some(name.to_owned())
        },
        addr,
    ))
}

fn build_message(mail: &OutgoingMail) -> Result<Message, String> {
    let to: Mailboxes = mail
        .to_header
        .parse()
        .map_err(|_| "unparseable To header".to_owned())?;
    let mut b = Message::builder()
        .from(mailbox(&mail.from.name, &mail.from.address)?)
        .subject(mail.subject.clone())
        .message_id(Some(mail.message_id.clone()))
        .envelope(
            Envelope::new(
                Some(
                    mail.envelope_sender
                        .parse()
                        .map_err(|_| "unparseable envelope sender".to_owned())?,
                ),
                vec![
                    mail.envelope_recipient
                        .parse()
                        .map_err(|_| "unparseable envelope recipient".to_owned())?,
                ],
            )
            .map_err(|e| e.to_string())?,
        );
    for m in to {
        b = b.to(m);
    }
    if let Some(cc) = &mail.cc_header {
        let cc: Mailboxes = cc.parse().map_err(|_| "unparseable Cc header".to_owned())?;
        for m in cc {
            b = b.cc(m);
        }
    }
    if let Some(rt) = &mail.reply_to {
        b = b.reply_to(rt.parse().map_err(|_| "unparseable Reply-To".to_owned())?);
    }
    if let Some(url) = &mail.list_unsubscribe {
        b = b.raw_header(HeaderValue::new(
            HeaderName::new_from_ascii_str("List-Unsubscribe"),
            format!("<{url}>"),
        ));
        b = b.raw_header(HeaderValue::new(
            HeaderName::new_from_ascii_str("List-Unsubscribe-Post"),
            "List-Unsubscribe=One-Click".to_owned(),
        ));
    }
    let alternative = MultiPart::alternative()
        .singlepart(SinglePart::plain(mail.text_body.clone()))
        .singlepart(SinglePart::html(mail.html_body.clone()));
    let body = if mail.attachments.is_empty() {
        alternative
    } else {
        let mut mixed = MultiPart::mixed().multipart(alternative);
        for a in &mail.attachments {
            // An unusable type falls back to octet-stream (legacy `add_attachment` fallback).
            let ct = ContentType::parse(&format!("{}/{}", a.maintype, a.subtype))
                .or_else(|_| ContentType::parse("application/octet-stream"))
                .map_err(|e| e.to_string())?;
            mixed = mixed.singlepart(Attachment::new(a.filename.clone()).body(a.data.clone(), ct));
        }
        mixed
    };
    b.multipart(body).map_err(|e| e.to_string())
}

fn classify(e: &lettre::transport::smtp::Error) -> SmtpFailure {
    // `status()` is the server's reply code when there was one.
    let code = e.status().and_then(|c| c.to_string().parse::<i64>().ok());
    SmtpFailure {
        code,
        recipient_codes: Vec::new(),
        message: e.to_string(),
    }
}

impl MailTransport for LettreTransport {
    fn send<'a>(&'a self, mail: &'a OutgoingMail) -> BoxFuture<'a, Result<(), SmtpFailure>> {
        Box::pin(async move {
            // A message that cannot be built is identical on every retry: report it as a 5xx-class permanent
            // failure so it is not retried (the legacy header sanitising makes this rare).
            let message = build_message(mail).map_err(|message| SmtpFailure {
                code: Some(554),
                recipient_codes: Vec::new(),
                message,
            })?;
            self.transport
                .send(message)
                .await
                .map(|_| ())
                .map_err(|e| classify(&e))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::{Mailbox as Mb, OutgoingAttachment};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    fn mail() -> OutgoingMail {
        OutgoingMail {
            envelope_sender: "bounce@mail.example".into(),
            envelope_recipient: "real@dest.example".into(),
            from: Mb {
                name: "Bliss".into(),
                address: "noreply@mail.example".into(),
            },
            to_header: "shown@list.example".into(),
            cc_header: None,
            reply_to: None,
            subject: "Hello \u{e9}".into(),
            message_id: "<abc@mail.example>".into(),
            list_unsubscribe: None,
            text_body: "plain body".into(),
            html_body: "<p>html body</p>".into(),
            attachments: vec![],
        }
    }

    #[test]
    fn tls_mode_matches_legacy_and_never_sends_credentials_in_cleartext() {
        use TlsMode::*;
        // (implicit, starttls, has_credentials) -> mode
        assert_eq!(tls_mode(true, false, false), Wrapper);
        assert_eq!(tls_mode(true, true, true), Wrapper);
        assert_eq!(tls_mode(false, true, false), Required);
        assert_eq!(
            tls_mode(false, false, false),
            Opportunistic,
            "Mailpit-style plain catcher keeps working"
        );
        assert_eq!(
            tls_mode(false, false, true),
            Required,
            "credentials force STARTTLS (security deviation)"
        );
    }

    #[test]
    fn message_has_explicit_envelope_alternative_body_and_attachments() {
        let mut m = mail();
        m.attachments = vec![
            OutgoingAttachment {
                filename: "a.pdf".into(),
                maintype: "application".into(),
                subtype: "pdf".into(),
                data: vec![1, 2, 3],
            },
            OutgoingAttachment {
                filename: "weird".into(),
                maintype: "no spaces".into(),
                subtype: "x".into(),
                data: vec![9],
            },
        ];
        let msg = build_message(&m).expect("builds");
        assert_eq!(
            msg.envelope()
                .to()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec!["real@dest.example"]
        );
        assert_eq!(
            msg.envelope().from().map(ToString::to_string).as_deref(),
            Some("bounce@mail.example")
        );
        let raw = String::from_utf8_lossy(&msg.formatted()).into_owned();
        assert!(raw.contains("multipart/mixed") && raw.contains("multipart/alternative"));
        assert!(
            raw.contains("To: shown@list.example"),
            "display To is not the envelope"
        );
        assert!(
            raw.contains("application/octet-stream"),
            "an unusable type falls back to octet-stream"
        );
        assert!(raw.contains("Message-ID: <abc@mail.example>"));
    }

    #[test]
    fn header_injection_through_list_unsubscribe_cannot_add_a_header() {
        let mut m = mail();
        m.list_unsubscribe = Some("https://x/u>\r\nBcc: evil@x.example".into());
        // Either refused or neutralised, but never a new header line.
        if let Ok(msg) = build_message(&m) {
            let raw = String::from_utf8_lossy(&msg.formatted()).into_owned();
            assert!(
                !raw.contains("\r\nBcc:"),
                "CRLF in List-Unsubscribe must not start a header: {raw}"
            );
        }
    }

    #[test]
    fn unparseable_addresses_are_permanent_build_failures() {
        let mut m = mail();
        m.to_header = "not an address".into();
        assert!(build_message(&m).is_err());
    }

    /// A minimal single-connection SMTP server on loopback (no TLS, no STARTTLS offered). It records every command line.
    async fn fake_smtp(rcpt_reply: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&log);
        tokio::spawn(async move {
            // Serve every connection until the test ends (lettre may open more than one).
            while let Ok((sock, _)) = listener.accept().await {
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let (r, mut w) = sock.into_split();
                    let mut r = BufReader::new(r);
                    let _ = w.write_all(b"220 fake ESMTP\r\n").await;
                    let mut in_data = false;
                    let mut line = String::new();
                    loop {
                        line.clear();
                        if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                            break;
                        }
                        let l = line.trim_end().to_owned();
                        if in_data {
                            if l == "." {
                                in_data = false;
                                let _ = w.write_all(b"250 queued\r\n").await;
                            } else if let Ok(mut g) = seen.lock() {
                                g.push(format!("DATA| {l}"));
                            }
                            continue;
                        }
                        if let Ok(mut g) = seen.lock() {
                            g.push(l.clone());
                        }
                        let up = l.to_ascii_uppercase();
                        let reply: &str = if up.starts_with("EHLO") {
                            "250-fake\r\n250 AUTH PLAIN LOGIN\r\n"
                        } else if up.starts_with("MAIL FROM") {
                            "250 ok\r\n"
                        } else if up.starts_with("RCPT TO") {
                            rcpt_reply
                        } else if up.starts_with("DATA") {
                            in_data = true;
                            "354 go\r\n"
                        } else if up.starts_with("AUTH") {
                            "235 ok\r\n"
                        } else if up.starts_with("QUIT") {
                            let _ = w.write_all(b"221 bye\r\n").await;
                            break;
                        } else {
                            "250 ok\r\n"
                        };
                        let _ = w.write_all(reply.as_bytes()).await;
                    }
                });
            }
        });
        (port, log)
    }

    #[tokio::test]
    async fn delivers_in_plaintext_without_auth_when_no_credentials_are_configured() {
        let (port, log) = fake_smtp("250 ok\r\n").await;
        let t = LettreTransport::new("127.0.0.1", port, "", "", false, false).expect("transport");
        t.send(&mail()).await.expect("delivered");
        let log = log.lock().expect("log").clone();
        assert!(
            log.iter().any(|l| l == "MAIL FROM:<bounce@mail.example>"),
            "{log:?}"
        );
        assert!(
            log.iter().any(|l| l == "RCPT TO:<real@dest.example>"),
            "{log:?}"
        );
        assert!(
            !log.iter()
                .any(|l| l.to_ascii_uppercase().starts_with("AUTH")),
            "no credentials, no AUTH"
        );
        assert!(
            log.iter().any(|l| l.starts_with("DATA| Subject:")),
            "the message body was sent"
        );
    }

    #[tokio::test]
    async fn a_recipient_refusal_is_classified_with_its_smtp_code() {
        let (port, _log) = fake_smtp("550 5.1.1 <real@dest.example>: user unknown\r\n").await;
        let t = LettreTransport::new("127.0.0.1", port, "", "", false, false).expect("transport");
        let failure = t.send(&mail()).await.expect_err("refused");
        assert_eq!(failure.code, Some(550));
        assert_eq!(
            crate::mail::permanent_smtp_code(&failure),
            Some(550),
            "5xx is permanent"
        );
    }

    #[tokio::test]
    async fn credentials_are_never_sent_to_a_server_that_does_not_offer_starttls() {
        let (port, log) = fake_smtp("250 ok\r\n").await;
        let t = LettreTransport::new("127.0.0.1", port, "user", "hunter2-password", false, false)
            .expect("transport");
        let failure = t
            .send(&mail())
            .await
            .expect_err("must refuse to continue in plaintext");
        assert!(
            crate::mail::permanent_smtp_code(&failure).is_none(),
            "a TLS failure is not a 5xx reply: it is retried, not dead-lettered"
        );
        let log = log.lock().expect("log").clone();
        assert!(
            !log.iter()
                .any(|l| l.to_ascii_uppercase().starts_with("AUTH")),
            "AUTH must not be attempted: {log:?}"
        );
        assert!(
            !log.iter()
                .any(|l| l.contains("hunter2") || l.contains("aHVudGVyMi")),
            "password never on the wire"
        );
        assert!(
            !failure.message.contains("hunter2-password"),
            "the secret is not in the error text"
        );
    }

    #[tokio::test]
    async fn a_refused_connection_is_a_transient_failure_without_a_code() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener); // nothing listens any more
        let t = LettreTransport::new("127.0.0.1", port, "", "", false, false).expect("transport");
        let failure = t.send(&mail()).await.expect_err("connection refused");
        assert_eq!(failure.code, None);
        assert!(crate::mail::permanent_smtp_code(&failure).is_none());
    }
}
