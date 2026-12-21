//! The messages Quark sends. Each is a plain-text part and an HTML part saying the same thing.
//!
//! Every function takes `site`, the server's address the links are built on, so no message names
//! a host of its own. Links come in whole, built by the caller.

use crate::Letter;
use crate::template::{Block, Email, render};

fn letter(subject: impl Into<String>, text: String, email: &Email) -> Letter {
    Letter {
        subject: subject.into(),
        text,
        html: render(email),
    }
}

fn duration(minutes: u64) -> String {
    match minutes {
        m if m % 1440 == 0 && m >= 1440 => plural(m / 1440, "day"),
        m if m % 60 == 0 && m >= 60 => plural(m / 60, "hour"),
        m => plural(m, "minute"),
    }
}

fn plural(n: u64, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

fn footer_text(site: &str) -> String {
    format!("\n--\nSent by Quark at {site}\n")
}

/// An invite: `inviter` made an account `username` and this link sets its password.
pub fn invite_letter(
    site: &str,
    inviter: &str,
    username: &str,
    link: &str,
    minutes: u64,
) -> Letter {
    let expiry = format!("The link works once and expires in {}.", duration(minutes));
    let lead = format!("{inviter} invited you to Quark.");
    let rest = format!("Choose a password to sign in as {username}.");
    let text = format!(
        "{lead} {rest}\n\n  {link}\n\n{expiry}\n{}",
        footer_text(site)
    );
    let blocks = [
        Block::Lede {
            avatar: Some(inviter),
            lead: &lead,
            rest: &rest,
        },
        Block::Button {
            label: "Choose password",
            url: link,
        },
        Block::Note(&expiry),
    ];
    let email = Email {
        preheader: &lead,
        title: "You're invited",
        blocks: &blocks,
        site,
    };
    letter("You're invited to Quark", text, &email)
}

/// A link an admin made for someone who has a password, to choose a new one.
pub fn admin_reset_letter(
    site: &str,
    admin: &str,
    username: &str,
    link: &str,
    minutes: u64,
) -> Letter {
    let expiry = format!("The link works once and expires in {}.", duration(minutes));
    let lead = format!("{admin} sent you a link to choose a new password.");
    let rest = format!("Use it to sign in as {username}.");
    let text = format!(
        "{lead} {rest}\n\n  {link}\n\n{expiry}\n{}",
        footer_text(site)
    );
    let blocks = [
        Block::Lede {
            avatar: Some(admin),
            lead: &lead,
            rest: &rest,
        },
        Block::Button {
            label: "Choose password",
            url: link,
        },
        Block::Note(&expiry),
    ];
    let email = Email {
        preheader: &lead,
        title: "Choose a new password",
        blocks: &blocks,
        site,
    };
    letter("Choose a new Quark password", text, &email)
}

/// A password reset someone asked for from the sign-in page.
pub fn reset_letter(site: &str, username: &str, link: &str, minutes: u64) -> Letter {
    let lead = format!("Choose a new password for {username}.");
    let rest = format!("The link works once and expires in {}.", duration(minutes));
    let note = "Didn't ask for this? Ignore this email: your password stays as it is.";
    let text = format!("{lead} {rest}\n\n  {link}\n\n{note}\n{}", footer_text(site));
    let blocks = [
        Block::Lede {
            avatar: None,
            lead: &lead,
            rest: &rest,
        },
        Block::Button {
            label: "Choose password",
            url: link,
        },
        Block::Note(note),
    ];
    let email = Email {
        preheader: &lead,
        title: "Reset your password",
        blocks: &blocks,
        site,
    };
    letter("Reset your Quark password", text, &email)
}

/// Tells someone their password was changed through a reset link.
pub fn password_changed_letter(site: &str, username: &str) -> Letter {
    let lead = format!("The password for {username} was changed.");
    let rest = "Every other session was signed out.";
    let note = "Didn't change it? Ask an admin to lock the account and check the audit log.";
    let text = format!("{lead} {rest}\n\n{note}\n{}", footer_text(site));
    let blocks = [
        Block::Lede {
            avatar: None,
            lead: &lead,
            rest,
        },
        Block::Note(note),
    ];
    let email = Email {
        preheader: &lead,
        title: "Password changed",
        blocks: &blocks,
        site,
    };
    letter("Your Quark password was changed", text, &email)
}

/// The link that confirms a new address, sent to that address.
pub fn email_confirm_letter(
    site: &str,
    username: &str,
    new_email: &str,
    link: &str,
    minutes: u64,
) -> Letter {
    let lead = format!("Confirm {new_email} for {username}.");
    let rest = format!("The link works once and expires in {}.", duration(minutes));
    let note = "Didn't ask for this? Ignore this email: nothing changes until the link is opened.";
    let text = format!("{lead} {rest}\n\n  {link}\n\n{note}\n{}", footer_text(site));
    let blocks = [
        Block::Lede {
            avatar: None,
            lead: &lead,
            rest: &rest,
        },
        Block::Button {
            label: "Confirm email",
            url: link,
        },
        Block::Note(note),
    ];
    let email = Email {
        preheader: &lead,
        title: "Confirm your email",
        blocks: &blocks,
        site,
    };
    letter("Confirm your email for Quark", text, &email)
}

/// Tells the old address that the account now uses another.
pub fn email_changed_letter(site: &str, username: &str, new_email: &str) -> Letter {
    let lead = format!("{username} now uses {new_email}.");
    let rest = "Password resets go there from now on.";
    let note = "Didn't change it? Ask an admin to lock the account and check the audit log.";
    let text = format!("{lead} {rest}\n\n{note}\n{}", footer_text(site));
    let blocks = [
        Block::Lede {
            avatar: None,
            lead: &lead,
            rest,
        },
        Block::Note(note),
    ];
    let email = Email {
        preheader: &lead,
        title: "Email changed",
        blocks: &blocks,
        site,
    };
    letter("Your Quark email changed", text, &email)
}

/// The admin's test email.
pub fn test_letter(site: &str, to: &str, via: &str) -> Letter {
    let host = crate::template::host_of(site);
    let lead = "Quark can send email.";
    let rest = "Invites and password resets will come from this address.";
    let note = "Sent because an admin pressed Send test in Quark's settings.";
    let text = format!(
        "{lead} {rest}\n\n  Server   {host}\n  Via      {via}\n  Sent to  {to}\n\n{note}\n{}",
        footer_text(site)
    );
    let rows = [("Server", host), ("Via", via), ("Sent to", to)];
    let blocks = [
        Block::Lede {
            avatar: None,
            lead,
            rest,
        },
        Block::Status {
            ok: "Delivered",
            rows: &rows,
        },
        Block::Note(note),
    ];
    let email = Email {
        preheader: lead,
        title: "Email works",
        blocks: &blocks,
        site,
    };
    letter("Quark test email", text, &email)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    const SITE: &str = "https://quark.example.com";

    fn all() -> Vec<(&'static str, Letter)> {
        vec![
            (
                "invite",
                invite_letter(
                    SITE,
                    "Ada Lovelace",
                    "grace",
                    "https://quark.example.com/invite/3f9c2a7e5b1d4c8a9e0f1a2b3c4d5e6f7a8b9c0d1e2",
                    7 * 1440,
                ),
            ),
            (
                "reset",
                reset_letter(
                    SITE,
                    "grace",
                    "https://quark.example.com/reset/7b1d4c8a9e0f1a2b3c4d5e6f7a8b9c0d1e23f9c2a7e5",
                    60,
                ),
            ),
            (
                "admin-reset",
                admin_reset_letter(
                    SITE,
                    "Ada Lovelace",
                    "grace",
                    "https://quark.example.com/reset/1a2b3c4d5e6f7a8b9c0d1e23f9c2a7e5b1d4c8a9e0f",
                    7 * 1440,
                ),
            ),
            ("password-changed", password_changed_letter(SITE, "grace")),
            (
                "email-confirm",
                email_confirm_letter(
                    SITE,
                    "grace",
                    "grace@newmail.example.com",
                    "https://quark.example.com/confirm-email/9e0f1a2b3c4d5e6f7a8b9c0d1e23f9c2a7e5b1d4c8a",
                    30,
                ),
            ),
            (
                "email-changed",
                email_changed_letter(SITE, "grace", "grace@newmail.example.com"),
            ),
            (
                "test",
                test_letter(SITE, "ada@example.com", "Amazon SES (eu-west-1)"),
            ),
        ]
    }

    #[test]
    fn every_letter_says_it_twice_and_links_both_times() {
        for (name, l) in all() {
            assert!(!l.subject.is_empty(), "{name}");
            assert!(
                l.text.contains("quark.example.com"),
                "{name}: the footer names the site"
            );
            assert!(l.html.contains("cid:header-light"), "{name}");
            if let Some(link) = l.text.split_whitespace().find(|w| {
                w.contains("/invite/") || w.contains("/reset/") || w.contains("/confirm-email/")
            }) {
                assert!(
                    l.html.contains(link),
                    "{name}: the HTML has the text's link"
                );
            }
        }
        let invite = &all()[0].1;
        assert!(invite.text.contains("expires in 7 days"));
        assert!(invite.text.contains("sign in as grace"));
        assert!(all()[1].1.text.contains("expires in 1 hour"));
        assert!(all()[4].1.text.contains("expires in 30 minutes"));
    }

    #[test]
    fn durations_read_as_english() {
        assert_eq!(duration(1), "1 minute");
        assert_eq!(duration(30), "30 minutes");
        assert_eq!(duration(60), "1 hour");
        assert_eq!(duration(90), "90 minutes");
        assert_eq!(duration(1440), "1 day");
        assert_eq!(duration(7 * 1440), "7 days");
    }

    /// `cargo test -p quark-mail write_email_previews -- --ignored` writes each email as a
    /// standalone HTML file, its images inlined, to look at in a browser. It prints the directory.
    #[test]
    #[ignore]
    fn write_email_previews() {
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let dir = std::env::var_os("QUARK_MAIL_PREVIEWS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/email-previews")
            });
        std::fs::create_dir_all(&dir).unwrap();
        for (name, l) in all() {
            let mut html = l.html.clone();
            for (cid, kind, bytes) in crate::template::IMAGES {
                html = html.replace(
                    &format!("cid:{cid}"),
                    &format!("data:{kind};base64,{}", b64(bytes)),
                );
            }
            std::fs::write(dir.join(format!("{name}.html")), html).unwrap();
            std::fs::write(dir.join(format!("{name}.txt")), &l.text).unwrap();
        }
        println!("{}", dir.display());
    }
}
