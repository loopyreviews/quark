//! Email for Quark: the transports and the messages. No server types.
//!
//! A [`Mailer`] sends a [`Letter`] through one of four transports:
//!
//! - **SMTP**, from fields ([`Provider::Smtp`]) or a URL ([`Provider::SmtpUrl`]): implicit TLS,
//!   STARTTLS, or plain text for a relay on a trusted network.
//! - **Amazon SES** through its SMTP interface ([`Provider::Ses`]), with the SMTP password derived
//!   from an IAM secret access key ([`ses_smtp_password`]). Implicit TLS on 465, or STARTTLS on 587.
//! - **Files** ([`Provider::File`]): each message is written to a directory as an `.eml` file, for
//!   local runs.
//! - **Capture** ([`Mailer::capture`]): messages are kept in memory, for tests.
//!
//! TLS is rustls with the ring provider, checked against the system's roots. Connecting, logging in
//! and each command of a send have a timeout of their own, and a send as a whole has one more.
//! Errors are one line with the mail server's reply, and never carry a password or a secret key.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use hmac::{Hmac, Mac};
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use sha2::Sha256;

mod letters;
pub mod template;

pub use letters::*;

/// How long connecting, the TLS handshake, logging in and each SMTP command may take.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a whole send may take.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// AWS regions with an SES SMTP endpoint.
pub const SES_REGIONS: &[&str] = &[
    "us-east-1",
    "us-east-2",
    "us-west-1",
    "us-west-2",
    "ca-central-1",
    "eu-west-1",
    "eu-west-2",
    "eu-west-3",
    "eu-central-1",
    "eu-north-1",
    "eu-south-1",
    "ap-south-1",
    "ap-northeast-1",
    "ap-northeast-2",
    "ap-northeast-3",
    "ap-southeast-1",
    "ap-southeast-2",
    "sa-east-1",
    "me-south-1",
    "af-south-1",
    "il-central-1",
    "us-gov-west-1",
];

/// A value that must not show up in logs, errors or debug output.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// How an SMTP connection is secured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// Implicit TLS, usually on port 465.
    Tls,
    /// STARTTLS, required, usually on port 587.
    Starttls,
    /// Plain text: only for a relay on a trusted network.
    None,
}

/// Where mail goes.
#[derive(Clone, Debug)]
pub enum Provider {
    /// Amazon SES through its SMTP interface. `port` is 465 (implicit TLS) or 587 (STARTTLS).
    Ses {
        region: String,
        access_key_id: String,
        secret_access_key: Secret,
        port: u16,
    },
    /// An SMTP server by its fields. No username means no login.
    Smtp {
        host: String,
        port: u16,
        security: Security,
        username: String,
        password: Secret,
    },
    /// An SMTP server by URL: `smtps://user:password@smtp.example.com:465` for implicit TLS, or
    /// `smtp://user:password@smtp.example.com:587?tls=required` for STARTTLS. Special characters
    /// in the credentials are percent-encoded.
    SmtpUrl(Secret),
    /// Each message written to this directory as an `.eml` file.
    File(PathBuf),
}

/// Why mail could not be set up or sent. One line, without credentials.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MailError {
    /// The settings are wrong; nothing was tried.
    #[error("{0}")]
    Config(String),
    /// The mail server, or the file system, refused.
    #[error("{0}")]
    Send(String),
    #[error("The mail server did not finish within {} seconds.", SEND_TIMEOUT.as_secs())]
    Timeout,
}

/// One message, ready to send: the subject, the plain-text part and the HTML part. The HTML refers
/// to the inline images in [`template::IMAGES`] by content id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Letter {
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// A message the capture transport kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub to: String,
    pub from: String,
    pub subject: String,
    pub text: String,
    pub html: String,
    /// The whole message as it would go on the wire.
    pub raw: String,
}

/// What the capture transport has kept, and a switch to make it fail.
#[derive(Clone, Debug, Default)]
pub struct Outbox {
    sent: Arc<Mutex<Vec<Sent>>>,
    failure: Arc<Mutex<Option<String>>>,
}

