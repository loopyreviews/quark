//! The events stream: who hears what, and when it ends.

use std::time::Duration;

use hyper::Method;
use serde_json::json;

use crate::Server;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(300);

#[tokio::test]
async fn admins_hear_everything_members_their_own_and_the_platforms() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let linus = s.user(&ada, "linus", "member").await;

    let mut admin = s.get("/api/v1/events").session(&ada).stream().await;
    let mut member = s.get("/api/v1/events").session(&grace).stream().await;
    assert_eq!(admin.status, 200);
    assert_eq!(member.status, 200);

    // linus changes his own account: ada hears it, grace does not.
    s.req(Method::PATCH, "/api/v1/users/linus")
        .session(&linus)
        .json(json!({"display_name": "Linus T"}))
        .send()
        .await;
    let e = admin.next_event(WAIT).await.unwrap();
    assert_eq!(e["topic"], "users");
    assert_eq!(e["owner"], "linus");
    assert!(member.next_event(QUIET).await.is_none());

    // grace's own change reaches her.
    s.req(Method::PATCH, "/api/v1/users/grace")
        .session(&grace)
        .json(json!({"display_name": "Grace H"}))
        .send()
        .await;
    assert_eq!(member.next_event(WAIT).await.unwrap()["owner"], "grace");
    assert_eq!(admin.next_event(WAIT).await.unwrap()["owner"], "grace");

    // Platform changes reach everyone.
    s.req(Method::PUT, "/api/v1/settings")
        .session(&ada)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        member.next_event(WAIT).await.unwrap(),
        json!({"topic": "settings"})
    );
    assert_eq!(
        admin.next_event(WAIT).await.unwrap(),
        json!({"topic": "settings"})
    );
}

#[tokio::test]
async fn the_stream_opens_with_a_comment_before_anything_changes() {
    // A proxy that holds a response's headers until its first bytes would otherwise keep a browser
    // waiting for the first change or the keepalive before it counts the stream as open.
    let s = Server::start().await;
    let ada = s.setup().await;
    let mut stream = s.get("/api/v1/events").session(&ada).stream().await;
    assert_eq!(stream.status, 200);
    // And one that collects a response before passing it on (nginx) is told not to.
    assert_eq!(stream.headers["x-accel-buffering"], "no");
    let text = stream.read_until("\n\n", WAIT).await;
    assert_eq!(text, ": open\n\n");
    // It is a comment, not a change: a listener hears nothing until something changes.
    assert!(stream.next_event(QUIET).await.is_none());

    s.req(Method::PUT, "/api/v1/settings")
        .session(&ada)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        stream.next_event(WAIT).await.unwrap(),
        json!({"topic": "settings"})
    );
}

#[tokio::test]
async fn disabling_someone_ends_their_stream() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let token = s.token(&grace, "laptop", &["read"]).await;
    let mut by_session = s.get("/api/v1/events").session(&grace).stream().await;
    let mut by_token = s.get("/api/v1/events").bearer(&token).stream().await;
    assert_eq!(by_token.status, 200);

    s.req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"status": "disabled"}))
        .send()
        .await;
    assert!(by_session.ends_within(WAIT).await);
    assert!(by_token.ends_within(WAIT).await);
}

#[tokio::test]
async fn the_stream_needs_the_read_scope() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let registry = s.token(&ada, "docker", &["registry"]).await;
    let r = s.get("/api/v1/events").bearer(&registry).send().await;
    assert_eq!(r.status, 403);
}
