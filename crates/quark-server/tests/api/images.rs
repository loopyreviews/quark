//! Exercise the distribution and control APIs on the same listener.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

const OCI: &str = "application/vnd.oci.image.manifest.v1+json";
const BLOB: &str = "application/octet-stream";
const TRAIN: &str = "/api/v1/images/grace/train";
const UPLOAD: &str = "/v2/grace/train/blobs/uploads/";

fn basic(name: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{name}:{password}")))
}

fn digest(data: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(data)))
}

async fn blob(s: &Server, key: &str, data: &[u8]) -> Resp {
    s.post(&format!("{UPLOAD}?digest={}", digest(data)))
        .bearer(key)
        .raw(data, BLOB)
        .send()
        .await
}

async fn push(s: &Server, key: &str, arch: &str, tag: &str, revision: u32) -> String {
    let config =
        serde_json::to_vec(&json!({"os":"linux","architecture":arch,"revision":revision})).unwrap();
    let r = blob(s, key, &config).await;
    assert_eq!(r.status, 201, "{}", r.text());
    let doc=serde_json::to_vec(&json!({
        "schemaVersion":2,"mediaType":OCI,"layers":[],
        "config":{"digest":digest(&config),"size":config.len(),"mediaType":"application/vnd.oci.image.config.v1+json"}
    })).unwrap();
    let r = s
        .req(Method::PUT, &format!("/v2/grace/train/manifests/{tag}"))
        .bearer(key)
        .raw(&doc, OCI)
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(
        r.header("docker-content-digest"),
        Some(digest(&doc).as_str())
    );
    digest(&doc)
}

async fn node(s: &Server, arch: &str) {
    let mut n = test_node("node-a", 8000, 16384);
    n.info.arch = arch.into();
    s.cluster.add_node(n);
    quark_server::control::nodes::pass(&s.state).await.unwrap();
}

fn job(image: &str) -> Value {
    json!({"name":"train","image":image,"resources":{"cpu":"1","memory":"1Gi"}})
}