impl Outbox {
    /// Every message so far, oldest first.
    pub fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The messages so far, removing them.
    pub fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut *self.sent.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Makes every send fail with `reply` as the server's answer, until called with `None`.
    pub fn fail_with(&self, reply: Option<&str>) {
        *self.failure.lock().unwrap_or_else(|e| e.into_inner()) = reply.map(Into::into);
    }
}

#[derive(Clone)]
enum Transport {
    Smtp(AsyncSmtpTransport<Tokio1Executor>),
    File(PathBuf),
    Capture(Outbox),
}

/// Sends letters. Cheap to clone. No connection is made until a send.
#[derive(Clone)]
pub struct Mailer {
    transport: Transport,
    from: Mailbox,
    /// What the mailer sends through, in words: "Amazon SES (eu-west-1)".
    describe: String,
    /// Secrets to strip from any error, in case a server or library echoes one.
    redact: Vec<String>,
}

impl std::fmt::Debug for Mailer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mailer")
            .field("from", &self.from.to_string())
            .field("via", &self.describe)
            .finish_non_exhaustive()
    }
}

/// Parses a from address, which may carry a display name: `Quark <noreply@example.com>`.
pub fn parse_from(from: &str) -> Result<Mailbox, MailError> {
    from.trim().parse::<Mailbox>().map_err(|_| {
        MailError::Config(format!(
            "\"{}\" is not an email address like Quark <noreply@example.com>.",
            from.trim()
        ))
    })
}

/// Whether `to` is an address mail can be sent to.
pub fn valid_address(to: &str) -> bool {
    to.parse::<lettre::Address>().is_ok()
}

/// The SES SMTP password for an IAM secret access key: AWS's documented derivation, an HMAC-SHA256
/// chain over a fixed date, the region, `ses`, `aws4_request` and `SendRawEmail`, with a version
/// byte of 4 in front, in base64.
pub fn ses_smtp_password(secret_access_key: &str, region: &str) -> String {
    fn hmac(key: &[u8], msg: &[u8]) -> Vec<u8> {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key)
            .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
        m.update(msg);
        m.finalize().into_bytes().to_vec()
    }
    let k = hmac(format!("AWS4{secret_access_key}").as_bytes(), b"11111111");
    let k = hmac(&k, region.as_bytes());
    let k = hmac(&k, b"ses");
    let k = hmac(&k, b"aws4_request");
    let k = hmac(&k, b"SendRawEmail");
    let mut v = Vec::with_capacity(33);
    v.push(0x04);
    v.extend_from_slice(&k);
    base64::engine::general_purpose::STANDARD.encode(v)
}

/// The EHLO name: `explicit` when given, else the host of `site`. Amazon SES drops a connection
/// whose EHLO name is a bare hostname such as a pod's, so a fully qualified name matters.
pub fn hello_name(site: &str, explicit: Option<&str>) -> Option<String> {
    if let Some(h) = explicit.map(str::trim).filter(|h| !h.is_empty()) {
        return Some(h.to_string());
    }
    let authority = template::host_of(site);
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split_once(']').map(|(h, _)| h)?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Whether `host` is a host name an SMTP server can have.
pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

fn smtp_builder(
    host: &str,
    port: u16,
    security: Security,
) -> Result<lettre::transport::smtp::AsyncSmtpTransportBuilder, MailError> {
    let tls = |required: bool| {
        TlsParameters::new(host.to_string())
            .map(|p| {
                if required {
                    Tls::Required(p)
                } else {
                    Tls::Wrapper(p)
                }
            })
            .map_err(|e| MailError::Config(format!("Cannot set up TLS for {host}: {e}.")))
    };
    let b = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).port(port);
    Ok(match security {
        Security::Tls => b.tls(tls(false)?),
        Security::Starttls => b.tls(tls(true)?),
        Security::None => b.tls(Tls::None),
    })
}

