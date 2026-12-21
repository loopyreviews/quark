//! Email: invites by mail, forgotten passwords, confirmed changes of address and the settings.
//! Everything goes through the capture transport; nothing leaves the process.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use hyper::Method;
use quark_mail::{Outbox, Sent};
use serde_json::{Value, json};

use crate::{PASSWORD, Server, Session};

const SES_SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
const SMTP_PASSWORD: &str = "smtp-password-never-shown";

/// Every log line any test in this binary writes, so a test can look for secrets in them.
fn logs() -> Arc<Mutex<Vec<u8>>> {
    static LOGS: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();
    LOGS.get_or_init(|| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        #[derive(Clone)]
        struct W(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for W {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let w = W(buf.clone());
        let _ = tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::DEBUG)
                .with_writer(move || w.clone())
                .finish(),
        );
        buf
    })
    .clone()
}

/// Waits for the outbox to hold `n` messages: some are sent in the background.
async fn wait_for(outbox: &Outbox, n: usize) -> Vec<Sent> {
    for _ in 0..200 {
        let sent = outbox.sent();
        if sent.len() >= n {
            return sent;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("expected {n} messages, have {}", outbox.sent().len());
}

/// Gives background work a moment, then checks nothing more was sent.
async fn settle_and_count(outbox: &Outbox) -> usize {
    tokio::time::sleep(Duration::from_millis(150)).await;
    outbox.sent().len()
}

/// The first link in a message's text that goes to `path`.
fn link_in(sent: &Sent, path: &str) -> String {
    sent.text
        .split_whitespace()
        .find(|w| w.contains(path))
        .unwrap_or_else(|| panic!("no {path} link in {:?}", sent.text))
        .to_string()
}

fn token_of(link: &str) -> String {
    link.rsplit('/').next().unwrap().to_string()
}

async fn server_with_mail() -> (Server, Session, Outbox) {
    let s = Server::start().await;
    let outbox = s
        .state
        .mail
        .capture_environment("Quark <noreply@example.com>");
    let ada = s.setup().await;
    (s, ada, outbox)
}

async fn create(s: &Server, admin: &Session, body: Value) -> Value {
    let r = s
        .post("/api/v1/users")
        .session(admin)
        .json(body)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

// --------------------------------------------------------------------------------------------
// Invites

#[tokio::test]
async fn an_invite_is_emailed_and_its_link_returned() {
    let (s, ada, outbox) = server_with_mail().await;
    let created = create(
        &s,
        &ada,
        json!({"username": "grace", "email": "grace@example.com"}),
    )
    .await;
    assert_eq!(
        created["invite_email"],
        json!({"status": "sent", "to": "grace@example.com"})
    );
    let url = created["invite_url"].as_str().unwrap();
    let sent = outbox.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "grace@example.com");
    assert_eq!(sent[0].subject, "You're invited to Quark");
    assert_eq!(
        link_in(&sent[0], "/invite/"),
        url,
        "the mail carries the link the admin sees"
    );
    assert!(sent[0].html.contains(url));
    assert!(url.starts_with(&s.state.config.link("/invite/")));
    assert!(
        created["user"]["email_confirmed"].as_bool().unwrap(),
        "an admin's address is confirmed"
    );

    let audit = s.last_audit("user.create").await;
    assert!(
        audit.summary.contains("emailed the link"),
        "{}",
        audit.summary
    );
    assert!(
        !audit.summary.contains(&token_of(url)),
        "no token in the audit log"
    );

    // The link works: grace sets her password with it.
    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token_of(url), "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        settle_and_count(&outbox).await,
        1,
        "accepting an invite mails nothing more"
    );

    // A new link for someone with a password is a reset, mailed as one.
    let r = s
        .post("/api/v1/users/grace/invite")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["kind"], "reset");
    assert_eq!(r.json()["email"]["status"], "sent");
    let url = r.json()["url"].as_str().unwrap().to_string();
    assert!(url.contains("/reset/"), "{url}");
    let sent = outbox.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].subject, "Choose a new Quark password");
    assert_eq!(link_in(&sent[1], "/reset/"), url);
}