#[tokio::test]
async fn distribution_checks_every_credential_and_live_permission() {
    let s = Server::start().await;
    let admin = s.setup().await;
    let grace = s.user(&admin, "grace", "member").await;
    let viewer = s.user(&admin, "linus", "viewer").await;
    let key = s.token(&grace, "docker", &["registry"]).await;
    let read = s.token(&grace, "read", &["read"]).await;
    let limited = s.token(&viewer, "docker", &["registry"]).await;
    node(&s, "arm64").await;
    let info = s.get("/api/v1/info").bearer(&key).send().await.json();
    assert_eq!(info["features"]["registry"], true);
    assert_eq!(info["registry"]["architectures"], json!(["arm64"]));
    let r = s.get("/v2/").send().await;
    assert_eq!(r.status, 401);
    assert!(r.header("www-authenticate").unwrap().starts_with("Basic"));
    assert!(r.header("x-request-id").is_some());
    for (auth, status) in [
        (basic("grace", &key), 200),
        (basic("ada", &key), 401),
        (basic("grace", PASSWORD), 401),
        (format!("Bearer {read}"), 401),
        (format!("Bearer {key}"), 200),
    ] {
        assert_eq!(
            s.get("/v2/")
                .header("authorization", &auth)
                .send()
                .await
                .status,
            status
        );
    }
    assert_eq!(
        s.post("/v2/ada/train/blobs/uploads/")
            .bearer(&key)
            .send()
            .await
            .status,
        403
    );
    assert_eq!(
        s.post("/v2/linus/train/blobs/uploads/")
            .bearer(&limited)
            .send()
            .await
            .status,
        403
    );
    push(&s, &key, "arm64", "1", 1).await;
    let path = "/v2/grace/train/manifests/1";
    assert_eq!(s.get(path).bearer(&limited).send().await.status, 200);
    assert_eq!(
        s.req(Method::DELETE, path).bearer(&key).send().await.status,
        403
    );
    let owner = s
        .state
        .store
        .user_by_username("grace")
        .await
        .unwrap()
        .unwrap();
    let resolved = quark_server::seams::resolve_image(&s.state, &owner, "grace/train:1")
        .await
        .unwrap();
    let login = resolved.pull.unwrap();
    let auth = basic(&login.user, &login.password);
    assert_eq!(
        s.get(path)
            .header("authorization", &auth)
            .send()
            .await
            .status,
        200
    );
    assert_eq!(
        s.post(UPLOAD)
            .header("authorization", &auth)
            .send()
            .await
            .status,
        403
    );
    assert_eq!(
        s.get("/api/v1/images")
            .bearer(&login.password)
            .send()
            .await
            .status,
        401
    );
    let external = quark_server::seams::resolve_image(&s.state, &owner, "docker.io/grace/train:1")
        .await
        .unwrap();
    assert!(external.pull.is_none());
    assert_eq!(external.reference, "docker.io/grace/train:1");
    let edit = |body| {
        s.req(Method::PATCH, "/api/v1/users/grace")
            .session(&admin)
            .json(body)
            .send()
    };
    assert_eq!(
        edit(json!({"overrides":{"push_images":false}}))
            .await
            .status,
        200
    );
    assert_eq!(s.post(UPLOAD).bearer(&key).send().await.status, 403);
    assert_eq!(s.get(path).bearer(&key).send().await.status, 200);
    let token = s
        .post("/api/v1/tokens")
        .session(&grace)
        .json(json!({"name":"short","scopes":["registry"],"expires_in":"1h"}))
        .send()
        .await
        .json();
    let short = token["secret"].as_str().unwrap();
    assert_eq!(s.get(path).bearer(short).send().await.status, 200);
    s.advance(3601);
    assert_eq!(s.get(path).bearer(short).send().await.status, 401);
    let t = s
        .post("/api/v1/tokens")
        .session(&grace)
        .json(json!({"name":"revoked","scopes":["registry"]}))
        .send()
        .await
        .json();
    assert_eq!(
        s.req(
            Method::DELETE,
            &format!("/api/v1/tokens/{}", t["id"].as_str().unwrap())
        )
        .session(&grace)
        .send()
        .await
        .status,
        204
    );
    assert_eq!(
        s.get(path)
            .bearer(t["secret"].as_str().unwrap())
            .send()
            .await
            .status,
        401
    );
    assert_eq!(edit(json!({"status":"disabled"})).await.status, 200);
    assert_eq!(s.get(path).bearer(&key).send().await.status, 401);
}

#[tokio::test]
async fn what_the_registry_stores_shows_in_the_servers_own_metrics() {
    let scrape = "metrics-token-for-tests-0123456789";
    let s = Server::start_with(|c| {
        c.metrics.token = Some(quark_server::config::Secret::new(scrape));
    })
    .await;
    let admin = s.setup().await;
    s.user(&admin, "grace", "member").await;
    let key = s.token(&admin, "push", &["registry"]).await;
    let stored = |text: String| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix("quark_registry_bytes "))
            .and_then(|v| v.trim().parse::<f64>().ok())
            .map(|v| v as u64)
    };
    let r = s.get("/metrics").bearer(scrape).send().await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(stored(r.text()), Some(0), "{}", r.text());
    let data = vec![7; 300_000];
    let r = blob(&s, &key, &data).await;
    assert_eq!(r.status, 201, "{}", r.text());
    let r = s.get("/metrics").bearer(scrape).send().await;
    assert_eq!(stored(r.text()), Some(300_000), "{}", r.text());
}