impl Mailer {
    /// A mailer for `provider`, sending from `from`. Checks the settings; connects to nothing.
    pub fn new(
        provider: &Provider,
        from: &str,
        hello: Option<String>,
    ) -> Result<Mailer, MailError> {
        let from = parse_from(from)?;
        let mut redact = Vec::new();
        let (transport, describe) = match provider {
            Provider::File(dir) => {
                if dir.as_os_str().is_empty() {
                    return Err(MailError::Config(
                        "Name a directory for the mail files.".into(),
                    ));
                }
                (
                    Transport::File(dir.clone()),
                    format!("files in {}", dir.display()),
                )
            }
            Provider::Ses {
                region,
                access_key_id,
                secret_access_key,
                port,
            } => {
                if !SES_REGIONS.contains(&region.as_str()) {
                    return Err(MailError::Config(format!(
                        "\"{region}\" is not an AWS region with an SES SMTP endpoint."
                    )));
                }
                let security = match port {
                    465 => Security::Tls,
                    587 => Security::Starttls,
                    _ => {
                        return Err(MailError::Config(
                            "Amazon SES takes port 465 (TLS) or 587 (STARTTLS).".into(),
                        ));
                    }
                };
                if secret_access_key.is_empty() {
                    return Err(MailError::Config("The secret access key is empty.".into()));
                }
                let password = ses_smtp_password(secret_access_key.expose(), region);
                redact.push(secret_access_key.expose().to_string());
                redact.push(password.clone());
                let host = format!("email-smtp.{region}.amazonaws.com");
                let mut b = smtp_builder(&host, *port, security)?
                    .credentials(Credentials::new(access_key_id.clone(), password));
                b = b.timeout(Some(STEP_TIMEOUT));
                if let Some(h) = &hello {
                    b = b.hello_name(ClientId::Domain(h.clone()));
                }
                (Transport::Smtp(b.build()), format!("Amazon SES ({region})"))
            }
            Provider::Smtp {
                host,
                port,
                security,
                username,
                password,
            } => {
                if !valid_host(host) {
                    return Err(MailError::Config(format!("\"{host}\" is not a host name.")));
                }
                let mut b = smtp_builder(host, *port, *security)?.timeout(Some(STEP_TIMEOUT));
                if !username.is_empty() {
                    redact.push(password.expose().to_string());
                    b = b.credentials(Credentials::new(username.clone(), password.expose().into()));
                }
                if let Some(h) = &hello {
                    b = b.hello_name(ClientId::Domain(h.clone()));
                }
                (Transport::Smtp(b.build()), format!("SMTP ({host}:{port})"))
            }
            Provider::SmtpUrl(url) => {
                let u = url.expose();
                if !(u.starts_with("smtp://") || u.starts_with("smtps://")) {
                    return Err(MailError::Config(
                        "The SMTP URL must start with smtp:// or smtps://, like smtps://user:password@smtp.example.com:465.".into(),
                    ));
                }
                let mut b = AsyncSmtpTransport::<Tokio1Executor>::from_url(u)
                    .map_err(|_| {
                        MailError::Config(
                            "The SMTP URL is not one like smtps://user:password@smtp.example.com:465 or smtp://user:password@smtp.example.com:587?tls=required.".into(),
                        )
                    })?
                    .timeout(Some(STEP_TIMEOUT));
                if let Some(h) = &hello {
                    b = b.hello_name(ClientId::Domain(h.clone()));
                }
                redact.extend(url_secrets(u));
                let host = smtp_url_host(u);
                (Transport::Smtp(b.build()), format!("SMTP ({host})"))
            }
        };
        redact.retain(|s| s.len() >= 4);
        Ok(Mailer {
            transport,
            from,
            describe,
            redact,
        })
    }

