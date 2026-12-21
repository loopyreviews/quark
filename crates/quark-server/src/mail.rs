//! Email: which mailer is in use, the settings an admin saves, and sending.
//!
//! Two sources, the environment winning: `QUARK_MAIL_*` ([`crate::config::MailConfig`]), which
//! makes the settings read-only, or what an admin saved, kept in `mail_settings` with its secret
//! sealed under the master key. Neither secret ever leaves: [`Mail::view`] says only whether one
//! is saved.
//!
//! Sends are logged when they fail, with the mail server's answer but never the message or a link.

use std::sync::RwLock;

use quark_mail::{Letter, Mailer, Outbox, Provider, Secret, Security};
use quark_model::{
    Delivery, MailProvider, MailSettings, MailSource, SesSettings, SetMailSettings, SmtpSecurity,
    SmtpSettings,
};
use quark_store::MailSettingsRow;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::state::AppState;

/// The purpose the saved secret is sealed for.
const SEAL_PURPOSE: &str = "mail-settings";

/// A mailer and what to show about it.
#[derive(Clone, Debug)]
pub struct Active {
    pub mailer: Mailer,
    pub view: MailSettings,
}

/// The mailers this server has. See the module's documentation.
#[derive(Debug, Default)]
pub struct Mail {
    env: RwLock<Option<Active>>,
    saved: RwLock<Option<Active>>,
    /// For tests: mailers built from saved settings send into this outbox.
    redirect: RwLock<Option<Outbox>>,
}

fn read<T: Clone>(l: &RwLock<T>) -> T {
    l.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn write<T>(l: &RwLock<T>, v: T) {
    *l.write().unwrap_or_else(|e| e.into_inner()) = v;
}

/// The non-secret fields of saved settings, as stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Stored {
    from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ses: Option<SesSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    smtp: Option<SmtpSettings>,
}

fn security(s: SmtpSecurity) -> Security {
    match s {
        SmtpSecurity::Tls => Security::Tls,
        SmtpSecurity::Starttls => Security::Starttls,
        SmtpSecurity::None => Security::None,
    }
}

fn environment_view(c: &crate::config::MailConfig, mailer: &Mailer) -> MailSettings {
    let (provider, ses) = match &c.provider {
        Provider::Ses {
            region,
            access_key_id,
            port,
            ..
        } => (
            MailProvider::Ses,
            Some(SesSettings {
                region: region.clone(),
                access_key_id: access_key_id.clone(),
                port: *port,
            }),
        ),
        Provider::Smtp { .. } | Provider::SmtpUrl(_) => (MailProvider::Smtp, None),
        Provider::File(_) => (MailProvider::File, None),
    };
    MailSettings {
        source: MailSource::Environment,
        provider: Some(provider),
        from: Some(mailer.from()),
        via: Some(mailer.describe().to_string()),
        ses,
        smtp: None,
        has_secret: !matches!(c.provider, Provider::File(_)),
        updated_by: None,
        updated_at: None,
    }
}

fn off() -> MailSettings {
    MailSettings {
        source: MailSource::Off,
        provider: None,
        from: None,
        via: None,
        ses: None,
        smtp: None,
        has_secret: false,
        updated_by: None,
        updated_at: None,
    }
}

impl Mail {
    /// The environment's mailer, if it configures one. The settings were checked when the
    /// configuration was read.
    pub fn new(config: &Config) -> anyhow::Result<Mail> {
        let mail = Mail::default();
        if let Some(c) = &config.mail {
            let mailer = Mailer::new(&c.provider, &c.from, c.helo.clone())
                .map_err(|e| anyhow::anyhow!("QUARK_MAIL: {e}"))?;
            let view = environment_view(c, &mailer);
            write(&mail.env, Some(Active { mailer, view }));
        }
        Ok(mail)
    }

    /// The mailer in use, the environment's first.
    pub fn active(&self) -> Option<Active> {
        read(&self.env).or_else(|| read(&self.saved))
    }

    pub fn mailer(&self) -> Option<Mailer> {
        self.active().map(|a| a.mailer)
    }

    /// Whether email is on.
    pub fn is_on(&self) -> bool {
        self.active().is_some()
    }

    /// Whether the environment configures email, which makes the saved settings read-only.
    pub fn from_environment(&self) -> bool {
        read(&self.env).is_some()
    }

    /// The settings as an admin sees them.
    pub fn view(&self) -> MailSettings {
        self.active().map(|a| a.view).unwrap_or_else(off)
    }

    /// For tests: email as if the environment configured it, sending into the returned outbox.
    pub fn capture_environment(&self, from: &str) -> Outbox {
        let (mailer, outbox) = Mailer::capture(from);
        let view = MailSettings {
            source: MailSource::Environment,
            provider: Some(MailProvider::File),
            from: Some(mailer.from()),
            via: Some("capture".into()),
            has_secret: false,
            ..off()
        };
        write(&self.env, Some(Active { mailer, view }));
        outbox
    }

