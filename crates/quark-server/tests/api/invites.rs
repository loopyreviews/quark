//! Invites: one link, one use, seven days.

use hyper::Method;
use serde_json::{Value, json};

use crate::{PASSWORD, Server, Session};

async fn invited(s: &Server, admin: &Session, username: &str) -> String {
    let r = s
        .post("/api/v1/users")
        .session(admin)
        .json(json!({"username": username}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    token_of(&r.json()["invite_url"])
}

fn token_of(url: &Value) -> String {
    url.as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn an_invite_sets_the_password_and_signs_in_once() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let token = invited(&s, &ada, "grace").await;
    // Without a password the account cannot sign in yet.
    assert_eq!(s.login("grace", PASSWORD).await.status, 401);

    let r = s.get(&format!("/api/v1/auth/invites/{token}")).send().await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["username"], "grace");
    assert_eq!(r.json()["created_by"], "ada");
    assert!(r.json().get("url").is_none());

    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": "short"}))
        .send()
        .await;
    assert_eq!(
        r.status, 422,
        "a short password is refused and the invite kept"
    );

    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": PASSWORD, "display_name": "Grace H"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["user"]["display_name"], "Grace H");
    let grace = r.session();
    assert_eq!(
        s.get("/api/v1/auth/me").session(&grace).send().await.status,
        200
    );
    assert_eq!(s.last_audit("auth.invite_accept").await.actor, "grace");

    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": "another-password"}))
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert_eq!(r.message(), "This invite was already used.");
    assert_eq!(
        s.get(&format!("/api/v1/auth/invites/{token}"))
            .send()
            .await
            .status,
        409
    );
    assert_eq!(s.login("grace", PASSWORD).await.status, 200);
}

#[tokio::test]
async fn invites_expire_after_seven_days() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let token = invited(&s, &ada, "grace").await;
    s.advance(7 * 86_400 + 1);
    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert_eq!(r.message(), "This invite has expired.");
}

#[tokio::test]
async fn a_new_link_replaces_the_old_and_resets_the_password() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let r = s
        .post("/api/v1/users/grace/invite")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200);
    let first = token_of(&r.json()["url"]);
    let r = s
        .post("/api/v1/users/grace/invite")
        .session(&ada)
        .send()
        .await;
    let second = token_of(&r.json()["url"]);
    assert_eq!(
        s.last_audit("user.invite").await.target.as_deref(),
        Some("grace")
    );

    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": first, "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 404, "the older link was replaced");
    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": second, "password": "a-brand-new-password"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        s.get("/api/v1/auth/me").session(&grace).send().await.status,
        401,
        "a reset ends old sessions"
    );
    assert_eq!(s.login("grace", PASSWORD).await.status, 401);
    assert_eq!(s.login("grace", "a-brand-new-password").await.status, 200);
}

#[tokio::test]
async fn disabled_people_cannot_accept() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let token = invited(&s, &ada, "grace").await;
    s.req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"status": "disabled"}))
        .send()
        .await;
    let r = s
        .post("/api/v1/auth/invites/accept")
        .json(json!({"token": token, "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 403);
}

#[tokio::test]
async fn racing_accepts_use_the_invite_once() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let token = invited(&s, &ada, "grace").await;
    let accept = |p: &'static str| {
        s.post("/api/v1/auth/invites/accept")
            .json(json!({"token": token, "password": p}))
            .send()
    };
    let (a, b, c) = tokio::join!(
        accept("first-password-1"),
        accept("second-password-2"),
        accept("third-password-3")
    );
    let mut statuses = [a.status, b.status, c.status];
    statuses.sort();
    assert_eq!(statuses, [200, 409, 409]);
    let winner = [
        ("first-password-1", a.status),
        ("second-password-2", b.status),
        ("third-password-3", c.status),
    ]
    .into_iter()
    .find(|(_, st)| *st == 200)
    .unwrap()
    .0;
    assert_eq!(s.login("grace", winner).await.status, 200);
}