    /// A mailer that keeps what it sends, for tests.
    pub fn capture(from: &str) -> (Mailer, Outbox) {
        let outbox = Outbox::default();
        let mailer = Mailer {
            transport: Transport::Capture(outbox.clone()),
            from: parse_from(from).unwrap_or_else(|_| {
                "Quark <quark@example.com>"
                    .parse()
                    .unwrap_or_else(|_| unreachable!("a valid address"))
            }),
            describe: "capture".into(),
            redact: Vec::new(),
        };
        (mailer, outbox)
    }

    /// The same mailer, sending into `outbox` instead: for tests of code that builds real mailers.
    pub fn into_outbox(self, outbox: &Outbox) -> Mailer {
        Mailer {
            transport: Transport::Capture(outbox.clone()),
            ..self
        }
    }

    /// What the mailer sends through, in words: "Amazon SES (eu-west-1)", "SMTP (host:587)".
    pub fn describe(&self) -> &str {
        &self.describe
    }

    /// The from address, as it goes in the header.
    pub fn from(&self) -> String {
        self.from.to_string()
    }

    /// Sends `letter` to `to`, waiting at most [`SEND_TIMEOUT`].
    pub async fn send(&self, to: &str, letter: &Letter) -> Result<(), MailError> {
        let message = self.message(to, letter)?;
        let sending = async {
            match &self.transport {
                Transport::Smtp(t) => t
                    .send(message)
                    .await
                    .map(drop)
                    .map_err(|e| MailError::Send(self.scrub(&smtp_error(&e)))),
                Transport::File(dir) => write_eml(dir, &message.formatted()).await,
                Transport::Capture(outbox) => {
                    if let Some(reply) = outbox
                        .failure
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                    {
                        return Err(MailError::Send(reply));
                    }
                    outbox
                        .sent
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(Sent {
                            to: to.to_string(),
                            from: self.from.to_string(),
                            subject: letter.subject.clone(),
                            text: letter.text.clone(),
                            html: letter.html.clone(),
                            raw: String::from_utf8_lossy(&message.formatted()).into_owned(),
                        });
                    Ok(())
                }
            }
        };
        tokio::time::timeout(SEND_TIMEOUT, sending)
            .await
            .unwrap_or(Err(MailError::Timeout))
    }

    /// The MIME message: the plain-text part and, as its alternative, the HTML part with its
    /// inline images.
    pub fn message(&self, to: &str, letter: &Letter) -> Result<Message, MailError> {
        let to: Mailbox = to.trim().parse().map_err(|_| {
            MailError::Config(format!("\"{}\" is not an email address.", to.trim()))
        })?;
        let mut related = MultiPart::related().singlepart(SinglePart::html(letter.html.clone()));
        for (cid, kind, bytes) in template::IMAGES {
            let kind = ContentType::parse(kind).unwrap_or_else(|_| unreachable!("a known type"));
            related =
                related.singlepart(Attachment::new_inline(cid.into()).body(bytes.to_vec(), kind));
        }
        let body = MultiPart::alternative()
            .singlepart(SinglePart::plain(letter.text.clone()))
            .multipart(related);
        Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(letter.subject.clone())
            .multipart(body)
            .map_err(|e| MailError::Config(format!("Cannot build the message: {e}.")))
    }

    fn scrub(&self, msg: &str) -> String {
        let mut out = msg.to_string();
        for s in &self.redact {
            out = out.replace(s.as_str(), "…");
        }
        out
    }
}

/// The user name and password of an SMTP URL, raw and decoded, to strip from errors.
fn url_secrets(url: &str) -> Vec<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let Some((userinfo, _)) = authority.rsplit_once('@') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some((_, pass)) = userinfo.split_once(':') {
        out.push(pass.to_string());
        out.push(percent_decode(pass));
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The host and port of an SMTP URL, without its credentials.
fn smtp_url_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, h)| h)
        .to_string()
}

async fn write_eml(dir: &Path, raw: &[u8]) -> Result<(), MailError> {
    let failed = |e: std::io::Error| {
        MailError::Send(format!(
            "Cannot write the message to {}: {e}.",
            dir.display()
        ))
    };
    tokio::fs::create_dir_all(dir).await.map_err(failed)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let name = format!("{stamp}-{:08x}.eml", rand::random::<u32>());
    tokio::fs::write(dir.join(name), raw).await.map_err(failed)
}

