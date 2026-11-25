//! SMTP delivery with retry/backoff: the Rust port of `app/mailer.py`, split at the point where a real SMTP
//! library is needed.
//!
//! * Everything that is DECISION logic stays here and is testable: which address is the author, what the
//!   envelope is, header sanitising, the Reply-To / List-Unsubscribe rules, MIME type fallback, permanent vs
//!   transient classification, and the bounded retry chain (5 attempts, 0.5 s doubling to 8 s).
//! * The wire part is the [`MailTransport`] trait. NO SMTP protocol or MIME encoder is hand-written here: the
//!   the only implementation is `lettre_transport` (lettre 0.11) behind the `smtp-lettre` feature, which is a DEFAULT feature and
//!   is also passed explicitly by the Dockerfile. A build without it refuses to start ([`build_transport`]) rather than drop mail.
//!
//! The SMTP ENVELOPE sender is always the deployment's authenticated address and the envelope recipient is this
//! one copy's address, whoever the headers name (legacy `sender=` / `recipients=[to]`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use crate::config::Settings;
use crate::logsafe::{
    is_valid_email, recipient_ref, redact_email_addresses, safe_filename, safe_header,
};
use crate::ports::{BoxFuture, MailError, MailRequest, Mailer};

pub const MAX_ATTEMPTS: u32 = 5;
pub const BASE_DELAY: Duration = Duration::from_millis(500);
pub const MAX_DELAY: Duration = Duration::from_secs(8);
/// aiosmtplib `timeout=20`.
pub const SMTP_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mailbox {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingAttachment {
    pub filename: String,
    pub maintype: String,
    pub subtype: String,
    pub data: Vec<u8>,
}

/// One message, header-ready: values are already sanitised. The transport only encodes and sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingMail {
    pub envelope_sender: String,
    pub envelope_recipient: String,
    pub from: Mailbox,
    /// Shared `To:` header text (the display list joined with ", ", or this copy's address).
    pub to_header: String,
    pub cc_header: Option<String>,
    pub reply_to: Option<String>,
    pub subject: String,
    pub message_id: String,
    pub list_unsubscribe: Option<String>,
    pub text_body: String,
    pub html_body: String,
    pub attachments: Vec<OutgoingAttachment>,
}

/// A failed attempt as the transport saw it. `code` is the SMTP reply code of the failure itself;
/// `recipient_codes` the per-recipient refusal codes (a send whose recipients were ALL refused with 5xx is
/// permanent too).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmtpFailure {
    pub code: Option<i64>,
    pub recipient_codes: Vec<Option<i64>>,
    pub message: String,
}

pub trait MailTransport: Send + Sync {
    fn send<'a>(&'a self, mail: &'a OutgoingMail) -> BoxFuture<'a, Result<(), SmtpFailure>>;
}

/// `_permanent_smtp_code`.
pub fn permanent_smtp_code(f: &SmtpFailure) -> Option<i64> {
    if let Some(code) = f.code
        && (500..=599).contains(&code)
    {
        return Some(code);
    }
    if !f.recipient_codes.is_empty() {
        let codes: Vec<i64> = f.recipient_codes.iter().filter_map(|c| *c).collect();
        if codes.len() == f.recipient_codes.len() && codes.iter().all(|c| (500..=599).contains(c)) {
            return codes.first().copied();
        }
    }
    None
}

fn random_token() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    let n = u64::from_le_bytes(b);
    format!("{n:016x}")
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `make_msgid(domain=...)`: the right half is a domain we send from, never the recipient's.
fn make_message_id(sender: &str) -> String {
    let domain = sender.rsplit_once('@').map_or(sender, |(_, d)| d);
    format!("<{}.{}@{domain}>", unix_secs(), random_token())
}

