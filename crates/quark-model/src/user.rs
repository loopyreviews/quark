//! Users, sign-in, tokens and invites.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::mail::Delivery;
use crate::policy::{Policy, PolicyPatch, Role};
use crate::resources::DurationSecs;
use crate::usage::UsageSummary;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserStatus {
    #[default]
    Active,
    /// Signed out everywhere and refused at sign-in. Their work is stopped; their records stay.
    Disabled,
}

/// A user as the API returns them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The address is known to be theirs: an admin set it, or they opened a link mailed to it.
    /// Password reset links are mailed only to a confirmed address.
    #[serde(default)]
    pub email_confirmed: bool,
    pub display_name: String,
    /// The profile picture: a relative URL whose bytes never change. Absent when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub role: Role,
    pub status: UserStatus,
    /// What they may do: the role's policy with their overrides applied.
    pub policy: Policy,
    /// The fields of the policy set for this user alone.
    #[serde(default, skip_serializing_if = "PolicyPatch::is_empty")]
    pub overrides: PolicyPatch,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<DateTime<Utc>>,
}

/// The little of a user that everyone may see.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRef {
    pub username: String,
    pub display_name: String,
    /// See [`User::avatar_url`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub role: Role,
}

/// The largest profile picture accepted, in bytes.
pub const AVATAR_MAX_BYTES: usize = 512 * 1024;

/// A kind of profile picture the API accepts. The kind is read from the file's first bytes, never
/// taken from what a client says it sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarKind {
    Png,
    Jpeg,
    Webp,
}

impl AvatarKind {
    /// The kind `bytes` start like, if any.
    pub fn sniff(bytes: &[u8]) -> Option<AvatarKind> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(AvatarKind::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(AvatarKind::Jpeg)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(AvatarKind::Webp)
        } else {
            None
        }
    }

    pub const fn content_type(self) -> &'static str {
        match self {
            AvatarKind::Png => "image/png",
            AvatarKind::Jpeg => "image/jpeg",
            AvatarKind::Webp => "image/webp",
        }
    }

    pub fn from_content_type(s: &str) -> Option<AvatarKind> {
        match s {
            "image/png" => Some(AvatarKind::Png),
            "image/jpeg" => Some(AvatarKind::Jpeg),
            "image/webp" => Some(AvatarKind::Webp),
            _ => None,
        }
    }
}

/// Where `username`'s picture of `version` is served. Each upload has its own version, so the
/// bytes behind one URL never change and a browser may keep them.
pub fn avatar_url(username: &str, version: &str) -> String {
    format!("{}/users/{username}/avatar?v={version}", crate::API_PREFIX)
}

/// The signed-in user, with what they have used and how they are signed in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Me {
    pub user: User,
    pub usage: UsageSummary,
    /// Present when the request was authenticated by an API token rather than a browser session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<Token>,
    /// A change of their own address waiting for the link mailed to the new address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_email: Option<PendingEmail>,
}

/// A new address waiting to be confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEmail {
    pub email: String,
    pub expires_at: DateTime<Utc>,
}

/// Changing one's own address. Needs the current password.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeEmail {
    pub email: String,
    pub password: String,
}

/// What became of a change of address: waiting for the link mailed to it (email on), or made at
/// once (email off).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum EmailChange {
    Pending {
        email: String,
        expires_at: DateTime<Utc>,
    },
    Changed {
        email: String,
    },
}

/// The token of a link that confirms an address.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmEmail {
    pub token: String,
}

/// The address a link confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedEmail {
    pub username: String,
    pub email: String,
}

/// Asks for a password reset link by email. The answer is the same whatever the account.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgotPassword {
    /// A username or an email address.
    pub login: String,
}

/// An admin creating a user. With a password the account is ready; without, an invite link is returned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateUser {
    pub username: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub overrides: PolicyPatch,
    /// Email the invite link to `email` when email is on. Defaults to true.
    #[serde(default = "yes")]
    pub send_email: bool,
}

fn yes() -> bool {
    true
}

/// The result of creating a user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreatedUser {
    pub user: User,
    /// A one-time link for the user to choose their password, when none was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_url: Option<String>,
    /// Whether the link was emailed, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_email: Option<Delivery>,
}

/// Changes to a user. Users may change their own email and display name; the rest is for admins.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateUser {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<UserStatus>,
    /// Replaces the user's overrides as a whole. Send `{}` to clear them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<PolicyPatch>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    /// A username or an email address.
    pub login: String,
    pub password: String,
}

/// Creates the first admin on a fresh install.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    /// The setup token the server printed at first start, or was given in its configuration.
    pub setup_token: String,
    pub username: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePassword {
    pub current: String,
    pub new: String,
}

/// Accepts an invite or a password reset: the link's token and the password to set.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptInvite {
    pub token: String,
    pub password: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

/// The shortest password accepted.
pub const PASSWORD_MIN: usize = 10;

/// What a token may do, on top of what its owner may do. A token never exceeds its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Read everything the owner can read.
    Read,
    /// Create and change the owner's own work.
    Write,
    /// Use admin endpoints. Only has an effect for admins.
    Admin,
    /// Pull and push images. For `docker login`.
    Registry,
}

impl Scope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
            Scope::Admin => "admin",
            Scope::Registry => "registry",
        }
    }
}

