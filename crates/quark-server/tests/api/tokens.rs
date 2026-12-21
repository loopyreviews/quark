//! API tokens: shown once, stored hashed, scoped, expiring and revocable.

use hyper::Method;
use serde_json::json;

use crate::Server;

#[tokio::test]
async fn a_token_is_shown_once_and_stored_hashed() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let r = s
        .post("/api/v1/tokens")
        .session(&ada)
        .json(json!({"name": " laptop "}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    let secret = v["secret"].as_str().unwrap();
    assert!(secret.starts_with("qk_") && secret.len() == 43, "{secret}");
    assert_eq!(v["name"], "laptop");
    assert_eq!(v["prefix"], &secret[..8]);
    assert_eq!(
        v["scopes"],
        json!(["read", "write"]),
        "read and write by default"
    );
    assert!(v.get("expires_at").is_none());

    let list = s.get("/api/v1/tokens").session(&ada).send().await.json();
    assert_eq!(list["items"][0]["name"], "laptop");
    assert!(
        list["items"][0].get("secret").is_none(),
        "listing never shows the secret"
    );

    let db = std::fs::read(s.state.store.path()).unwrap();
    let wal = std::fs::read(s.state.store.path().with_extension("db-wal")).unwrap_or_default();
    for file in [db, wal] {
        assert!(
            !file.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "only the hash is stored"
        );
    }
    assert!(!format!("{:?}", s.audit_log().await).contains(secret));

    let r = s
        .post("/api/v1/tokens")
        .session(&ada)
        .json(json!({"name": "laptop"}))
        .send()
        .await;
    assert_eq!(r.status, 409);
    for bad in [
        json!({"name": ""}),
        json!({"name": "x".repeat(65)}),
        json!({"name": "a", "expires_in": 0}),
    ] {
        let r = s
            .post("/api/v1/tokens")
            .session(&ada)
            .json(bad.clone())
            .send()
            .await;
        assert_eq!(r.status, 422, "{bad}");
    }
    let r = s
        .post("/api/v1/tokens")
        .session(&ada)
        .json(json!({"name": "a", "scopes": ["root"]}))
        .send()
        .await;
    assert_eq!(r.status, 400);
    assert!(
        r.message().contains("unknown variant `root`"),
        "{}",
        r.message()
    );
}

#[tokio::test]
async fn tokens_expire() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let r = s
        .post("/api/v1/tokens")
        .session(&ada)
        .json(json!({"name": "ci", "expires_in": "1h"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let secret = r.json()["secret"].as_str().unwrap().to_string();
    assert!(r.json()["expires_at"].is_string());
    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&secret).send().await.status,
        200
    );
    s.advance(3601);
    let r = s.get("/api/v1/auth/me").bearer(&secret).send().await;
    assert_eq!(r.status, 401);
    assert!(r.message().contains("expired"), "{}", r.message());
}

#[tokio::test]
async fn deleting_a_token_stops_it_at_once() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let secret = s.token(&grace, "laptop", &["read", "write"]).await;
    let id = s.get("/api/v1/tokens").session(&grace).send().await.json()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&secret).send().await.status,
        200
    );

    // Someone else's token does not exist for a member.
    let linus = s.user(&ada, "linus", "member").await;
    let r = s
        .req(Method::DELETE, &format!("/api/v1/tokens/{id}"))
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.status, 404);

    // A token can delete itself.
    let r = s
        .req(Method::DELETE, &format!("/api/v1/tokens/{id}"))
        .bearer(&secret)
        .send()
        .await;
    assert_eq!(r.status, 204);
    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&secret).send().await.status,
        401
    );
    assert_eq!(
        s.last_audit("token.delete").await.summary,
        "grace deleted their token \"laptop\"."
    );

    // An admin can delete anyone's.
    let other = s.token(&grace, "desktop", &["read"]).await;
    let id = s.get("/api/v1/tokens").session(&grace).send().await.json()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        s.req(Method::DELETE, &format!("/api/v1/tokens/{id}"))
            .session(&ada)
            .send()
            .await
            .status,
        204
    );
    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&other).send().await.status,
        401
    );
    assert_eq!(
        s.last_audit("token.delete").await.summary,
        "ada deleted grace's token \"desktop\"."
    );
}

#[tokio::test]
async fn last_use_is_recorded_without_a_write_per_request() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let secret = s.token(&ada, "laptop", &["read"]).await;
    let list = s.get("/api/v1/tokens").session(&ada).send().await.json();
    assert!(list["items"][0].get("last_used_at").is_none());
    let id = list["items"][0]["id"].as_str().unwrap().to_string();

    s.get("/api/v1/auth/me").bearer(&secret).send().await;
    let stored = s.state.store.token_by_id(&id).await.unwrap().unwrap();
    assert!(stored.last_used_at.is_none(), "not written yet");
    let list = s.get("/api/v1/tokens").session(&ada).send().await.json();
    assert!(
        list["items"][0]["last_used_at"].is_string(),
        "but already shown"
    );

    s.state.flush_token_use().await.unwrap();
    let stored = s.state.store.token_by_id(&id).await.unwrap().unwrap();
    assert!(stored.last_used_at.is_some());
}

#[tokio::test]
async fn tokens_page_newest_first() {
    let s = Server::start().await;
    let ada = s.setup().await;
    for name in ["a", "b", "c"] {
        s.token(&ada, name, &["read"]).await;
        s.advance(1);
    }
    let page = s
        .get("/api/v1/tokens?limit=2")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(page["items"][0]["name"], "c");
    assert_eq!(page["items"][1]["name"], "b");
    let cursor = page["next_cursor"].as_str().unwrap();
    let page = s
        .get(&format!("/api/v1/tokens?limit=2&cursor={cursor}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["name"], "a");
    let r = s
        .get("/api/v1/tokens?cursor=nonsense")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 400);
}