#[tokio::test]
async fn a_failed_invite_email_is_reported_and_the_link_still_returned() {
    let (s, ada, outbox) = server_with_mail().await;
    outbox.fail_with(Some("554 Message rejected: Email address is not verified."));
    let created = create(
        &s,
        &ada,
        json!({"username": "grace", "email": "grace@example.com"}),
    )
    .await;
    assert_eq!(
        created["invite_email"],
        json!({"status": "failed", "to": "grace@example.com", "error": "554 Message rejected: Email address is not verified."})
    );
    assert!(created["invite_url"].as_str().unwrap().contains("/invite/"));
    let audit = s.last_audit("user.create").await;
    assert!(audit.summary.contains("failed"), "{}", audit.summary);

    let r = s
        .post("/api/v1/users/grace/invite")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["email"]["status"], "failed");
    assert!(r.json()["url"].is_string());
}

#[tokio::test]
async fn an_invite_is_not_emailed_when_email_is_off_there_is_no_address_or_none_is_wanted() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let info = s.get("/api/v1/info").send().await.json();
    assert_eq!(info["features"]["email"], false);
    let created = create(
        &s,
        &ada,
        json!({"username": "grace", "email": "grace@example.com"}),
    )
    .await;
    assert_eq!(created["invite_email"], json!({"status": "off"}));
    assert!(created["invite_url"].is_string());

    let outbox = s
        .state
        .mail
        .capture_environment("Quark <noreply@example.com>");
    let info = s.get("/api/v1/info").send().await.json();
    assert_eq!(info["features"]["email"], true);
    let created = create(&s, &ada, json!({"username": "linus"})).await;
    assert_eq!(created["invite_email"], json!({"status": "no_address"}));
    let created = create(
        &s,
        &ada,
        json!({"username": "alan", "email": "alan@example.com", "send_email": false}),
    )
    .await;
    assert_eq!(created["invite_email"], json!({"status": "skipped"}));
    let r = s
        .post("/api/v1/users/alan/invite?send_email=false")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.json()["email"], json!({"status": "skipped"}));
    let created = create(
        &s,
        &ada,
        json!({"username": "edsger", "password": PASSWORD, "email": "e@example.com"}),
    )
    .await;
    assert!(
        created.get("invite_email").is_none(),
        "no invite, nothing to say"
    );
    assert_eq!(settle_and_count(&outbox).await, 0);
}

// --------------------------------------------------------------------------------------------
// Forgotten passwords

async fn forgot(s: &Server, login: &str) -> (u16, String) {
    let r = s
        .post("/api/v1/auth/password/forgot")
        .json(json!({"login": login}))
        .send()
        .await;
    (r.status, r.text())
}

#[tokio::test]
async fn forgot_password_answers_the_same_for_every_account() {
    let (s, ada, outbox) = server_with_mail().await;
    s.user(&ada, "grace", "member").await;
    s.req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"email": "grace@example.com"}))
        .send()
        .await;
    s.user(&ada, "linus", "member").await; // no address
    s.user(&ada, "alan", "member").await;
    s.req(Method::PATCH, "/api/v1/users/alan")
        .session(&ada)
        .json(json!({"email": "alan@example.com", "status": "disabled"}))
        .send()
        .await;
    create(
        &s,
        &ada,
        json!({"username": "edsger", "email": "edsger@example.com", "send_email": false}),
    )
    .await; // no password yet

    let answers: Vec<_> = [
        "grace",
        "nobody",
        "nobody@example.com",
        "linus",
        "alan",
        "edsger",
    ]
    .iter()
    .map(|l| forgot(&s, l))
    .collect();
    let mut answers = futures::future::join_all(answers).await;
    let first = answers.remove(0);
    assert_eq!(first.0, 202, "{}", first.1);
    for a in answers {
        assert_eq!(a, first, "the same status and body whatever the account");
    }
    let sent = wait_for(&outbox, 1).await;
    assert_eq!(
        settle_and_count(&outbox).await,
        1,
        "only grace can get a reset link"
    );
    assert_eq!(sent[0].to, "grace@example.com");
    assert_eq!(sent[0].subject, "Reset your Quark password");
    assert!(sent[0].text.contains("expires in 1 hour"));

    let denied: Vec<_> = s
        .audit_log()
        .await
        .into_iter()
        .filter(|e| e.action == "auth.password_reset")
        .collect();
    assert_eq!(denied.len(), 6);
    for e in &denied {
        assert!(
            !e.summary.contains("/reset/"),
            "no link in the audit log: {}",
            e.summary
        );
    }
    // An email address typed as the login finds the same account.
    let r = forgot(&s, "GRACE@example.com").await;
    assert_eq!(r.0, 202);
    wait_for(&outbox, 2).await;
}

