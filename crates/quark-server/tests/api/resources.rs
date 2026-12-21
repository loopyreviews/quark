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
async fn a_mount_that_cannot_be_made_is_refused_and_makes_no_volume() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    // What the refusal names, for one mount of a job.
    let refused = async |mount: serde_json::Value| -> Vec<(String, String)> {
        let r = s.post("/api/v1/jobs").session(&grace).json(json!({
            "name": "t", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"},
            "volumes": [mount],
        })).send().await;
        assert_eq!(r.code(), "validation_failed", "{}", r.text());
        r.json()["error"]["violations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["field"].as_str().unwrap().to_string(),
                    v["code"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    let names = |field: &str, code: &str| vec![(field.to_string(), code.to_string())];

    // A volume that does not exist yet is made with the size the mount gives, which has to be one.
    assert_eq!(
        refused(json!({"name": "data", "path": "/data"})).await,
        names("volumes[0].size", "required")
    );
    assert_eq!(
        refused(json!({"name": "data", "path": "/data", "size": "0"})).await,
        names("volumes[0].size", "invalid_size")
    );
    assert_eq!(
        refused(json!({"name": "data", "path": "/data", "size": "0Gi"})).await,
        names("volumes[0].size", "invalid_size")
    );
    // The root is not a place to mount, however it is spelled.
    for path in ["/", "//", "data"] {
        assert_eq!(
            refused(json!({"name": "data", "path": path, "size": "1Gi"})).await,
            names("volumes[0].path", "invalid_path"),
            "{path}"
        );
    }
    // None of the refusals left a volume behind.
    let r = s.get("/api/v1/volumes").session(&grace).send().await;
    assert_eq!(r.json(), json!([]), "{}", r.text());

    // Once it exists, the size a mount gives is not looked at.
    let r = s.post("/api/v1/jobs").session(&grace).json(json!({
        "name": "t", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"},
        "volumes": [{"name": "data", "path": "/data", "size": "1Gi"}],
    })).send().await;
    assert_eq!(r.status, 201, "{}", r.text());
    let r = s.post("/api/v1/jobs").session(&grace).json(json!({
        "name": "u", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"},
        "volumes": [{"name": "data", "path": "/data", "size": "0"}],
    })).send().await;
    assert_eq!(r.status, 201, "{}", r.text());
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
