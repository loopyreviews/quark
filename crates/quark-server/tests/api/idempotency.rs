//! Idempotency keys: a retried create returns the first answer, even when the two race.

use serde_json::json;

use crate::{PASSWORD, Server};

#[tokio::test]
async fn a_retry_replays_the_first_answer() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let create = |name: &str| {
        s.post("/api/v1/tokens")
            .session(&ada)
            .header("idempotency-key", "retry-1")
            .json(json!({"name": name}))
    };
    let first = create("laptop").send().await;
    assert_eq!(first.status, 200);
    assert!(first.header("idempotent-replayed").is_none());
    let again = create("laptop").send().await;
    assert_eq!(again.status, 200);
    assert_eq!(again.header("idempotent-replayed"), Some("true"));
    assert_eq!(
        again.json(),
        first.json(),
        "the same token, secret included"
    );
    let list = s.get("/api/v1/tokens").session(&ada).send().await.json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    // The stored answer is sealed: the secret is not in the database in the clear.
    let secret = first.json()["secret"].as_str().unwrap().to_string();
    let db = std::fs::read(s.state.store.path()).unwrap();
    let wal = std::fs::read(s.state.store.path().with_extension("db-wal")).unwrap_or_default();
    for file in [db, wal] {
        assert!(!file.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }

    // The same key with a different request is a mistake, not a replay.
    let r = create("desktop").send().await;
    assert_eq!(r.status, 409);
    assert!(r.message().contains("Idempotency-Key"), "{}", r.message());

    // Keys belong to a user: grace's "retry-1" is her own.
    let grace = s.user(&ada, "grace", "member").await;
    let r = s
        .post("/api/v1/tokens")
        .session(&grace)
        .header("idempotency-key", "retry-1")
        .json(json!({"name": "laptop"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert!(r.header("idempotent-replayed").is_none());
}

#[tokio::test]
async fn failures_are_not_remembered() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let create = |name: &str| {
        s.post("/api/v1/users")
            .session(&ada)
            .header("idempotency-key", "make-grace")
            .json(json!({"username": name, "password": PASSWORD}))
    };
    let r = create("Grace!").send().await;
    assert_eq!(r.status, 422);
    let r = s
        .post("/api/v1/users")
        .session(&ada)
        .header("idempotency-key", "make-grace")
        .json(json!({"username": "Grace!", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 422, "a failure runs again rather than replaying");
    assert!(r.header("idempotent-replayed").is_none());
}

#[tokio::test]
async fn racing_requests_with_one_key_create_once() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let send = || {
        s.post("/api/v1/users")
            .session(&ada)
            .header("idempotency-key", "race")
            .json(json!({"username": "grace", "password": PASSWORD}))
            .send()
    };
    let (a, b, c, d) = tokio::join!(send(), send(), send(), send());
    for r in [&a, &b, &c, &d] {
        assert_eq!(r.status, 200, "{}", r.text());
        assert_eq!(r.json()["user"]["id"], a.json()["user"]["id"]);
    }
    let replayed = [&a, &b, &c, &d]
        .iter()
        .filter(|r| r.header("idempotent-replayed") == Some("true"))
        .count();
    assert_eq!(replayed, 3, "one ran, three waited for it and replayed");
    let created = s
        .audit_log()
        .await
        .into_iter()
        .filter(|e| e.action == "user.create")
        .count();
    assert_eq!(created, 1);
}

#[tokio::test]
async fn keys_are_checked() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let r = s
        .post("/api/v1/tokens")
        .session(&ada)
        .header("idempotency-key", &"k".repeat(300))
        .json(json!({"name": "x"}))
        .send()
        .await;
    assert_eq!(r.status, 400);
    // Without signing in, the key is not even looked at.
    let r = s
        .post("/api/v1/tokens")
        .header("idempotency-key", "k")
        .json(json!({"name": "x"}))
        .send()
        .await;
    assert_eq!(r.status, 401);
}