#[tokio::test]
async fn a_reset_link_works_once_ends_sessions_and_says_so() {
    let (s, ada, outbox) = server_with_mail().await;
    let grace = s.user(&ada, "grace", "member").await;
    s.req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"email": "grace@example.com"}))
        .send()
        .await;
    let pending = s
        .post("/api/v1/auth/email")
        .session(&grace)
        .json(json!({"email": "linus@example.com", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(pending.status, 202);
    assert_eq!(
        me(&s, &grace).await["pending_email"]["email"],
        "linus@example.com"
    );
    outbox.take();

    assert_eq!(forgot(&s, "grace").await.0, 202);
    let sent = wait_for(&outbox, 1).await;
    let link = link_in(&sent[0], "/reset/");
    assert!(link.starts_with(&s.state.config.link("/reset/")));
    let token = token_of(&link);

    let r = s.get(&format!("/api/v1/auth/invites/{token}")).send().await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["kind"], "reset");
    assert_eq!(r.json()["username"], "grace");

    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": "a-brand-new-password"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(me(&s, &r.session()).await.get("pending_email").is_none());
    assert_eq!(
        s.get("/api/v1/auth/me").session(&grace).send().await.status,
        401,
        "the old session ended"
    );
    assert_eq!(s.login("grace", "a-brand-new-password").await.status, 200);
    let sent = wait_for(&outbox, 2).await;
    assert_eq!(sent[1].to, "grace@example.com");
    assert_eq!(sent[1].subject, "Your Quark password was changed");

    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": "yet-another-password"}))
        .send()
        .await;
    assert_eq!(r.status, 409, "once only");

    // A fresh link expires after an hour.
    assert_eq!(forgot(&s, "grace").await.0, 202);
    let sent = wait_for(&outbox, 3).await;
    let token = token_of(&link_in(&sent[2], "/reset/"));
    s.advance(3601);
    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": "yet-another-password"}))
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert_eq!(r.message(), "This invite has expired.");
}

#[tokio::test]
async fn forgot_password_is_limited_and_needs_email() {
    let s = Server::start().await;
    let _ada = s.setup().await;
    let (status, _) = forgot(&s, "ada").await;
    assert_eq!(status, 501, "email is off");

    s.state
        .mail
        .capture_environment("Quark <noreply@example.com>");
    for _ in 0..3 {
        assert_eq!(forgot(&s, "ada").await.0, 202);
    }
    assert_eq!(
        forgot(&s, "ADA").await.0,
        429,
        "per login, whatever its case"
    );
    // Per client address: ten in a quarter of an hour, across logins.
    for i in 0..6 {
        assert_eq!(forgot(&s, &format!("someone{i}")).await.0, 202);
    }
    assert_eq!(forgot(&s, "someone-else").await.0, 429);
    s.advance(3601);
    assert_eq!(forgot(&s, "ada").await.0, 202);
    let r = s
        .post("/api/v1/auth/password/forgot")
        .json(json!({"login": "  "}))
        .send()
        .await;
    assert_eq!(r.status, 422);
}

// --------------------------------------------------------------------------------------------
// Changing one's own address

async fn me(s: &Server, who: &Session) -> Value {
    s.get("/api/v1/auth/me").session(who).send().await.json()
}

#[tokio::test]
async fn a_new_address_takes_effect_from_its_link_and_the_old_one_is_told() {
    let (s, ada, outbox) = server_with_mail().await;
    let grace = s.user(&ada, "grace", "member").await;
    s.req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"email": "grace@example.com"}))
        .send()
        .await;

    let r = s
        .post("/api/v1/auth/email")
        .session(&grace)
        .json(json!({"email": "grace@new.example.com", "password": "wrong-password"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(r.json()["error"]["violations"][0]["field"], "password");

    let r = s
        .post("/api/v1/auth/email")
        .session(&grace)
        .json(json!({"email": "grace@new.example.com", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 202, "{}", r.text());
    assert_eq!(r.json()["status"], "pending");
    let m = me(&s, &grace).await;
    assert_eq!(
        m["user"]["email"], "grace@example.com",
        "nothing changes yet"
    );
    assert_eq!(m["pending_email"]["email"], "grace@new.example.com");

    let sent = outbox.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "grace@new.example.com");
    let link = link_in(&sent[0], "/confirm-email/");
    assert!(link.starts_with(&s.state.config.link("/confirm-email/")));

    // A profile edit must leave the existing address in place until confirmation.
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&grace)
        .json(json!({"email": "GRACE@example.com", "display_name": "Grace"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["email"], "grace@example.com");
    assert_eq!(r.json()["display_name"], "Grace");
    for email in ["linus@example.com", ""] {
        let r = s
            .req(Method::PATCH, "/api/v1/users/grace")
            .session(&grace)
            .json(json!({"email": email}))
            .send()
            .await;
        assert_eq!(r.status, 409);
    }

    let r = s
        .post("/api/v1/auth/email/confirm")
        .json(json!({"token": token_of(&link)}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        r.json(),
        json!({"username": "grace", "email": "grace@new.example.com"})
    );
    let m = me(&s, &grace).await;
    assert_eq!(m["user"]["email"], "grace@new.example.com");
    assert_eq!(m["user"]["email_confirmed"], true);
    assert!(m.get("pending_email").is_none());
    let sent = wait_for(&outbox, 2).await;
    assert_eq!(sent[1].to, "grace@example.com", "the old address is told");
    assert_eq!(sent[1].subject, "Your Quark email changed");
    for body in [&sent[1].text, &sent[1].html] {
        assert!(!body.contains(&token_of(&link)));
        assert!(!body.contains("/confirm-email/"));
    }

    let r = s
        .post("/api/v1/auth/email/confirm")
        .json(json!({"token": token_of(&link)}))
        .send()
        .await;
    assert_eq!(r.status, 409, "once only");
    let audit = s.last_audit("auth.email_confirm").await;
    assert!(!audit.summary.contains(&token_of(&link)));
}

#[tokio::test]
async fn a_change_can_be_cancelled_replaced_and_expires() {
    let (s, ada, outbox) = server_with_mail().await;
    let grace = s.user(&ada, "grace", "member").await;
    let start = |email: &'static str| {
        s.post("/api/v1/auth/email")
            .session(&grace)
            .json(json!({"email": email, "password": PASSWORD}))
            .send()
    };
    assert_eq!(start("g1@example.com").await.status, 202);
    assert_eq!(start("g2@example.com").await.status, 202);
    let sent = outbox.sent();
    let first = token_of(&link_in(&sent[0], "/confirm-email/"));
    let second = token_of(&link_in(&sent[1], "/confirm-email/"));
    assert_eq!(
        me(&s, &grace).await["pending_email"]["email"],
        "g2@example.com",
        "one per account"
    );
    let confirm = |t: String| {
        s.post("/api/v1/auth/email/confirm")
            .json(json!({"token": t}))
            .send()
    };
    assert_eq!(
        confirm(first).await.status,
        409,
        "the replaced link is dead"
    );

    let r = s
        .req(Method::DELETE, "/api/v1/auth/email")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 204);
    assert!(me(&s, &grace).await.get("pending_email").is_none());
    assert_eq!(
        confirm(second).await.status,
        409,
        "a cancelled link is dead"
    );

    assert_eq!(start("g3@example.com").await.status, 202);
    let third = token_of(&link_in(&outbox.sent()[2], "/confirm-email/"));
    s.advance(30 * 60);
    assert!(me(&s, &grace).await.get("pending_email").is_none());
    assert_eq!(
        confirm(third).await.status,
        409,
        "thirty minutes and no more"
    );
    assert!(me(&s, &grace).await["user"].get("email").is_none());

    // An admin's change is immediate and drops the person's own.
    assert_eq!(start("g4@example.com").await.status, 202);
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"email": "grace@example.com"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["email_confirmed"], true);
    assert!(me(&s, &grace).await.get("pending_email").is_none());
}

#[tokio::test]
async fn a_stolen_session_cannot_take_the_account_over_by_email() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;

    // While email is off, grace (or whoever holds her session) sets an address at once, as
    // before. It is not confirmed.
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&grace)
        .json(json!({"email": "mallory@example.com"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["email_confirmed"], false);

    // Email is turned on later. A reset to that address is not sent.
    let outbox = s
        .state
        .mail
        .capture_environment("Quark <noreply@example.com>");
    assert_eq!(forgot(&s, "grace").await.0, 202);
    assert_eq!(settle_and_count(&outbox).await, 0);
    let e = s.last_audit("auth.password_reset").await;
    assert!(e.summary.contains("not confirmed"), "{}", e.summary);

    // The session alone cannot point the account at a new address: that needs the password.
    let r = s
        .post("/api/v1/auth/email")
        .session(&grace)
        .json(json!({"email": "mallory@example.net", "password": "guessing"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    // Nor can a token, whatever it carries.
    let token = s.token(&grace, "laptop", &["read", "write"]).await;
    let r = s
        .post("/api/v1/auth/email")
        .bearer(&token)
        .json(json!({"email": "mallory@example.net", "password": PASSWORD}))
        .send()
        .await;
    assert!(matches!(r.status, 401 | 403), "{}", r.status);
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .bearer(&token)
        .json(json!({"email": "mallory@example.net"}))
        .send()
        .await;
    assert_eq!(
        r.status, 409,
        "with email on, PATCH does not change one's own address"
    );
    assert_eq!(settle_and_count(&outbox).await, 0);

    // Grace confirms the address she has, with her password and the link.
    let r = s
        .post("/api/v1/auth/email")
        .session(&grace)
        .json(json!({"email": "mallory@example.com", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 202, "{}", r.text());
    let link = link_in(&wait_for(&outbox, 1).await[0], "/confirm-email/");
    let r = s
        .post("/api/v1/auth/email/confirm")
        .json(json!({"token": token_of(&link)}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(me(&s, &grace).await["user"]["email_confirmed"], true);
    assert_eq!(
        settle_and_count(&outbox).await,
        1,
        "no notice: the address did not move"
    );
    assert_eq!(forgot(&s, "grace").await.0, 202);
    wait_for(&outbox, 2).await;
}

#[tokio::test]
async fn with_email_off_a_change_is_immediate() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let r = s
        .post("/api/v1/auth/email")
        .session(&grace)
        .json(json!({"email": "grace@example.com", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        r.json(),
        json!({"status": "changed", "email": "grace@example.com"})
    );
    let m = me(&s, &grace).await;
    assert_eq!(m["user"]["email"], "grace@example.com");
    assert_eq!(m["user"]["email_confirmed"], false);
    let r = s
        .post("/api/v1/auth/email")
        .session(&grace)
        .json(json!({"email": "ada@example.com", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 409, "taken");
}

#[tokio::test]
async fn asking_for_addresses_is_limited_before_it_says_who_has_them() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let ask = || async {
        s.post("/api/v1/auth/email")
            .session(&grace)
            .json(json!({"email": "ada@example.com", "password": PASSWORD}))
            .send()
            .await
    };
    for n in 0..5 {
        assert_eq!(ask().await.status, 409, "attempt {n}");
    }
    // The sixth in an hour is refused without a word about the address.
    let r = ask().await;
    assert_eq!(r.status, 429, "{}", r.text());
    assert!(!r.text().contains("already has"), "{}", r.text());
}

#[tokio::test]
async fn all_address_change_requests_share_one_hourly_allowance() {
    let (s, ada, outbox) = server_with_mail().await;
    let grace = s.user(&ada, "grace", "member").await;
    let change = |email: &str, password: &str| {
        s.post("/api/v1/auth/email")
            .session(&grace)
            .json(json!({"email": email, "password": password}))
            .send()
    };
    assert_eq!(change("", PASSWORD).await.status, 422);
    assert_eq!(change("grace@example.com", "typo").await.status, 422);
    for _ in 0..3 {
        assert_eq!(change("ada@example.com", PASSWORD).await.status, 409);
    }
    assert_eq!(change("grace@example.com", PASSWORD).await.status, 429);
    assert!(outbox.sent().is_empty());
    s.advance(3600);
    assert_eq!(change("grace@example.com", PASSWORD).await.status, 202);
    assert_eq!(outbox.sent().len(), 1);
}

// --------------------------------------------------------------------------------------------
// Settings

fn ses(secret: Option<&str>) -> Value {
    let mut v = json!({
        "provider": "ses",
        "from": "Quark <noreply@example.com>",
        "region": "eu-west-1",
        "access_key_id": "AKIAIOSFODNN7EXAMPLE",
    });
    if let Some(s) = secret {
        v["secret_access_key"] = json!(s);
    }
    v
}

#[tokio::test]
async fn settings_are_sealed_never_shown_and_tested() {
    let logs = logs();
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let outbox = s.state.mail.redirect_saved();

    let r = s.get("/api/v1/settings/mail").session(&ada).send().await;
    assert_eq!(r.json()["source"], "off");
    assert_eq!(
        s.get("/api/v1/settings/mail")
            .session(&grace)
            .send()
            .await
            .status,
        403,
        "admins only"
    );

    let r = s
        .req(Method::PUT, "/api/v1/settings/mail")
        .session(&ada)
        .json(ses(None))
        .send()
        .await;
    assert_eq!(r.status, 422, "the first save needs the secret");
    assert_eq!(
        r.json()["error"]["violations"][0]["field"],
        "secret_access_key"
    );
    let r = s
        .req(Method::PUT, "/api/v1/settings/mail")
        .session(&ada)
        .json(json!({"provider": "ses", "from": "nobody", "region": "mars-1", "access_key_id": "x", "secret_access_key": SES_SECRET}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    let fields: Vec<_> = r.json()["error"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["field"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(fields, ["from", "region", "access_key_id"]);

    let r = s
        .req(Method::PUT, "/api/v1/settings/mail")
        .session(&ada)
        .json(ses(Some(SES_SECRET)))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let view = r.json();
    assert_eq!(view["source"], "settings");
    assert_eq!(view["provider"], "ses");
    assert_eq!(view["has_secret"], true);
    assert_eq!(view["via"], "Amazon SES (eu-west-1)");
    assert_eq!(view["ses"]["port"], 465);

    // At rest: sealed, not the key.
    let row = s.state.store.mail_settings().await.unwrap().unwrap();
    assert!(!String::from_utf8_lossy(&row.sealed).contains(SES_SECRET));
    assert!(!row.config.contains(SES_SECRET));
    let info = s.get("/api/v1/info").session(&grace).send().await.json();
    assert_eq!(info["features"]["email"], true);

    // Saving again without the secret keeps it.
    let r = s
        .req(Method::PUT, "/api/v1/settings/mail")
        .session(&ada)
        .json(ses(None))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());

    // The test email goes to the admin's own address.
    let r = s
        .post("/api/v1/settings/mail/test")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        r.json(),
        json!({"to": "ada@example.com", "via": "Amazon SES (eu-west-1)"})
    );
    assert_eq!(outbox.sent()[0].subject, "Quark test email");
    outbox.fail_with(Some("535 Authentication Credentials Invalid"));
    let r = s
        .post("/api/v1/settings/mail/test")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 503);
    assert_eq!(
        r.message(),
        "535 Authentication Credentials Invalid",
        "the mail server's answer"
    );
    assert_eq!(r.json()["error"]["retryable"], false);
    outbox.fail_with(None);

    // SMTP, and back off.
    let r = s
        .req(Method::PUT, "/api/v1/settings/mail")
        .session(&ada)
        .json(json!({"provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com", "port": 587, "username": "quark", "password": SMTP_PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        r.json()["smtp"],
        json!({"host": "smtp.example.com", "port": 587, "security": "starttls", "username": "quark"})
    );
    let r = s
        .req(Method::PUT, "/api/v1/settings/mail")
        .session(&ada)
        .json(json!({"provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com", "port": 587, "username": "someone"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "the password saved for SMTP carries over");

    // Nothing anyone can read carries a secret: answers, the audit log, the logs.
    let mut seen = String::new();
    for path in [
        "/api/v1/settings/mail",
        "/api/v1/info",
        "/api/v1/audit?limit=200",
        "/api/v1/settings",
    ] {
        seen.push_str(&s.get(path).session(&ada).send().await.text());
    }
    for e in s.audit_log().await {
        seen.push_str(&e.summary);
    }
    let logged = String::from_utf8_lossy(&logs.lock().unwrap()).to_string();
    assert!(
        logged.contains("535 Authentication Credentials Invalid"),
        "the failure is logged"
    );
    seen.push_str(&logged);
    for secret in [
        SES_SECRET,
        SMTP_PASSWORD,
        &quark_mail::ses_smtp_password(SES_SECRET, "eu-west-1"),
    ] {
        assert!(!seen.contains(secret), "a secret showed");
    }

    let r = s
        .req(Method::DELETE, "/api/v1/settings/mail")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204);
    assert_eq!(
        s.get("/api/v1/settings/mail")
            .session(&ada)
            .send()
            .await
            .json()["source"],
        "off"
    );
    assert_eq!(
        s.post("/api/v1/settings/mail/test")
            .session(&ada)
            .send()
            .await
            .status,
        501
    );
}

#[tokio::test]
async fn the_environment_wins_and_its_settings_are_read_only() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let r = s
        .req(Method::PUT, "/api/v1/settings/mail")
        .session(&ada)
        .json(ses(Some(SES_SECRET)))
        .send()
        .await;
    assert_eq!(r.status, 200);
    let outbox = s.state.mail.capture_environment("Quark <env@example.com>");
    let view = s
        .get("/api/v1/settings/mail")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(view["source"], "environment");
    assert_eq!(view["from"], "Quark <env@example.com>");
    for r in [
        s.req(Method::PUT, "/api/v1/settings/mail")
            .session(&ada)
            .json(ses(Some(SES_SECRET)))
            .send()
            .await,
        s.req(Method::DELETE, "/api/v1/settings/mail")
            .session(&ada)
            .send()
            .await,
    ] {
        assert_eq!(r.status, 409);
        assert!(r.message().contains("read-only"), "{}", r.message());
    }
    // Mail goes through the environment's mailer, not the saved one.
    let r = s
        .post("/api/v1/settings/mail/test")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(outbox.sent()[0].from, "Quark <env@example.com>");
}

#[tokio::test]
async fn saved_settings_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let config = quark_server::Config::for_tests(dir.path(), crate::SETUP_TOKEN);
    let open = || async {
        let store = quark_store::Store::open(dir.path()).await.unwrap();
        let (state, _) = quark_server::AppState::new(quark_server::state::Parts {
            store,
            config: config.clone(),
            cluster: Arc::new(quark_server::cluster::FakeCluster::scripted()),
            clock: Arc::new(quark_server::clock::SystemClock),
        })
        .await
        .unwrap();
        state
    };
    let state = open().await;
    let req: quark_model::SetMailSettings = serde_json::from_value(ses(Some(SES_SECRET))).unwrap();
    let row = quark_server::mail::seal(&state, &req, None, "ada").unwrap();
    quark_server::mail::save(&state, &row).await.unwrap();
    state.store.close().await;
    let state = open().await;
    assert!(state.mail.is_on());
    assert_eq!(
        state.mail.view().via.as_deref(),
        Some("Amazon SES (eu-west-1)")
    );
}