    /// For tests: what saved settings send goes into the returned outbox instead.
    pub fn redirect_saved(&self) -> Outbox {
        let outbox = Outbox::default();
        write(&self.redirect, Some(outbox.clone()));
        if let Some(mut a) = read(&self.saved) {
            a.mailer = a.mailer.into_outbox(&outbox);
            write(&self.saved, Some(a));
        }
        outbox
    }

    fn set_saved(&self, active: Option<Active>) {
        let active = active.map(|mut a| {
            if let Some(outbox) = read(&self.redirect) {
                a.mailer = a.mailer.into_outbox(&outbox);
            }
            a
        });
        write(&self.saved, active);
    }
}

/// Builds the mailer for saved settings and what to show about them.
fn build(state: &AppState, row: &MailSettingsRow) -> anyhow::Result<Active> {
    let stored: Stored = serde_json::from_str(&row.config)?;
    let secret = String::from_utf8(
        state
            .keys
            .open(SEAL_PURPOSE, &row.sealed)
            .map_err(|e| anyhow::anyhow!("{e}"))?,
    )?;
    let (provider, kind) = match (row.provider.as_str(), &stored.ses, &stored.smtp) {
        ("ses", Some(ses), _) => (
            Provider::Ses {
                region: ses.region.clone(),
                access_key_id: ses.access_key_id.clone(),
                secret_access_key: Secret::new(secret.clone()),
                port: ses.port,
            },
            MailProvider::Ses,
        ),
        ("smtp", _, Some(smtp)) => (
            Provider::Smtp {
                host: smtp.host.clone(),
                port: smtp.port,
                security: security(smtp.security),
                username: smtp.username.clone(),
                password: Secret::new(secret.clone()),
            },
            MailProvider::Smtp,
        ),
        (other, _, _) => {
            anyhow::bail!("the saved email settings are of an unknown kind \"{other}\"")
        }
    };
    let helo = quark_mail::hello_name(&state.config.link(""), None);
    let mailer = Mailer::new(&provider, &stored.from, helo)?;
    let view = MailSettings {
        source: MailSource::Settings,
        provider: Some(kind),
        from: Some(stored.from.clone()),
        via: Some(mailer.describe().to_string()),
        ses: stored.ses,
        smtp: stored.smtp,
        has_secret: !secret.is_empty(),
        updated_by: Some(row.updated_by.clone()),
        updated_at: Some(row.updated_at),
    };
    Ok(Active { mailer, view })
}

/// Reads the saved settings into the server. Settings that cannot be opened (another master key,
/// a damaged row) leave email off and say so in the log.
pub async fn load(state: &AppState) -> anyhow::Result<()> {
    let row = state.store.mail_settings().await?;
    let active = match row {
        None => None,
        Some(row) => match build(state, &row) {
            Ok(a) => Some(a),
            Err(e) => {
                tracing::warn!(error = %e, "the saved email settings cannot be used; email is off until they are saved again");
                None
            }
        },
    };
    state.mail.set_saved(active);
    Ok(())
}

/// What is wrong with settings to save, field by field.
pub type Violations = Vec<quark_model::Violation>;