impl std::str::FromStr for Scope {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "read" => Ok(Scope::Read),
            "write" => Ok(Scope::Write),
            "admin" => Ok(Scope::Admin),
            "registry" => Ok(Scope::Registry),
            other => Err(format!(
                "unknown scope \"{other}\"; use read, write, admin or registry"
            )),
        }
    }
}

/// An API token, without its secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub id: String,
    pub name: String,
    /// The first characters of the secret, to tell tokens apart.
    pub prefix: String,
    pub scopes: Vec<Scope>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateToken {
    pub name: String,
    /// Defaults to read and write.
    #[serde(default)]
    pub scopes: Vec<Scope>,
    /// How long it lasts. Without it the token does not expire.
    #[serde(default)]
    pub expires_in: Option<DurationSecs>,
}

/// A new token with its secret. The secret is shown this once and cannot be read again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedToken {
    #[serde(flatten)]
    pub token: Token,
    pub secret: String,
}

/// The prefix of every Quark API token, so secret scanners and people can recognise one.
pub const TOKEN_PREFIX: &str = "qk_";

/// What a link to choose a password is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InviteKind {
    /// The first password of a new account.
    #[default]
    Invite,
    /// A new password for an account that has one.
    Reset,
}

/// An invite or a password reset that has not been used yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub id: String,
    #[serde(default)]
    pub kind: InviteKind,
    pub username: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// Only present in the response that created it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether the link was emailed. Only present in the response that created it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<Delivery>,
}

/// Starts signing a command-line client in from a browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceStart {
    /// What to call the token that results, like the machine's hostname.
    pub client_name: String,
    #[serde(default)]
    pub scopes: Vec<Scope>,
}

/// What the client shows and polls with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCode {
    /// Kept by the client and used to poll. Never shown.
    pub device_code: String,
    /// Shown to the person, who confirms it in the browser.
    pub user_code: String,
    /// The page to open. It already carries the user code.
    pub verification_url: String,
    /// Seconds until the codes stop working.
    pub expires_in: u64,
    /// Seconds to wait between polls.
    pub interval: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePoll {
    pub device_code: String,
}

/// The answer to a poll.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DeviceGrant {
    /// Nobody has answered yet. Poll again after the interval.
    Pending,
    /// Approved. The token is returned this once.
    Approved {
        token: CreatedToken,
        username: String,
    },
    Denied,
    Expired,
}

/// Approves or denies a device code from the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceDecision {
    pub user_code: String,
    pub approve: bool,
}

/// What a pending device request is asking for, shown on the approval page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRequest {
    pub user_code: String,
    pub client_name: String,
    pub scopes: Vec<Scope>,
    pub expires_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_token_flattens_and_keeps_its_secret() {
        let t = CreatedToken {
            token: Token {
                id: "t-0000000000".into(),
                name: "laptop".into(),
                prefix: "qk_ab12".into(),
                scopes: vec![Scope::Read, Scope::Write],
                created_at: DateTime::parse_from_rfc3339("2026-12-20T00:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
                expires_at: None,
                last_used_at: None,
            },
            secret: "qk_ab12cd34".into(),
        };
        let v: serde_json::Value = serde_json::to_value(&t).unwrap();
        assert_eq!(v["name"], "laptop");
        assert_eq!(v["secret"], "qk_ab12cd34");
        assert_eq!(v["scopes"], serde_json::json!(["read", "write"]));
        assert_eq!(serde_json::from_value::<CreatedToken>(v).unwrap(), t);
    }

    #[test]
    fn device_grant_is_tagged_by_status() {
        assert_eq!(
            serde_json::to_string(&DeviceGrant::Pending).unwrap(),
            r#"{"status":"pending"}"#
        );
        assert_eq!(
            serde_json::from_str::<DeviceGrant>(r#"{"status":"expired"}"#).unwrap(),
            DeviceGrant::Expired
        );
    }

    #[test]
    fn pictures_are_known_by_their_first_bytes() {
        assert_eq!(
            AvatarKind::sniff(b"\x89PNG\r\n\x1a\nrest"),
            Some(AvatarKind::Png)
        );
        assert_eq!(
            AvatarKind::sniff(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(AvatarKind::Jpeg)
        );
        assert_eq!(
            AvatarKind::sniff(b"RIFF\x10\0\0\0WEBPVP8 "),
            Some(AvatarKind::Webp)
        );
        for bad in [
            &b"GIF89a"[..],
            b"RIFF\x10\0\0\0AVI ",
            b"RIFF",
            b"<svg xmlns=",
            b"",
        ] {
            assert_eq!(AvatarKind::sniff(bad), None, "{bad:?}");
        }
        assert_eq!(
            AvatarKind::from_content_type(AvatarKind::Webp.content_type()),
            Some(AvatarKind::Webp)
        );
        assert_eq!(avatar_url("ada", "0a1b"), "/api/v1/users/ada/avatar?v=0a1b");
    }

    #[test]
    fn scopes_parse() {
        assert_eq!("registry".parse::<Scope>().unwrap(), Scope::Registry);
        assert!("root".parse::<Scope>().is_err());
    }

    #[test]
    fn create_user_defaults_to_member() {
        let c: CreateUser = serde_json::from_str(r#"{"username":"grace"}"#).unwrap();
        assert_eq!(c.role, Role::Member);
        assert!(c.overrides.is_empty());
        assert!(c.send_email, "an invite is emailed unless asked not to");
        assert!(
            serde_json::from_str::<CreateUser>(r#"{"username":"grace","admin":true}"#).is_err()
        );
    }
}