/// An SMTP failure on one line, with the server's reply when there is one.
fn smtp_error(e: &lettre::transport::smtp::Error) -> String {
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        let m = s.to_string();
        if !msg.contains(&m) {
            msg = format!("{msg}: {m}");
        }
        src = s.source();
    }
    let one_line: Vec<&str> = msg.split_whitespace().collect();
    let mut line = one_line.join(" ");
    if let Some(first) = line.get(..1) {
        line = first.to_uppercase() + &line[1..];
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ses_smtp_password_matches_aws_derivation() {
        // The vector from the sibling product's tests, computed separately in Python
        // (hmac, hashlib) for this made-up key.
        let p = ses_smtp_password("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "us-east-1");
        assert_eq!(p, "BLBM/9hSUELfq8Gw+rU1YcBjkOxGbhT2XG763xVLGWL9");
        assert_ne!(
            p,
            ses_smtp_password("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "eu-west-1")
        );
    }

    fn ses(port: u16) -> Provider {
        Provider::Ses {
            region: "eu-west-1".into(),
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_access_key: Secret::new("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
            port,
        }
    }

    #[tokio::test]
    async fn providers_build_and_check_their_settings() {
        let m = Mailer::new(
            &ses(465),
            "Quark <noreply@example.com>",
            Some("quark.example.com".into()),
        )
        .unwrap();
        assert_eq!(m.describe(), "Amazon SES (eu-west-1)");
        assert_eq!(m.from(), "Quark <noreply@example.com>");
        assert!(Mailer::new(&ses(587), "noreply@example.com", None).is_ok());
        assert!(Mailer::new(&ses(25), "noreply@example.com", None).is_err());
        let mut bad = ses(465);
        if let Provider::Ses { region, .. } = &mut bad {
            *region = "mars-1".into();
        }
        assert!(Mailer::new(&bad, "noreply@example.com", None).is_err());
        assert!(Mailer::new(&ses(465), "not an address", None).is_err());

        let smtp = Provider::Smtp {
            host: "smtp.example.com".into(),
            port: 587,
            security: Security::Starttls,
            username: "ada".into(),
            password: Secret::new("hunter22"),
        };
        assert_eq!(
            Mailer::new(&smtp, "noreply@example.com", None)
                .unwrap()
                .describe(),
            "SMTP (smtp.example.com:587)"
        );
        let bad_host = Provider::Smtp {
            host: "smtp example".into(),
            port: 25,
            security: Security::None,
            username: String::new(),
            password: Secret::default(),
        };
        assert!(Mailer::new(&bad_host, "noreply@example.com", None).is_err());

        let url = Provider::SmtpUrl(Secret::new(
            "smtps://AKIAEXAMPLE%2Buser:BAbc%2Bdef%2Fghi%3D@email-smtp.us-east-1.amazonaws.com:465",
        ));
        let m = Mailer::new(&url, "noreply@example.com", None).unwrap();
        assert_eq!(
            m.describe(),
            "SMTP (email-smtp.us-east-1.amazonaws.com:465)"
        );
        assert!(
            !format!("{m:?}").contains("BAbc"),
            "debug output leaves the password out"
        );
        assert!(m.redact.contains(&"BAbc+def/ghi=".to_string()));
        let e = Mailer::new(
            &Provider::SmtpUrl(Secret::new("http://user:pw-secret@h")),
            "a@example.com",
            None,
        )
        .unwrap_err();
        assert!(!e.to_string().contains("pw-secret"), "{e}");
        let e = Mailer::new(
            &Provider::SmtpUrl(Secret::new("smtp://user:pw-secret@[bad")),
            "a@example.com",
            None,
        )
        .unwrap_err();
        assert!(!e.to_string().contains("pw-secret"), "{e}");
    }

    #[test]
    fn hello_names_come_from_the_site() {
        assert_eq!(
            hello_name("https://quark.example.com/", None).as_deref(),
            Some("quark.example.com")
        );
        assert_eq!(
            hello_name("http://Quark.Example.com:8080/x", None).as_deref(),
            Some("quark.example.com")
        );
        assert_eq!(
            hello_name("https://[::1]:8080", None).as_deref(),
            Some("::1")
        );
        assert_eq!(
            hello_name("https://a.example.com", Some(" relay.example.org ")).as_deref(),
            Some("relay.example.org")
        );
    }

    #[test]
    fn the_message_has_both_parts_and_its_inline_images() {
        let (m, _) = Mailer::capture("Quark <noreply@example.com>");
        let letter = test_letter("https://quark.example.com", "ada@example.com", "capture");
        let raw =
            String::from_utf8(m.message("ada@example.com", &letter).unwrap().formatted()).unwrap();
        for part in [
            "multipart/alternative",
            "multipart/related",
            "text/plain",
            "text/html",
            "image/jpeg",
            "image/png",
        ] {
            assert!(raw.contains(part), "missing {part}");
        }
        for (cid, _, _) in template::IMAGES {
            assert!(
                raw.contains(&format!("Content-ID: <{cid}>")),
                "missing {cid}"
            );
        }
        assert!(
            raw.len() < 120_000,
            "a whole message is {} bytes",
            raw.len()
        );
        assert!(m.message("not an address", &letter).is_err());
    }

    #[tokio::test]
    async fn capture_keeps_messages_and_can_fail() {
        let (m, outbox) = Mailer::capture("Quark <noreply@example.com>");
        let letter = test_letter("https://quark.example.com", "ada@example.com", "capture");
        m.send("ada@example.com", &letter).await.unwrap();
        let sent = outbox.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].to, "ada@example.com");
        assert_eq!(sent[0].subject, letter.subject);
        outbox.fail_with(Some("554 Message rejected: Email address is not verified."));
        let e = m.send("ada@example.com", &letter).await.unwrap_err();
        assert_eq!(
            e.to_string(),
            "554 Message rejected: Email address is not verified."
        );
        assert_eq!(outbox.take().len(), 1);
        assert!(outbox.sent().is_empty());
    }

    #[tokio::test]
    async fn the_file_transport_writes_eml_files() {
        let dir = tempfile::tempdir().unwrap();
        let m = Mailer::new(
            &Provider::File(dir.path().join("mail")),
            "Quark <noreply@example.com>",
            None,
        )
        .unwrap();
        let letter = test_letter("https://quark.example.com", "ada@example.com", "files");
        m.send("ada@example.com", &letter).await.unwrap();
        let files: Vec<_> = std::fs::read_dir(dir.path().join("mail"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(files.len(), 1);
        assert!(files[0].file_name().to_string_lossy().ends_with(".eml"));
        let raw = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(raw.contains("To: ada@example.com"));
    }

    #[tokio::test]
    async fn an_unreachable_server_fails_in_one_line() {
        // A port nothing listens on, on loopback: refused at once.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let smtp = Provider::Smtp {
            host: "127.0.0.1".into(),
            port,
            security: Security::None,
            username: "ada".into(),
            password: Secret::new("never-shown-password"),
        };
        let m = Mailer::new(&smtp, "noreply@example.com", None).unwrap();
        let letter = test_letter("https://quark.example.com", "ada@example.com", "smtp");
        let e = m.send("ada@example.com", &letter).await.unwrap_err();
        let s = e.to_string();
        assert!(!s.contains('\n') && !s.is_empty(), "{s}");
        assert!(!s.contains("never-shown-password"), "{s}");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%2Bb%2F%3D"), "a+b/=");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(
            url_secrets("smtps://u:p%2Bw@h:465"),
            vec!["p%2Bw".to_string(), "p+w".to_string()]
        );
        assert!(url_secrets("smtps://h:465").is_empty());
    }
}
