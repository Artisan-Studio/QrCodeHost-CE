//! # qr-mail-smtp
//!
//! [`SmtpMailer`]: an SMTP implementation of `qr_core::mail::Mailer` using
//! `lettre` with rustls (no OpenSSL). Configured from the environment via
//! [`SmtpConfig::from_env`]; see that function for the variables.

use async_trait::async_trait;
use lettre::message::{header::ContentType, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use qr_core::mail::{Email, Mailer};
use qr_core::{Error, Result};
use std::fmt;

/// How the connection to the server is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tls {
    /// Plain connection upgraded with STARTTLS (required; typically port 587).
    StartTls,
    /// TLS from the first byte (SMTPS; typically port 465).
    Implicit,
    /// No encryption. Only for a local relay or tests.
    None,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub tls: Tls,
    /// RFC 5322 mailbox, e.g. `QR Crate <noreply@example.com>`.
    pub from: String,
}

// Hand-written so the password can never reach a log line.
impl fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("tls", &self.tls)
            .field("from", &self.from)
            .finish()
    }
}

impl SmtpConfig {
    /// Read `SMTP_HOST` (unset or blank: `Ok(None)`, mail stays off),
    /// `SMTP_PORT` (587), `SMTP_USERNAME`, `SMTP_PASSWORD`,
    /// `SMTP_TLS` (`starttls` | `tls` | `none`, default `starttls`) and
    /// `MAIL_FROM` (required when `SMTP_HOST` is set).
    pub fn from_env() -> Result<Option<SmtpConfig>> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<SmtpConfig>> {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let Some(host) = get("SMTP_HOST") else {
            return Ok(None);
        };
        let port = match get("SMTP_PORT") {
            None => 587,
            Some(p) => p.trim().parse::<u16>().map_err(|_| {
                Error::Invalid(format!("SMTP_PORT {p:?} is not a port number (1-65535)"))
            })?,
        };
        let tls = match get("SMTP_TLS").map(|v| v.trim().to_ascii_lowercase()) {
            None => Tls::StartTls,
            Some(v) => match v.as_str() {
                "starttls" => Tls::StartTls,
                "tls" => Tls::Implicit,
                "none" => Tls::None,
                _ => {
                    return Err(Error::Invalid(format!(
                        "SMTP_TLS {v:?} must be starttls, tls or none"
                    )))
                }
            },
        };
        let from = get("MAIL_FROM")
            .ok_or_else(|| Error::Invalid("MAIL_FROM is required when SMTP_HOST is set".into()))?;
        Ok(Some(SmtpConfig {
            host: host.trim().to_owned(),
            port,
            username: get("SMTP_USERNAME"),
            // Passwords may legitimately have surrounding spaces: not trimmed.
            password: get("SMTP_PASSWORD"),
            tls,
            from: from.trim().to_owned(),
        }))
    }
}

pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpMailer {
    /// Validates `from` and builds the transport. Does not connect.
    pub fn new(cfg: &SmtpConfig) -> Result<Self> {
        reject_crlf("MAIL_FROM", &cfg.from)?;
        let from: Mailbox = cfg
            .from
            .parse()
            .map_err(|e| Error::Invalid(format!("MAIL_FROM {:?}: {e}", cfg.from)))?;
        let builder = match cfg.tls {
            Tls::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host),
            Tls::Implicit => AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host),
            Tls::None => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(
                &cfg.host,
            )),
        }
        .map_err(|e| Error::Invalid(format!("SMTP_HOST {:?}: {e}", cfg.host)))?
        .port(cfg.port);
        let builder = match (&cfg.username, &cfg.password) {
            (Some(u), Some(p)) => builder.credentials(Credentials::new(u.clone(), p.clone())),
            _ => builder,
        };
        Ok(SmtpMailer {
            transport: builder.build(),
            from,
        })
    }
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, email: &Email) -> Result<()> {
        let msg = build_message(&self.from, email)?;
        // Not Invalid: the input was fine, the transport refused it.
        self.transport
            .send(msg)
            .await
            .map_err(|e| Error::Storage(format!("smtp send failed: {e}")))?;
        Ok(())
    }
}

fn reject_crlf(what: &str, v: &str) -> Result<()> {
    if v.contains(['\r', '\n']) {
        Err(Error::Invalid(format!(
            "{what} must not contain line breaks"
        )))
    } else {
        Ok(())
    }
}