/// Build the header-ready message from the legacy `Mailer.send` keyword arguments.
pub fn build_outgoing(sender: &str, req: &MailRequest) -> OutgoingMail {
    // An address we cannot send from is not worth claiming: it would be rejected or land as a forgery.
    let author = if is_valid_email(&req.from_address) {
        req.from_address.trim().to_owned()
    } else {
        String::new()
    };
    let display_to: Vec<String> = req.display_to.iter().map(|a| safe_header(a)).collect();
    let display_cc: Vec<String> = req.display_cc.iter().map(|a| safe_header(a)).collect();
    let from_address = if author.is_empty() {
        sender.to_owned()
    } else {
        author.clone()
    };
    let to_header = if display_to.is_empty() {
        req.to.clone()
    } else {
        display_to.join(", ")
    };
    let cc_header = if display_cc.is_empty() {
        None
    } else {
        Some(display_cc.join(", "))
    };
    // Redundant once From is the author themselves.
    let reply_to = if !req.reply_to.is_empty() && req.reply_to != author {
        Some(safe_header(&req.reply_to))
    } else {
        None
    };
    let list_unsubscribe = if req.list_unsubscribe.is_empty() {
        None
    } else {
        Some(safe_header(&req.list_unsubscribe))
    };
    let attachments = req
        .attachments
        .iter()
        .map(|(filename, mime, data)| {
            let cleaned = safe_header(mime);
            let (maintype, subtype) = cleaned.split_once('/').unwrap_or((cleaned.as_str(), ""));
            // A type we cannot split is not a type: octet-stream is "bytes of unknown kind".
            let (maintype, subtype) = if maintype.is_empty() || subtype.is_empty() {
                ("application", "octet-stream")
            } else {
                (maintype, subtype)
            };
            OutgoingAttachment {
                filename: safe_filename(filename),
                maintype: maintype.to_owned(),
                subtype: subtype.to_owned(),
                data: data.clone(),
            }
        })
        .collect();
    OutgoingMail {
        envelope_sender: sender.to_owned(),
        envelope_recipient: req.to.clone(),
        from: Mailbox {
            name: safe_header(&req.from_name),
            address: from_address,
        },
        to_header,
        cc_header,
        reply_to,
        subject: safe_header(&req.subject),
        message_id: make_message_id(sender),
        list_unsubscribe,
        text_body: req.text_body.clone(),
        html_body: req.html_body.clone(),
        attachments,
    }
}

/// `Mailer`: retry/backoff and failure classification around a [`MailTransport`].
pub struct SmtpMailer {
    sender: String,
    transport: Arc<dyn MailTransport>,
}

impl SmtpMailer {
    pub fn new(sender: impl Into<String>, transport: Arc<dyn MailTransport>) -> Self {
        Self {
            sender: sender.into(),
            transport,
        }
    }