#[tokio::test]
async fn quota_is_owner_wide_and_deduplicated_even_for_an_admin_push() {
    let s = Server::start().await;
    let admin = s.setup().await;
    s.user(&admin, "grace", "member").await;
    let key = s.token(&admin, "push", &["registry"]).await;
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&admin)
        .json(json!({"overrides":{"registry_quota":"2Mi"}}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let data = vec![7; 2 * 1024 * 1024];
    for _ in 0..2 {
        let r = blob(&s, &key, &data).await;
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let r = s
        .post(&format!(
            "/v2/grace/other/blobs/uploads/?digest={}",
            digest(b"x")
        ))
        .bearer(&key)
        .raw(b"x", BLOB)
        .send()
        .await;
    assert_eq!(r.status, 403);
    assert!(r.text().contains("2097152") && r.text().contains("Delete"));
    let r = s
        .req(Method::DELETE, "/api/v1/users/grace?force=true")
        .session(&admin)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(s.get(TRAIN).session(&admin).send().await.status, 404);
    assert_eq!(s.last_audit("image.delete_owner").await.actor, "ada");
}

#[tokio::test]
async fn validation_and_workload_pins_follow_the_submission_not_a_moving_tag() {
    let s = Server::start_with(|c| c.registry.pull_host = "pull.example.com".into()).await;
    let admin = s.setup().await;
    let grace = s.user(&admin, "grace", "member").await;
    let viewer = s.user(&admin, "linus", "viewer").await;
    let key = s.token(&grace, "push", &["registry", "write"]).await;
    node(&s, "arm64").await;
    let submit = |image: &str| {
        s.post("/api/v1/jobs")
            .session(&admin)
            .json(job(image))
            .send()
    };
    let r = submit("pytorch/pytorch:2.4").await;
    assert_eq!(r.code(), "validation_failed");
    assert_eq!(r.json()["error"]["violations"][0]["field"], "image");
    assert!(
        r.message()
            .contains("to pull from Docker Hub, write docker.io/pytorch/pytorch:2.4")
    );
    push(&s, &key, "amd64", "v10", 1).await;
    assert!(submit("grace/train:v11").await.message().contains("v10"));
    let r = submit("grace/train:v10").await;
    assert_eq!(r.code(), "validation_failed");
    assert!(
        r.message().contains("docker build --platform linux/arm64"),
        "{}",
        r.text()
    );
    let first = push(&s, &key, "arm64", "latest", 2).await;
    let r = submit("grace/train").await;
    assert_eq!(r.status, 201, "{}", r.text());
    let job = r.json();
    let pinned = format!("pull.example.com/grace/train@{first}");
    assert_eq!(job["spec"]["image"], "grace/train");
    assert_eq!(job["image"], pinned);
    let tags = || s.get(&format!("{TRAIN}/tags")).session(&viewer).send();
    assert_eq!(tags().await.json()[0]["in_use"], 1);
    let svc=s.post("/api/v1/services").session(&grace).json(json!({"name":"web","image":"grace/train:latest","port":8080,"resources":{"cpu":"1","memory":"1Gi"}})).send().await;
    assert_eq!(svc.status, 201, "{}", svc.text());
    let conflict = s
        .req(Method::DELETE, "/api/v1/users/grace?force=true")
        .session(&admin)
        .send()
        .await;
    assert_eq!(conflict.status, 409, "{}", conflict.text());
    let second = push(&s, &key, "arm64", "latest", 3).await;
    assert_eq!(
        s.last_audit("image.push").await.token.as_deref(),
        Some("push")
    );
    assert_eq!(tags().await.json()[0]["in_use"], 2);
    let r = s
        .post("/api/v1/services/web/restart")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["image"], pinned);
    let r = s
        .req(Method::PATCH, "/api/v1/services/web")
        .session(&grace)
        .json(json!({"image":"grace/train:latest"}))
        .send()
        .await;
    assert_eq!(
        r.json()["image"],
        format!("pull.example.com/grace/train@{second}")
    );
    assert_eq!(
        s.get("/api/v1/jobs/train")
            .session(&admin)
            .send()
            .await
            .json()["image"],
        pinned
    );
    for path in [TRAIN, &format!("{TRAIN}/tags/latest")] {
        assert_eq!(
            s.req(Method::DELETE, path)
                .session(&viewer)
                .send()
                .await
                .status,
            403
        );
        assert_eq!(
            s.req(Method::DELETE, path)
                .session(&grace)
                .send()
                .await
                .status,
            409
        );
    }
    assert_eq!(
        s.req(
            Method::DELETE,
            &format!("/v2/grace/train/manifests/{first}")
        )
        .bearer(&key)
        .send()
        .await
        .status,
        403
    );
    let r = s
        .req(Method::PUT, &format!("{TRAIN}/retention"))
        .session(&grace)
        .json(json!({"keep_last":0,"untagged_after":0}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        s.post("/api/v1/registry/gc")
            .session(&grace)
            .send()
            .await
            .status,
        403
    );
    let gc = s
        .post("/api/v1/registry/gc")
        .session(&admin)
        .send()
        .await
        .json();
    assert_eq!(gc["tags_removed"], 1, "{gc}");
    let usage = s
        .get("/api/v1/registry")
        .session(&viewer)
        .send()
        .await
        .json();
    assert_eq!(usage["last_gc"], gc);
    assert!(usage["free_bytes"].as_u64().unwrap() > 0);
    assert_eq!(tags().await.json()[0]["tag"], "latest");
    assert_eq!(
        s.get(&format!("/v2/grace/train/manifests/{first}"))
            .bearer(&key)
            .send()
            .await
            .status,
        200
    );
    s.settle().await;
    assert_eq!(
        s.get("/api/v1/jobs/train")
            .session(&admin)
            .send()
            .await
            .json()["image"],
        pinned
    );
}

#[tokio::test]
async fn gc_does_not_break_an_upload_between_chunks() {
    let s = Server::start().await;
    let admin = s.setup().await;
    let key = s.token(&admin, "push", &["registry"]).await;
    let start = s.post(UPLOAD).bearer(&key).send().await;
    let path = start.header("location").unwrap();
    let chunk = vec![1; 2 * 1024 * 1024];
    let patch = s
        .req(Method::PATCH, path)
        .bearer(&key)
        .raw(&chunk, BLOB)
        .send();
    let collect = s.post("/api/v1/registry/gc").session(&admin).send();
    let (a, b) = tokio::join!(patch, collect);
    assert_eq!((a.status, b.status), (202, 200));
    let mut data = chunk;
    data.push(2);
    let d = digest(&data);
    let r = s
        .req(Method::PUT, &format!("{path}?digest={d}"))
        .bearer(&key)
        .raw(&[2], BLOB)
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(
        s.get(&format!("/v2/grace/train/blobs/{d}"))
            .bearer(&key)
            .send()
            .await
            .body
            .as_ref(),
        data.as_slice()
    );
}

#[tokio::test]
async fn removal_wakes_collection_and_the_task_exits_on_shutdown() {
    let s = Server::start().await;
    let admin = s.setup().await;
    let grace = s.user(&admin, "grace", "member").await;
    let push_key = s.token(&grace, "publish", &["registry"]).await;
    let admin_key = s.token(&admin, "manage", &["admin"]).await;
    let mut tasks = s
        .state
        .modules
        .iter()
        .find(|m| m.name() == "registry")
        .unwrap()
        .start(&s.state);
    push(&s, &push_key, "arm64", "1", 1).await;
    let page = s
        .get("/api/v1/images?user=grace&limit=1")
        .session(&admin)
        .send()
        .await
        .json();
    assert_eq!(page["items"][0]["name"], "grace/train");
    assert_eq!(
        s.req(Method::DELETE, TRAIN)
            .bearer(&push_key)
            .send()
            .await
            .status,
        403
    );
    let mut events = s.state.hub.subscribe();
    assert_eq!(
        s.req(Method::DELETE, &format!("{TRAIN}/tags/1"))
            .bearer(&admin_key)
            .send()
            .await
            .status,
        204
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = events.recv().await.unwrap();
            // A delete names its repository. Collection invalidates the entire list.
            if event.topic == "images" && event.id.is_none() {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(s.last_audit("registry.gc").await.actor, "system");
    assert_eq!(
        s.req(Method::DELETE, TRAIN)
            .session(&grace)
            .send()
            .await
            .status,
        204
    );
    s.state.begin_shutdown();
    tokio::time::timeout(Duration::from_secs(5), tasks.pop().unwrap())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn unavailable_storage_can_be_repaired_without_restarting() {
    let s = Server::start().await;
    let admin = s.setup().await;
    let path = s.state.config.data_dir.join("registry");
    tokio::fs::write(&path, b"blocked").await.unwrap();
    let get = || s.get("/api/v1/registry").session(&admin).send();
    let r = get().await;
    assert_eq!(r.status, 503);
    assert!(
        r.json()["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("QUARK_DATA_DIR")
    );
    tokio::fs::remove_file(path).await.unwrap();
    assert_eq!(get().await.status, 200);
}
