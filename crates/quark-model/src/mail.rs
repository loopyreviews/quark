//! Email: how a message went, and the settings an admin sees and saves.
//!
//! Secrets go in ([`SetMailSettings`]) and never come out: [`MailSettings`] says only whether one
//! is saved.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// How an email went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Delivery {
    /// The mail server took it for `to`.
    Sent { to: String },
    /// The mail server refused or did not answer. `error` is its answer, in one line.
    Failed { to: String, error: String },
    /// Not sent: this server does not send email.
    Off,
    /// Not sent: the account has no email address.
    NoAddress,
    /// Not sent: the request asked for no email.
    Skipped,
}

impl Delivery {
    pub fn is_sent(&self) -> bool {
        matches!(self, Delivery::Sent { .. })
    }
}

/// Where email goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailProvider {
    /// Amazon SES through its SMTP interface.
    Ses,
    Smtp,
    /// Each message written to a directory as a file. Only the environment sets this.
    File,
}

/// Who configured email.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailSource {
    /// The server's environment (`QUARK_MAIL_*`). The settings are read-only.
    Environment,
    /// An admin, from the API or the dashboard.
    Settings,
    /// Nobody: email is off.
    Off,
}

/// How an SMTP connection is secured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmtpSecurity {
    /// Implicit TLS, usually on port 465.
    Tls,
    /// STARTTLS, required, usually on port 587.
    #[default]
    Starttls,
    /// Plain text: only for a relay on a trusted network.
    None,
}

/// The Amazon SES fields, without the secret access key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SesSettings {
    pub region: String,
    pub access_key_id: String,
    /// 465 (TLS) or 587 (STARTTLS).
    pub port: u16,
}

/// The SMTP fields, without the password.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    pub security: SmtpSecurity,
    /// Empty when the server takes mail without a login.
    #[serde(default)]
    pub username: String,
}

/// The email settings as an admin sees them. Never a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailSettings {
    pub source: MailSource,
    /// Absent while email is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<MailProvider>,
    /// The from address, which may carry a name: `Quark <noreply@example.com>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// What mail goes through, in words: "Amazon SES (eu-west-1)".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ses: Option<SesSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smtp: Option<SmtpSettings>,
    /// A secret (the SES secret access key or the SMTP password) is saved.
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

impl MailSettings {
    pub fn enabled(&self) -> bool {
        self.source != MailSource::Off
    }
}

/// Email settings to save. A secret left out keeps the one saved for the same provider.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub enum SetMailSettings {
    Ses {
        from: String,
        region: String,
        access_key_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret_access_key: Option<String>,
        #[serde(default = "ses_port")]
        port: u16,
    },
    Smtp {
        from: String,
        host: String,
        port: u16,
        #[serde(default)]
        security: SmtpSecurity,
        #[serde(default)]
        username: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        password: Option<String>,
    },
}

fn ses_port() -> u16 {
    465
}

impl std::fmt::Debug for SetMailSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SetMailSettings::Ses { from, region, .. } => f
                .debug_struct("Ses")
                .field("from", from)
                .field("region", region)
                .finish_non_exhaustive(),
            SetMailSettings::Smtp {
                from, host, port, ..
            } => f
                .debug_struct("Smtp")
                .field("from", from)
                .field("host", host)
                .field("port", port)
                .finish_non_exhaustive(),
        }
    }
}

/// A test email that went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailTest {
    pub to: String,
    pub via: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deliveries_are_tagged_by_status() {
        let d = Delivery::Failed {
            to: "grace@example.com".into(),
            error: "554 Message rejected".into(),
        };
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            serde_json::json!({"status": "failed", "to": "grace@example.com", "error": "554 Message rejected"})
        );
        assert_eq!(
            serde_json::to_string(&Delivery::NoAddress).unwrap(),
            r#"{"status":"no_address"}"#
        );
        assert!(!Delivery::Off.is_sent());
    }

    #[test]
    fn settings_to_save_read_by_provider_and_refuse_strangers() {
        let s: SetMailSettings = serde_json::from_str(
            r#"{"provider":"ses","from":"noreply@example.com","region":"eu-west-1","access_key_id":"AKIAIOSFODNN7EXAMPLE"}"#,
        )
        .unwrap();
        match &s {
            SetMailSettings::Ses {
                port,
                secret_access_key,
                ..
            } => {
                assert_eq!(*port, 465);
                assert!(secret_access_key.is_none());
            }
            SetMailSettings::Smtp { .. } => panic!("not smtp"),
        }
        let s: SetMailSettings = serde_json::from_str(
            r#"{"provider":"smtp","from":"noreply@example.com","host":"smtp.example.com","port":587,"password":"hunter22"}"#,
        )
        .unwrap();
        assert!(
            !format!("{s:?}").contains("hunter22"),
            "debug output leaves secrets out"
        );
        assert!(
            serde_json::from_str::<SetMailSettings>(
                r#"{"provider":"smtp","from":"a@example.com","host":"h","port":25,"pasword":"x"}"#
            )
            .is_err(),
            "a misspelt field is an error"
        );
        assert!(serde_json::from_str::<SetMailSettings>(r#"{"provider":"file"}"#).is_err());
    }
}
