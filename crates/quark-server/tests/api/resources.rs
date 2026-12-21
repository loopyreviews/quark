//! Secrets and volumes: values are never returned, and nothing in use is deleted.

use super::*;

#[tokio::test]
async fn secrets_are_sealed_and_kept_while_used() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let linus = s.user(&ada, "linus", "member").await;
    let r = s
        .req(Method::PUT, "/api/v1/secrets/hf-token")
        .session(&grace)
        .json(json!({"value": "hf_not_a_real_token"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(!r.text().contains("hf_not_a_real_token"));
    let r = s.get("/api/v1/secrets").session(&grace).send().await;
    assert_eq!(r.json()[0]["name"], "hf-token");
    assert!(!r.text().contains("hf_not_a_real_token"));
    assert!(
        s.get("/api/v1/secrets")
            .session(&linus)
            .send()
            .await
            .json()
            .as_array()
            .unwrap()
            .is_empty()
    );
    let r = s
        .req(Method::PUT, "/api/v1/secrets/Bad%20Name")
        .session(&grace)
        .json(json!({"value": "x"}))
        .send()
        .await;
    assert_eq!(r.code(), "validation_failed", "{}", r.text());

    let r = s.post("/api/v1/jobs").session(&grace).json(json!({
        "name": "t", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"},
        "secrets": [{"name": "hf-token", "env": "HF_TOKEN"}],
    })).send().await;
    assert_eq!(r.status, 201, "{}", r.text());
    let r = s
        .req(Method::DELETE, "/api/v1/secrets/hf-token")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "conflict", "{}", r.text());
    s.post("/api/v1/jobs/t/cancel").session(&grace).send().await;
    let r = s
        .req(Method::DELETE, "/api/v1/secrets/hf-token")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    let r = s
        .req(Method::DELETE, "/api/v1/secrets/hf-token")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "not_found");
}

#[tokio::test]
async fn volumes_are_made_by_a_mount_and_kept_while_mounted() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let r = s.post("/api/v1/jobs").session(&grace).json(json!({
        "name": "t", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"},
        "volumes": [{"name": "data", "path": "/data", "size": "10Gi"}],
    })).send().await;
    assert_eq!(r.status, 201, "{}", r.text());
    let r = s.get("/api/v1/volumes").session(&grace).send().await;
    assert_eq!(r.json()[0]["name"], "data", "{}", r.text());
    let r = s
        .req(Method::DELETE, "/api/v1/volumes/data")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "conflict", "{}", r.text());
    s.post("/api/v1/jobs/t/cancel").session(&grace).send().await;
    let r = s
        .req(Method::DELETE, "/api/v1/volumes/data")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(
        s.req(Method::DELETE, "/api/v1/volumes/data")
            .session(&grace)
            .send()
            .await
            .code(),
        "not_found"
    );
}