/// Build the wire message: `multipart/alternative` (text, then html) when
/// `html` is present, otherwise a single `text/plain` part. CR/LF in `to` or
/// `subject` is rejected outright (header injection).
pub fn build_message(from: &Mailbox, email: &Email) -> Result<Message> {
    reject_crlf("recipient", &email.to)?;
    reject_crlf("subject", &email.subject)?;
    let to: Mailbox = email
        .to
        .parse()
        .map_err(|e| Error::Invalid(format!("recipient {:?}: {e}", email.to)))?;
    let builder = Message::builder()
        .from(from.clone())
        .to(to)
        .subject(email.subject.clone());
    let built = match &email.html {
        Some(html) => builder.multipart(MultiPart::alternative_plain_html(
            email.text.clone(),
            html.clone(),
        )),
        None => builder.singlepart(
            SinglePart::builder()
                .header(ContentType::TEXT_PLAIN)
                .body(email.text.clone()),
        ),
    };
    built.map_err(|e| Error::Invalid(format!("message: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn email(html: Option<&str>) -> Email {
        Email {
            to: "a@example.com".into(),
            subject: "Hi there".into(),
            text: "plain body".into(),
            html: html.map(Into::into),
        }
    }

    fn from() -> Mailbox {
        "QR Crate <noreply@example.com>".parse().unwrap()
    }

    fn wire(m: &Message) -> String {
        String::from_utf8(m.formatted()).unwrap()
    }

    #[test]
    fn config_absent_host_is_none() {
        assert_eq!(SmtpConfig::from_lookup(lookup(&[])).unwrap(), None);
        assert_eq!(
            SmtpConfig::from_lookup(lookup(&[("SMTP_HOST", "  ")])).unwrap(),
            None
        );
    }

    #[test]
    fn config_defaults_and_overrides() {
        let c = SmtpConfig::from_lookup(lookup(&[("SMTP_HOST", "mail.x"), ("MAIL_FROM", "n@x")]))
            .unwrap()
            .unwrap();
        assert_eq!((c.port, c.tls), (587, Tls::StartTls));
        assert_eq!((c.username, c.password), (None, None));

        let c = SmtpConfig::from_lookup(lookup(&[
            ("SMTP_HOST", "mail.x"),
            ("MAIL_FROM", "QR <n@x>"),
            ("SMTP_PORT", "465"),
            ("SMTP_TLS", "TLS"),
            ("SMTP_USERNAME", "u"),
            ("SMTP_PASSWORD", "s3cret"),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!((c.port, c.tls), (465, Tls::Implicit));
        assert_eq!(c.username.as_deref(), Some("u"));
        assert_eq!(c.password.as_deref(), Some("s3cret"));
        assert!(
            !format!("{c:?}").contains("s3cret"),
            "password must not be in Debug"
        );
        let c = SmtpConfig::from_lookup(lookup(&[
            ("SMTP_HOST", "h"),
            ("MAIL_FROM", "n@x"),
            ("SMTP_TLS", "none"),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(c.tls, Tls::None);
    }

    #[test]
    fn config_errors() {
        let bad = |extra: &[(&str, &str)]| {
            let mut p = vec![("SMTP_HOST", "h"), ("MAIL_FROM", "n@x")];
            p.extend_from_slice(extra);
            SmtpConfig::from_lookup(lookup(&p)).unwrap_err().to_string()
        };
        assert!(bad(&[("SMTP_PORT", "abc")]).contains("SMTP_PORT"));
        assert!(bad(&[("SMTP_PORT", "70000")]).contains("SMTP_PORT"));
        assert!(bad(&[("SMTP_TLS", "ssl")]).contains("SMTP_TLS"));
        let e = SmtpConfig::from_lookup(lookup(&[("SMTP_HOST", "h")])).unwrap_err();
        assert!(e.to_string().contains("MAIL_FROM"));
    }

    #[test]
    fn mailer_rejects_bad_from_and_builds_for_good() {
        let mut c = SmtpConfig {
            host: "localhost".into(),
            port: 25,
            username: None,
            password: None,
            tls: Tls::None,
            from: "not an address".into(),
        };
        assert!(matches!(SmtpMailer::new(&c), Err(Error::Invalid(_))));
        c.from = "QR Crate <noreply@example.com>".into();
        assert!(SmtpMailer::new(&c).is_ok());
    }

    #[test]
    fn plain_message_headers() {
        let w = wire(&build_message(&from(), &email(None)).unwrap());
        assert!(
            w.contains("From: \"QR Crate\" <noreply@example.com>"),
            "{w}"
        );
        assert!(w.contains("To: a@example.com"), "{w}");
        assert!(w.contains("Subject: Hi there"), "{w}");
        assert!(w.contains("Content-Type: text/plain"), "{w}");
        assert!(!w.contains("multipart"), "{w}");
        assert!(w.contains("plain body"), "{w}");
    }

    #[test]
    fn html_makes_multipart_alternative_text_first() {
        let w = wire(&build_message(&from(), &email(Some("<b>rich</b>"))).unwrap());
        assert!(w.contains("multipart/alternative"), "{w}");
        let t = w.find("text/plain").expect("text part");
        let h = w.find("text/html").expect("html part");
        assert!(t < h, "text must precede html: {w}");
        assert!(w.contains("<b>rich</b>"), "{w}");
    }

    #[test]
    fn crlf_in_headers_is_rejected() {
        for (to, subject) in [
            ("a@example.com\r\nBcc: evil@x", "s"),
            ("a@example.com\nBcc: evil@x", "s"),
            ("a@example.com", "s\r\nBcc: evil@x"),
            ("a@example.com", "s\ninjected"),
        ] {
            let mut e = email(None);
            e.to = to.into();
            e.subject = subject.into();
            assert!(
                matches!(build_message(&from(), &e), Err(Error::Invalid(_))),
                "{to:?} / {subject:?}"
            );
        }
    }

    #[test]
    fn bad_recipient_is_invalid() {
        let mut e = email(None);
        e.to = "nope".into();
        assert!(matches!(build_message(&from(), &e), Err(Error::Invalid(_))));
    }
}
