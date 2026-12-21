//! Signing in and out, failures, rate limits and session lifetimes.

use std::time::{Duration, Instant};

use quark_model::AuditOutcome;
use serde_json::json;

use crate::{PASSWORD, Server};

#[tokio::test]
async fn failures_never_say_which_part_was_wrong() {
    let s = Server::start().await;
    s.setup().await;

    let started = Instant::now();
    let wrong_password = s.login("ada", "not-the-password").await;
    let t_known = started.elapsed();
    let started = Instant::now();
    let unknown_user = s.login("nobody", "not-the-password").await;
    let t_unknown = started.elapsed();

    assert_eq!(wrong_password.status, 401);
    assert_eq!(unknown_user.status, 401);
    assert_eq!(wrong_password.message(), unknown_user.message());
    assert_eq!(wrong_password.code(), "unauthenticated");
    // Both do a full argon2 verification; neither answers early.
    assert!(t_unknown >= Duration::from_millis(5), "{t_unknown:?}");
    assert!(t_known >= Duration::from_millis(5), "{t_known:?}");

    let denied: Vec<_> = s
        .audit_log()
        .await
        .into_iter()
        .filter(|e| e.action == "auth.login" && e.outcome == AuditOutcome::Denied)
        .collect();
    assert_eq!(denied.len(), 2);
    assert!(
        denied.iter().all(|e| e.actor == "anonymous"),
        "the audit does not say which accounts exist"
    );
    assert!(
        denied
            .iter()
            .all(|e| !e.summary.contains("not-the-password")),
        "never a password"
    );

    let r = s.login("ADA@example.com", PASSWORD).await;
    assert_eq!(r.status, 200, "sign in by email, any case");
}

#[tokio::test]
async fn repeated_failures_back_off() {
    let s = Server::start().await;
    s.setup().await;
    for _ in 0..6 {
        assert_eq!(s.login("ada", "wrong-password-x").await.status, 401);
    }
    let r = s.login("ada", PASSWORD).await;
    assert_eq!(r.status, 429, "even the right password waits");
    assert_eq!(r.code(), "rate_limited");
    assert_eq!(r.header("retry-after"), Some("1"));
    assert_eq!(r.json()["error"]["retryable"], true);

    // An unknown account backs off the same way, so the limiter reveals nothing.
    for _ in 0..6 {
        s.login("nobody", "wrong-password-x").await;
    }
    assert_eq!(s.login("nobody", "wrong-password-x").await.status, 429);

    s.advance(2);
    let r = s.login("ada", PASSWORD).await;
    assert_eq!(r.status, 200, "{}", r.text());
    // Success clears the account's count.
    assert_eq!(s.login("ada", "wrong-password-x").await.status, 401);
}

#[tokio::test]
async fn disabled_accounts_cannot_sign_in() {
    let s = Server::start().await;
    let ada = s.setup().await;
    s.user(&ada, "grace", "member").await;
    let r = s
        .req(hyper::Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"status": "disabled"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    let r = s.login("grace", PASSWORD).await;
    assert_eq!(r.status, 401);
    assert_eq!(r.message(), "This account is disabled.");
    // A wrong password for a disabled account is just a wrong password.
    assert_eq!(
        s.login("grace", "wrong-password-x").await.message(),
        "The username or password is not right."
    );
}

#[tokio::test]
async fn logout_ends_the_session() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let r = s.post("/api/v1/auth/logout").session(&ada).send().await;
    assert_eq!(r.status, 204);
    assert!(r.set_cookies().iter().all(|c| c.contains("Max-Age=0")));
    let r = s.get("/api/v1/auth/me").session(&ada).send().await;
    assert_eq!(r.status, 401);
    assert_eq!(s.last_audit("auth.logout").await.actor, "ada");
}

#[tokio::test]
async fn sessions_slide_and_end() {
    let s = Server::start().await;
    let ada = s.setup().await;

    // Close together, uses do not touch the cookie.
    s.advance(60);
    let r = s.get("/api/v1/auth/me").session(&ada).send().await;
    assert_eq!(r.status, 200);
    assert!(r.set_cookies().is_empty());

    // Later, the expiry moves and the cookie is renewed with the same value.
    s.advance(10 * 60);
    let r = s.get("/api/v1/auth/me").session(&ada).send().await;
    assert_eq!(r.status, 200);
    let renewed = r.session();
    assert_eq!(renewed.cookie, ada.cookie);

    // Thirteen idle days later it still works, because the last use moved the expiry.
    s.advance(13 * 86_400);
    assert_eq!(
        s.get("/api/v1/auth/me").session(&ada).send().await.status,
        200
    );

    // Fifteen idle days end it, and the browser is told to drop the cookies.
    s.advance(15 * 86_400);
    let r = s.get("/api/v1/auth/me").session(&ada).send().await;
    assert_eq!(r.status, 401);
    assert_eq!(r.message(), "Your session has ended.");
    assert!(
        r.set_cookies()
            .iter()
            .any(|c| c.starts_with("quark_session=;"))
    );
}

#[tokio::test]
async fn sessions_end_thirty_days_after_sign_in_however_busy() {
    let s = Server::start().await;
    let ada = s.setup().await;
    for _ in 0..5 {
        s.advance(5 * 86_400);
        assert_eq!(
            s.get("/api/v1/auth/me").session(&ada).send().await.status,
            200
        );
    }
    s.advance(5 * 86_400);
    assert_eq!(
        s.get("/api/v1/auth/me").session(&ada).send().await.status,
        401
    );
}

#[tokio::test]
async fn changing_the_password_ends_other_sessions() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let other = s.login("ada", PASSWORD).await.session();

    let r = s
        .post("/api/v1/auth/password")
        .session(&ada)
        .json(json!({"current": "wrong-password-x", "new": "a-brand-new-password"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(r.json()["error"]["violations"][0]["field"], "current");

    let r = s
        .post("/api/v1/auth/password")
        .session(&ada)
        .json(json!({"current": PASSWORD, "new": "short"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(
        r.json()["error"]["violations"][0]["code"],
        "password_too_short"
    );

    let r = s
        .post("/api/v1/auth/password")
        .session(&ada)
        .json(json!({"current": PASSWORD, "new": "a-brand-new-password"}))
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(
        s.get("/api/v1/auth/me").session(&ada).send().await.status,
        200
    );
    assert_eq!(
        s.get("/api/v1/auth/me").session(&other).send().await.status,
        401
    );
    assert_eq!(s.login("ada", PASSWORD).await.status, 401);
    assert_eq!(s.login("ada", "a-brand-new-password").await.status, 200);
    let e = s.last_audit("auth.password").await;
    assert_eq!(e.outcome, AuditOutcome::Ok);
    assert!(!e.summary.contains("a-brand-new-password"));
}