    pub async fn send_once_with_retries(&self, req: &MailRequest) -> Result<(), MailError> {
        let mail = build_outgoing(&self.sender, req);
        let rref = recipient_ref(&req.to);
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            match self.transport.send(&mail).await {
                Ok(()) => {
                    tracing::info!(recipient_ref = %rref, "smtp_sent");
                    return Ok(());
                }
                Err(failure) => {
                    if let Some(code) = permanent_smtp_code(&failure) {
                        tracing::error!(recipient_ref = %rref, code, error = %redact_email_addresses(&failure.message), "smtp_permanent_failure");
                        return Err(MailError {
                            message: format!("permanent SMTP response ({code})"),
                            permanent: true,
                        });
                    }
                    if attempt >= MAX_ATTEMPTS {
                        tracing::error!(recipient_ref = %rref, attempts = attempt, error = %redact_email_addresses(&failure.message), "smtp_send_failed");
                        return Err(MailError {
                            message: failure.message,
                            permanent: false,
                        });
                    }
                    let factor = 1u32 << (attempt - 1);
                    let delay = (BASE_DELAY * factor).min(MAX_DELAY);
                    tracing::warn!(recipient_ref = %rref, attempt, next_delay_s = delay.as_secs_f64(), error = %redact_email_addresses(&failure.message), "smtp_send_retry");
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }
}

impl Mailer for SmtpMailer {
    fn send(&self, request: MailRequest) -> BoxFuture<'_, Result<(), MailError>> {
        Box::pin(async move { self.send_once_with_retries(&request).await })
    }
}

/// The SMTP transport for this deployment, or a startup refusal when the binary was built without one.
pub fn build_transport(settings: &Settings) -> Result<Arc<dyn MailTransport>, String> {
    #[cfg(feature = "smtp-lettre")]
    {
        let port = u16::try_from(settings.smtp_port)
            .map_err(|_| "SMTP_PORT is not a valid port".to_owned())?;
        let transport = crate::lettre_transport::LettreTransport::new(
            &settings.smtp_host,
            port,
            &settings.smtp_username,
            &settings.smtp_password,
            settings.smtp_starttls || port == 587,
            port == 465,
        )?;
        Ok(Arc::new(transport))
    }
    #[cfg(not(feature = "smtp-lettre"))]
    {
        let _ = settings;
        Err("this build has no SMTP transport (built without the default `smtp-lettre` feature); refusing to start rather than drop mail".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn req() -> MailRequest {
        MailRequest {
            to: "rcpt@x.com".into(),
            subject: "Hi\r\nBcc: evil@x.com".into(),
            text_body: "t".into(),
            html_body: "h".into(),
            from_name: "Okafor, Jane".into(),
            ..MailRequest::default()
        }
    }

    #[test]
    fn product_mail_is_from_the_deployment_address() {
        let m = build_outgoing("no-reply@dep.local", &req());
        assert_eq!(m.from.address, "no-reply@dep.local");
        assert_eq!(m.envelope_sender, "no-reply@dep.local");
        assert_eq!(m.envelope_recipient, "rcpt@x.com");
        assert_eq!(m.to_header, "rcpt@x.com");
        assert_eq!(m.subject, "Hi  Bcc: evil@x.com");
        assert!(m.message_id.ends_with("@dep.local>"));
    }

    #[test]
    fn author_is_from_but_envelope_stays_on_the_deployment() {
        let mut r = req();
        r.from_address = "jane@corp.com".into();
        r.reply_to = "jane@corp.com".into();
        r.display_to = vec!["a@x.com".into(), "b@y.com".into()];
        r.display_cc = vec!["c@z.com".into()];
        let m = build_outgoing("no-reply@dep.local", &r);
        assert_eq!(m.from.address, "jane@corp.com");
        assert_eq!(m.envelope_sender, "no-reply@dep.local");
        assert_eq!(
            m.reply_to, None,
            "a Reply-To that only repeats From is omitted"
        );
        assert_eq!(m.to_header, "a@x.com, b@y.com");
        assert_eq!(m.cc_header.as_deref(), Some("c@z.com"));
        r.reply_to = "other@corp.com".into();
        assert_eq!(
            build_outgoing("no-reply@dep.local", &r).reply_to.as_deref(),
            Some("other@corp.com")
        );
    }

    #[test]
    fn an_unusable_from_address_falls_back_and_bad_mime_is_octet_stream() {
        let mut r = req();
        r.from_address = "not-an-address".into();
        r.attachments = vec![
            ("a/b\r\n.txt".into(), "garbage".into(), vec![1]),
            ("c.pdf".into(), "application/pdf".into(), vec![2]),
        ];
        let m = build_outgoing("no-reply@dep.local", &r);
        assert_eq!(m.from.address, "no-reply@dep.local");
        assert_eq!(
            (
                m.attachments[0].maintype.as_str(),
                m.attachments[0].subtype.as_str()
            ),
            ("application", "octet-stream")
        );
        assert_eq!(m.attachments[0].filename, "a_b.txt");
        assert_eq!(m.attachments[1].subtype, "pdf");
    }

    #[test]
    fn list_unsubscribe_only_when_asked() {
        let mut r = req();
        assert_eq!(build_outgoing("a@b.c", &r).list_unsubscribe, None);
        r.list_unsubscribe = "https://x/u".into();
        assert_eq!(
            build_outgoing("a@b.c", &r).list_unsubscribe.as_deref(),
            Some("https://x/u")
        );
    }

    #[test]
    fn permanent_classification() {
        let f = |code: Option<i64>, rc: Vec<Option<i64>>| SmtpFailure {
            code,
            recipient_codes: rc,
            message: String::new(),
        };
        assert_eq!(permanent_smtp_code(&f(Some(550), vec![])), Some(550));
        assert_eq!(
            permanent_smtp_code(&f(Some(535), vec![])),
            Some(535),
            "authentication 5xx is permanent"
        );
        assert_eq!(permanent_smtp_code(&f(Some(421), vec![])), None);
        assert_eq!(
            permanent_smtp_code(&f(None, vec![Some(550), Some(553)])),
            Some(550)
        );
        assert_eq!(
            permanent_smtp_code(&f(None, vec![Some(550), Some(450)])),
            None
        );
        assert_eq!(permanent_smtp_code(&f(None, vec![Some(550), None])), None);
        assert_eq!(permanent_smtp_code(&f(None, vec![])), None);
    }

    struct Scripted(Mutex<Vec<Result<(), SmtpFailure>>>, Mutex<u32>);

    impl MailTransport for Scripted {
        fn send<'a>(&'a self, _mail: &'a OutgoingMail) -> BoxFuture<'a, Result<(), SmtpFailure>> {
            Box::pin(async move {
                if let Ok(mut n) = self.1.lock() {
                    *n += 1;
                }
                self.0.lock().map_or(
                    Ok(()),
                    |mut q| if q.is_empty() { Ok(()) } else { q.remove(0) },
                )
            })
        }
    }

    fn transient() -> SmtpFailure {
        SmtpFailure {
            code: Some(421),
            recipient_codes: vec![],
            message: "try later".into(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn transient_failures_retry_five_times_then_fail() {
        let t = Arc::new(Scripted(
            Mutex::new((0..10).map(|_| Err(transient())).collect()),
            Mutex::new(0),
        ));
        let mailer = SmtpMailer::new("a@b.c", t.clone());
        let err = mailer.send(req()).await.unwrap_err();
        assert!(!err.permanent);
        assert_eq!(t.1.lock().map(|n| *n).unwrap_or(0), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_permanent_reply_is_not_retried() {
        let t = Arc::new(Scripted(
            Mutex::new(vec![Err(SmtpFailure {
                code: Some(550),
                recipient_codes: vec![],
                message: "no such user".into(),
            })]),
            Mutex::new(0),
        ));
        let err = SmtpMailer::new("a@b.c", t.clone())
            .send(req())
            .await
            .unwrap_err();
        assert!(err.permanent && err.message == "permanent SMTP response (550)");
        assert_eq!(t.1.lock().map(|n| *n).unwrap_or(0), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn recovers_after_a_transient_failure() {
        let t = Arc::new(Scripted(Mutex::new(vec![Err(transient())]), Mutex::new(0)));
        assert!(
            SmtpMailer::new("a@b.c", t.clone())
                .send(req())
                .await
                .is_ok()
        );
        assert_eq!(t.1.lock().map(|n| *n).unwrap_or(0), 2);
    }

    fn default_settings() -> Settings {
        Settings::from_env(&bliss_config::Env::from_pairs(
            Vec::<(String, String)>::new(),
        ))
        .expect("default settings")
    }

    /// The production image must be able to send mail: the DEFAULT build includes the SMTP transport.
    #[cfg(feature = "smtp-lettre")]
    #[test]
    fn a_build_with_smtp_starts_a_transport() {
        assert!(build_transport(&default_settings()).is_ok());
    }

    /// A build WITHOUT the feature must refuse to start, never run as a worker that silently drops mail.
    #[cfg(not(feature = "smtp-lettre"))]
    #[test]
    fn a_build_without_smtp_refuses_to_start() {
        let Err(error) = build_transport(&default_settings()) else {
            panic!("a build without SMTP must not produce a transport");
        };
        assert!(error.contains("refusing to start"), "{error}");
    }

    /// Guards the Dockerfile/manifest contract: `smtp-lettre` is a default feature of this crate.
    #[test]
    fn smtp_lettre_is_a_default_feature() {
        let manifest = include_str!("../Cargo.toml");
        assert!(
            manifest.contains("default = [\"smtp-lettre\"]"),
            "smtp-lettre must stay in the default feature set"
        );
        let dockerfile = include_str!("../Dockerfile");
        assert!(
            dockerfile.contains("--features smtp-lettre"),
            "the Dockerfile must build with SMTP explicitly"
        );
    }
}