/// Checks `req` and seals it. `previous` is what was saved before, whose secret a request
/// without one keeps.
pub fn seal(
    state: &AppState,
    req: &SetMailSettings,
    previous: Option<&MailSettingsRow>,
    by: &str,
) -> Result<MailSettingsRow, Violations> {
    use quark_model::Violation;
    let mut v = Vec::new();
    let previous_secret = |provider: &str| -> Option<String> {
        let row = previous.filter(|r| r.provider == provider)?;
        let plain = state.keys.open(SEAL_PURPOSE, &row.sealed).ok()?;
        String::from_utf8(plain).ok()
    };
    let check_from = |v: &mut Vec<Violation>, from: &str| {
        if let Err(e) = quark_mail::parse_from(from) {
            v.push(Violation::new("from", "invalid_from", e.to_string()));
        }
    };
    let (provider, stored, secret) = match req {
        SetMailSettings::Ses {
            from,
            region,
            access_key_id,
            secret_access_key,
            port,
        } => {
            check_from(&mut v, from);
            if !quark_mail::SES_REGIONS.contains(&region.trim()) {
                v.push(Violation::new(
                    "region",
                    "invalid_region",
                    "Choose an AWS region with an SES SMTP endpoint.",
                ));
            }
            if !crate::config::valid_access_key_id(access_key_id.trim()) {
                v.push(Violation::new(
                    "access_key_id",
                    "invalid_access_key_id",
                    "Use the IAM user's access key ID: 16 to 128 letters and digits, like AKIA….",
                ));
            }
            if !matches!(port, 465 | 587) {
                v.push(Violation::new(
                    "port",
                    "invalid_port",
                    "Use 465 (TLS) or 587 (STARTTLS).",
                ));
            }
            let secret = match secret_access_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(s) if s.len() > 128 || s.chars().any(char::is_whitespace) => {
                    v.push(Violation::new(
                        "secret_access_key",
                        "invalid_secret",
                        "That is not a secret access key: at most 128 characters, no spaces.",
                    ));
                    String::new()
                }
                Some(s) => s.to_string(),
                None => previous_secret("ses").unwrap_or_else(|| {
                    v.push(Violation::new(
                        "secret_access_key",
                        "required",
                        "Enter the IAM user's secret access key.",
                    ));
                    String::new()
                }),
            };
            let stored = Stored {
                from: from.trim().to_string(),
                ses: Some(SesSettings {
                    region: region.trim().to_string(),
                    access_key_id: access_key_id.trim().to_string(),
                    port: *port,
                }),
                smtp: None,
            };
            ("ses", stored, secret)
        }
        SetMailSettings::Smtp {
            from,
            host,
            port,
            security,
            username,
            password,
        } => {
            check_from(&mut v, from);
            let host = host.trim().to_ascii_lowercase();
            if !quark_mail::valid_host(&host) {
                v.push(Violation::new(
                    "host",
                    "invalid_host",
                    "Enter the SMTP server's host name, like smtp.example.com.",
                ));
            }
            if *port == 0 {
                v.push(Violation::new(
                    "port",
                    "invalid_port",
                    "Use a port from 1 to 65535, usually 587 or 465.",
                ));
            }
            let username = username.trim().to_string();
            if username.len() > 256 || username.chars().any(char::is_control) {
                v.push(Violation::new(
                    "username",
                    "invalid_username",
                    "Use a username of at most 256 characters.",
                ));
            }
            let secret = match password.as_deref().filter(|p| !p.is_empty()) {
                Some(p) if p.len() > 512 => {
                    v.push(Violation::new(
                        "password",
                        "invalid_password",
                        "Use a password of at most 512 characters.",
                    ));
                    String::new()
                }
                Some(p) => p.to_string(),
                None if username.is_empty() => String::new(),
                None => previous_secret("smtp")
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| {
                        v.push(Violation::new(
                            "password",
                            "required",
                            "Enter the password for this username, or clear the username.",
                        ));
                        String::new()
                    }),
            };
            if username.is_empty() && !secret.is_empty() && password.is_some() {
                v.push(Violation::new(
                    "username",
                    "required",
                    "Enter the username this password is for.",
                ));
            }
            let secret = if username.is_empty() {
                String::new()
            } else {
                secret
            };
            let stored = Stored {
                from: from.trim().to_string(),
                ses: None,
                smtp: Some(SmtpSettings {
                    host,
                    port: *port,
                    security: *security,
                    username,
                }),
            };
            ("smtp", stored, secret)
        }
    };
    if !v.is_empty() {
        return Err(v);
    }
    Ok(MailSettingsRow {
        provider: provider.into(),
        config: serde_json::to_string(&stored).unwrap_or_default(),
        sealed: state.keys.seal(SEAL_PURPOSE, secret.as_bytes()),
        updated_by: by.into(),
        updated_at: state.now(),
    })
}

/// Saves settings and starts using them. The caller checked that the environment does not own
/// email.
pub async fn save(state: &AppState, row: &MailSettingsRow) -> anyhow::Result<MailSettings> {
    let active = build(state, row)?;
    state.store.put_mail_settings(row).await?;
    let view = active.view.clone();
    state.mail.set_saved(Some(active));
    Ok(view)
}

/// Removes the saved settings, turning email off unless the environment configures it.
pub async fn remove(state: &AppState) -> anyhow::Result<bool> {
    let removed = state.store.delete_mail_settings().await?;
    state.mail.set_saved(None);
    Ok(removed)
}

/// The server's address, for links in the footer.
pub fn site(state: &AppState) -> String {
    state.config.link("")
}

/// Sends `letter` to `to` now, waiting for the mail server. `what` names the message in the log.
pub async fn send(
    state: &AppState,
    to: &str,
    letter: &Letter,
    what: &'static str,
) -> Result<(), String> {
    let Some(mailer) = state.mail.mailer() else {
        return Err("Email is off.".into());
    };
    mailer.send(to, letter).await.map_err(|e| {
        tracing::warn!(message = what, error = %e, "an email did not send");
        e.to_string()
    })
}

/// Sends `letter` in the background, logging a failure.
pub fn send_later(state: &AppState, to: String, letter: Letter, what: &'static str) {
    let state = state.clone();
    tokio::spawn(async move {
        let _ = send(&state, &to, &letter, what).await;
    });
}

/// Sends `letter` to `to` when it is wanted and possible, and says how it went.
pub async fn deliver(
    state: &AppState,
    wanted: bool,
    to: Option<&str>,
    letter: impl FnOnce() -> Letter,
    what: &'static str,
) -> Delivery {
    if !wanted {
        return Delivery::Skipped;
    }
    if !state.mail.is_on() {
        return Delivery::Off;
    }
    let Some(to) = to else {
        return Delivery::NoAddress;
    };
    match send(state, to, &letter(), what).await {
        Ok(()) => Delivery::Sent { to: to.into() },
        Err(error) => Delivery::Failed {
            to: to.into(),
            error,
        },
    }
}
