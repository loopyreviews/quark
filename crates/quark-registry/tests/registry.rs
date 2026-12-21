use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, Bytes, to_bytes},
    extract::Request,
    response::Response,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http::HeaderMap;
use quark_model::{DurationSecs, Retention};
use quark_registry::{Authenticator, Config, Credentials, Identity, Policy, Registry, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tower::ServiceExt;

const IMAGE: &str = "application/vnd.oci.image.manifest.v1+json";
const INDEX: &str = "application/vnd.oci.image.index.v1+json";
const DOCKER: &str = "application/vnd.docker.distribution.manifest.v2+json";
const LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
const CONFIG: &str = r#"{"os":"linux","architecture":"arm64"}"#;
const ADA: &str = "Bearer ada";
const ADMIN: &str = "Bearer linus";
const BASE: &str = "/v2/ada/train";

#[derive(Default)]
struct Host {
    quota: Option<u64>,
    pins: Mutex<HashSet<String>>,
}
#[async_trait]
impl Authenticator for Host {
    async fn authenticate(&self, c: Credentials) -> Result<Option<Identity>> {
        let username = match c {
            Credentials::Basic { username, password } if password == "test:only" => username,
            Credentials::Bearer(user) => user,
            _ => return Ok(None),
        };
        Ok(
            matches!(username.as_str(), "ada" | "grace" | "linus").then(|| Identity {
                push: true,
                delete: true,
                token_name: None,
                admin: username == "linus",
                username,
            }),
        )
    }
}
#[async_trait]
impl Policy for Host {
    async fn quota(&self, _: &str) -> Result<Option<u64>> {
        Ok(self.quota)
    }
    async fn in_use(&self, repo: &str, r: &str) -> Result<u32> {
        Ok(u32::from(
            self.pins.lock().unwrap().contains(&format!("{repo}/{r}")),
        ))
    }
}
struct Fixture {
    reg: Registry,
    host: Arc<Host>,
    dir: TempDir,
}
impl Fixture {
    async fn new(config: Config, quota: Option<u64>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(Host {
            quota,
            ..Host::default()
        });
        let reg = Registry::open(dir.path(), config, host.clone(), host.clone())
            .await
            .unwrap();
        Self { reg, host, dir }
    }
    async fn default() -> Self {
        Self::new(Config::default(), None).await
    }
    fn pin(&self, r: &str) {
        self.host
            .pins
            .lock()
            .unwrap()
            .insert(format!("ada/train/{r}"));
    }
}

fn sha(data: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(data))
}
fn descriptor(data: &str, media: &str) -> Value {
    json!({"digest":sha(data),"size":data.len(),"mediaType":media})
}
fn image(media: &str) -> Value {
    json!({"schemaVersion":2,"mediaType":media,"config":descriptor(CONFIG,"application/vnd.oci.image.config.v1+json"),"layers":[]})
}
fn index(media: &str, children: Vec<Value>) -> Value {
    json!({"schemaVersion":2,"mediaType":media,"manifests":children})
}

async fn request(
    reg: &Registry,
    method: &str,
    path: &str,
    auth: &str,
    extra: &[(&str, &str)],
    body: impl Into<Body>,
) -> Response {
    let mut req = Request::builder().method(method).uri(path);
    if !auth.is_empty() {
        req = req.header("authorization", auth);
    }
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    reg.router()
        .oneshot(req.body(body.into()).unwrap())
        .await
        .unwrap()
}
struct Reply {
    headers: HeaderMap,
    bytes: Bytes,
}
impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap()
    }
    fn location(&self) -> &str {
        self.headers["location"].to_str().unwrap()
    }
}
async fn check(resp: Response, status: u16) -> Reply {
    let (parts, body) = resp.into_parts();
    let bytes = to_bytes(body, usize::MAX).await.unwrap();
    assert_eq!(parts.status, status, "{:?}", bytes);
    assert_eq!(
        parts.headers["docker-distribution-api-version"],
        "registry/2.0"
    );
    Reply {
        headers: parts.headers,
        bytes,
    }
}
async fn call(reg: &Registry, method: &str, path: &str, body: &str, status: u16) -> Reply {
    check(
        request(reg, method, path, ADA, &[], body.to_owned()).await,
        status,
    )
    .await
}
async fn upload(reg: &Registry, repo: &str, data: &str) -> String {
    let d = sha(data);
    let reply = call(
        reg,
        "POST",
        &format!("/v2/{repo}/blobs/uploads/?digest={}", d.replace(':', "%3A")),
        data,
        201,
    )
    .await;
    assert_eq!(reply.headers["docker-content-digest"], d);
    d
}
async fn put(reg: &Registry, r: &str, doc: &Value) -> String {
    let bytes = doc.to_string();
    let response = call(reg, "PUT", &format!("{BASE}/manifests/{r}"), &bytes, 201).await;
    assert_eq!(response.headers["docker-content-digest"], sha(&bytes));
    sha(&bytes)
}

#[tokio::test]
async fn challenge_identity_permissions_and_paths() {
    let f = Fixture::default().await;
    let reg = &f.reg;
    for auth in ["", "Basic !", "Bearer revoked", "other"] {
        let resp = check(request(reg, "GET", "/v2/", auth, &[], "").await, 401).await;
        assert_eq!(resp.headers["www-authenticate"], "Basic realm=\"quark\"");
        assert_eq!(resp.json()["errors"][0]["code"], "UNAUTHORIZED");
    }
    let basic = format!("Basic {}", STANDARD.encode("ada:test:only"));
    check(request(reg, "GET", "/v2", &basic, &[], "").await, 200).await;
    call(reg, "GET", "/v2/_catalog", "", 403).await;
    call(reg, "POST", "/v2/grace/train/blobs/uploads/", "", 403).await;
    call(reg, "DELETE", "/v2/grace/train/manifests/latest", "", 403).await;
    for name in [
        "solo",
        "ada//repo",
        "ada/../foo",
        "ada/b___c",
        "ada/Bad",
        "ada/-a",
        "ada/%2e%2e",
    ] {
        let r = call(reg, "GET", &format!("/v2/{name}/tags/list"), "", 400).await;
        assert_eq!(r.json()["errors"][0]["code"], "NAME_INVALID");
    }
    let repo = "ada/manifests/a__b-c.d/blobs";
    let d = upload(reg, repo, "content").await;
    check(
        request(
            reg,
            "GET",
            &format!("/v2/{repo}/blobs/{d}"),
            "Bearer grace",
            &[],
            "",
        )
        .await,
        200,
    )
    .await;
    check(
        request(
            reg,
            "DELETE",
            &format!("/v2/{repo}/blobs/{d}"),
            ADMIN,
            &[],
            "",
        )
        .await,
        202,
    )
    .await;
    let public = Fixture::new(
        Config {
            anonymous_pull: true,
            ..Config::default()
        },
        None,
    )
    .await;
    let d = upload(&public.reg, "ada/train", "content").await;
    check(
        request(
            &public.reg,
            "GET",
            &format!("{BASE}/blobs/{d}"),
            "",
            &[],
            "",
        )
        .await,
        200,
    )
    .await;
    for (method, path) in [
        ("POST", "/v2/ada/train/blobs/uploads/"),
        ("GET", "/v2/_catalog"),
    ] {
        check(request(&public.reg, method, path, "", &[], "").await, 401).await;
    }
}

#[tokio::test]
async fn sessions_resume_only_acknowledged_bytes_after_restart() {
    let Fixture { dir, host, reg } = Fixture::default().await;
    let start = call(&reg, "POST", &format!("{BASE}/blobs/uploads/"), "", 202).await;
    let url = start.location();
    assert!(url.ends_with(start.headers["docker-upload-uuid"].to_str().unwrap()));
    check(request(&reg, "GET", url, ADMIN, &[], "").await, 404).await;
    call(&reg, "GET", &url.replace("train", "other"), "", 404).await;
    for (range, body, status) in [
        ("1-2", "ab", 416),
        ("0-1", "ab", 202),
        ("0-1", "ab", 416),
        ("2-1", "", 416),
        ("2-4", "cd", 400),
    ] {
        let r = check(
            request(&reg, "PATCH", url, ADA, &[("content-range", range)], body).await,
            status,
        )
        .await;
        if status == 202 {
            assert_eq!(r.headers["range"], "0-1");
        }
    }
    drop(reg);
    let reg = Registry::open(dir.path(), Config::default(), host.clone(), host)
        .await
        .unwrap();
    let r = call(&reg, "GET", url, "", 204).await;
    assert_eq!(r.headers["range"], "0-1");
    call(&reg, "PUT", url, "", 400).await;
    let d = sha("abcd");
    let target = format!("{url}?digest={d}");
    let r = call(&reg, "PUT", &target, "wrong", 400).await;
    assert_eq!(r.json()["errors"][0]["code"], "DIGEST_INVALID");
    call(&reg, "GET", &format!("{BASE}/blobs/{d}"), "", 404).await;
    let done = call(&reg, "PUT", &target, "cd", 201).await;
    call(&reg, "GET", url, "", 404).await;
    assert_eq!(
        call(&reg, "GET", done.location(), "", 200).await.bytes,
        "abcd"
    );
    let second = call(&reg, "POST", &format!("{BASE}/blobs/uploads/"), "", 202).await;
    call(&reg, "DELETE", second.location(), "", 204).await;
    call(&reg, "PATCH", second.location(), "late", 404).await;
}

#[tokio::test]
async fn ranges_and_empty_blobs() {
    let f = Fixture::default().await;
    let reg = &f.reg;
    let d = upload(reg, "ada/train", "012345").await;
    let url = format!("{BASE}/blobs/{d}");
    let r = call(reg, "HEAD", &url, "", 200).await;
    assert!(r.bytes.is_empty());
    assert_eq!(r.headers["content-length"], "6");
    assert_eq!(r.headers["docker-content-digest"], d);
    for (range, want) in [
        ("2-3", "23"),
        ("4-", "45"),
        ("-2", "45"),
        ("3-999", "345"),
        ("-10", "012345"),
    ] {
        let r = check(
            request(
                reg,
                "GET",
                &url,
                ADA,
                &[("range", &format!("bytes={range}"))],
                "",
            )
            .await,
            206,
        )
        .await;
        assert_eq!(r.bytes, want);
        assert_eq!(r.headers["content-length"], want.len().to_string());
    }
    for invalid in ["bytes=7-", "bytes=3-2", "bytes=-0"] {
        let r = check(
            request(reg, "GET", &url, ADA, &[("range", invalid)], "").await,
            416,
        )
        .await;
        assert_eq!(r.headers["content-range"], "bytes */6");
    }
    let d = upload(reg, "ada/train", "").await;
    let p = format!("{BASE}/blobs/{d}");
    assert!(call(reg, "GET", &p, "", 200).await.bytes.is_empty());
    call(reg, "DELETE", &p, "", 202).await;
    call(reg, "DELETE", &p, "", 404).await;
    call(reg, "GET", &format!("{BASE}/blobs/sha256:bad"), "", 400).await;
}

#[tokio::test]
async fn mounts_quota_and_catalog() {
    let f = Fixture::new(Config::default(), Some(4)).await;
    let reg = &f.reg;
    let d = upload(reg, "ada/train", "data").await;
    let other = "/v2/ada/other";
    let url = format!("{other}/blobs/{d}");
    call(reg, "GET", &url, "", 404).await;
    let mount = format!("{other}/blobs/uploads/?mount={d}&from=");
    let fallback = call(reg, "POST", &format!("{mount}ada/missing"), "", 202).await;
    call(reg, "DELETE", fallback.location(), "", 204).await;
    call(reg, "POST", &format!("{mount}ada%2Ftrain"), "", 201).await;
    call(reg, "GET", &url, "", 200).await;
    let to_grace = format!("/v2/grace/other/blobs/uploads/?mount={d}&from=ada/train");
    call(reg, "POST", &to_grace, "", 403).await;
    check(request(reg, "POST", &to_grace, ADMIN, &[], "").await, 201).await;
    assert_eq!(reg.owner_usage("grace").await.unwrap(), 4);
    assert_eq!(reg.owner_usage("ada").await.unwrap(), 4);
    assert_eq!(reg.usage().await.unwrap().stored_bytes, 4);
    let failed = call(
        reg,
        "POST",
        &format!("{BASE}/blobs/uploads/?digest={}", sha("x")),
        "x",
        403,
    )
    .await;
    let error = &failed.json()["errors"][0];
    assert_eq!(error["code"], "DENIED");
    assert!(error["message"].as_str().unwrap().contains("4 bytes"));
    let page = check(
        request(reg, "GET", "/v2/_catalog?n=1", ADMIN, &[], "").await,
        200,
    )
    .await;
    assert_eq!(page.json()["repositories"], json!(["ada/other"]));
    assert!(
        page.headers["link"]
            .to_str()
            .unwrap()
            .contains("last=ada/other")
    );
    let page = reg.repositories(Some("ada"), 1, None).await.unwrap();
    assert_eq!(page.next_cursor.as_deref(), Some("ada/other"));
    assert_eq!(
        reg.repositories(Some("ada"), 1, page.next_cursor.as_deref())
            .await
            .unwrap()
            .items[0]
            .name,
        "ada/train"
    );
    reg.delete_repository("ada/train").await.unwrap();
    assert_eq!(reg.owner_usage("ada").await.unwrap(), 4);
    reg.delete_repository("ada/other").await.unwrap();
    assert_eq!(reg.owner_usage("ada").await.unwrap(), 0);
    assert_eq!(reg.owner_usage("grace").await.unwrap(), 4);
}

#[tokio::test]
async fn concurrent_publications_cannot_overdraw_quota() {
    let f = Fixture::new(Config::default(), Some(3)).await;
    let send = async |data: &'static str| {
        let p = format!("{BASE}/blobs/uploads/?digest={}", sha(data));
        request(&f.reg, "POST", &p, ADA, &[], data)
            .await
            .status()
            .as_u16()
    };
    let (a, b) = tokio::join!(send("abc"), send("def"));
    assert!(matches!((a, b), (201, 403) | (403, 201)));
    assert_eq!(f.reg.owner_usage("ada").await.unwrap(), 3);
}

#[tokio::test]
async fn media_types_digests_and_references() {
    let f = Fixture::default().await;
    let reg = &f.reg;
    let url = format!("{BASE}/manifests/latest");
    let doc = image(IMAGE);
    let raw = serde_json::to_string_pretty(&doc).unwrap();
    let err = call(reg, "PUT", &url, &raw, 400).await;
    assert_eq!(err.json()["errors"][0]["code"], "MANIFEST_BLOB_UNKNOWN");
    upload(reg, "ada/train", CONFIG).await;
    call(reg, "PUT", "/v2/ada/other/manifests/test", &raw, 400).await;
    for bad in ["{", "{}", "null", r#"{"schemaVersion":1}"#] {
        call(reg, "PUT", &url, bad, 400).await;
    }
    check(
        request(
            reg,
            "PUT",
            &url,
            ADA,
            &[("content-type", LIST)],
            raw.clone(),
        )
        .await,
        400,
    )
    .await;
    check(
        request(reg, "PUT", &url, ADA, &[], vec![0; 8 * 1024 * 1024 + 1]).await,
        413,
    )
    .await;
    let mut bad = doc.clone();
    bad["config"]["size"] = json!(999);
    call(reg, "PUT", &url, &bad.to_string(), 400).await;
    let child = descriptor(&raw, IMAGE);
    let parent = index(INDEX, vec![child]);
    call(reg, "PUT", &url, &parent.to_string(), 400).await;
    call(
        reg,
        "PUT",
        &format!("{BASE}/manifests/{}", sha("bad")),
        &raw,
        400,
    )
    .await;
    call(reg, "PUT", &format!("{BASE}/manifests/.bad"), &raw, 400).await;
    check(
        request(
            reg,
            "PUT",
            &url,
            ADA,
            &[("content-type", &format!("{IMAGE}; charset=utf-8"))],
            raw.clone(),
        )
        .await,
        201,
    )
    .await;
    let d = sha(&raw);
    let head = call(reg, "HEAD", &url, "", 200).await;
    assert_eq!(head.headers["docker-content-digest"], d);
    assert_eq!(head.headers["content-length"], raw.len().to_string());
    let resp = check(
        request(reg, "GET", &url, ADA, &[("accept", "application/*")], "").await,
        200,
    )
    .await;
    assert_eq!(resp.bytes, raw);
    for value in [INDEX, &format!("*/*, {IMAGE};q=0")] {
        check(
            request(reg, "GET", &url, ADA, &[("accept", value)], "").await,
            406,
        )
        .await;
    }
    let index_d = put(reg, "multi", &parent).await;
    let resolved = reg.resolve("ada/train:multi").await.unwrap();
    assert_eq!(resolved.digest, index_d);
    assert_eq!(resolved.platforms, ["linux/arm64"]);
    assert_eq!(reg.resolve("ada/train").await.unwrap().digest, d);
    assert_eq!(
        reg.resolve(&format!("ada/train@{d}")).await.unwrap().digest,
        d
    );
    let repo = reg.repository("ada/train").await.unwrap();
    assert_eq!(repo.size_bytes, CONFIG.len() as u64);
    assert!(repo.pushed_at.is_some() && repo.pulled_at.is_some());
    let tags = reg.tags("ada/train").await.unwrap();
    assert_eq!(tags[0].size_bytes, CONFIG.len() as u64);
    assert!(tags[1].pulled_at.is_some());
    call(
        reg,
        "DELETE",
        &format!("{BASE}/blobs/{}", sha(CONFIG)),
        "",
        405,
    )
    .await;
    call(reg, "DELETE", &format!("{BASE}/manifests/{d}"), "", 403).await;
    call(
        reg,
        "DELETE",
        &format!("{BASE}/manifests/{index_d}"),
        "",
        202,
    )
    .await;
    call(reg, "DELETE", &url, "", 202).await;
    call(reg, "GET", &url, "", 404).await;
    call(reg, "DELETE", &format!("{BASE}/manifests/{d}"), "", 202).await;
    call(reg, "GET", &format!("{BASE}/manifests/{d}"), "", 404).await;
}

#[tokio::test]
async fn docker_list_tags_and_referrers_before_subject() {
    let f = Fixture::default().await;
    let reg = &f.reg;
    upload(reg, "ada/train", CONFIG).await;
    let doc = image(DOCKER);
    let raw = doc.to_string();
    let mut child = descriptor(&raw, DOCKER);
    child["platform"] = json!({"os":"linux","architecture":"amd64"});
    let parent = index(LIST, vec![child]);
    let subject = sha(&parent.to_string());
    let mut signature = image(IMAGE);
    signature["subject"] = descriptor(&parent.to_string(), LIST);
    signature["annotations"] = json!({"kind":"signature"});
    let r = call(
        reg,
        "PUT",
        &format!("{BASE}/manifests/signature"),
        &signature.to_string(),
        201,
    )
    .await;
    assert_eq!(r.headers["oci-subject"], subject);
    let p = format!("{BASE}/referrers/{subject}");
    let r = call(reg, "GET", &p, "", 200).await;
    assert_eq!(r.headers["content-type"], INDEX);
    assert_eq!(
        r.json()["manifests"][0]["annotations"],
        signature["annotations"]
    );
    assert_eq!(
        r.json()["manifests"][0]["artifactType"],
        signature["config"]["mediaType"]
    );
    let filtered = call(reg, "GET", &format!("{p}?artifactType=example"), "", 200).await;
    assert_eq!(filtered.headers["oci-filters-applied"], "artifactType");
    assert_eq!(filtered.json()["manifests"], json!([]));
    call(reg, "GET", &format!("{BASE}/referrers/bad"), "", 400).await;
    for tag in ["v1", "Alpha", "beta"] {
        put(reg, tag, &doc).await;
    }
    put(reg, "multi", &parent).await;
    assert_eq!(
        reg.resolve("ada/train:multi").await.unwrap().platforms,
        ["linux/amd64"]
    );
    let url = format!("{BASE}/tags/list");
    let first = call(reg, "GET", &format!("{url}?n=2"), "", 200).await;
    assert_eq!(first.json()["tags"], json!(["Alpha", "beta"]));
    assert!(
        first.headers["link"]
            .to_str()
            .unwrap()
            .contains("last=beta")
    );
    let rest = call(reg, "GET", &format!("{url}?last=beta"), "", 200).await;
    assert_eq!(rest.json()["tags"], json!(["multi", "signature", "v1"]));
    let empty = call(reg, "GET", &format!("{url}?n=0"), "", 200).await;
    assert_eq!(empty.json()["tags"], json!([]));
    assert!(!empty.headers.contains_key("link"));
    call(reg, "GET", &format!("{url}?n=bad"), "", 400).await;
    call(reg, "GET", "/v2/ada/missing/tags/list", "", 404).await;
}

fn immediate() -> Config {
    Config {
        grace: Duration::ZERO,
        retention: Retention {
            untagged_after: DurationSecs(0),
            ..Retention::default()
        },
        ..Config::default()
    }
}

#[tokio::test]
async fn retention_and_workload_pins() {
    let f = Fixture::new(immediate(), None).await;
    let reg = &f.reg;
    upload(reg, "ada/train", CONFIG).await;
    let doc = image(IMAGE);
    for tag in ["old", "v1.0", "running", "latest"] {
        put(reg, tag, &doc).await;
    }
    let d = sha(&doc.to_string());
    f.pin("running");
    assert!(reg.delete_repository("ada/train").await.is_err());
    assert!(reg.delete_tag("ada/train", "running").await.is_err());
    call(reg, "DELETE", &format!("{BASE}/manifests/{d}"), "", 403).await;
    let mut rule = Retention {
        keep_last: Some(1),
        keep_within: Some(DurationSecs(60)),
        keep_tags: vec!["v*".into()],
        untagged_after: DurationSecs(0),
    };
    assert_eq!(
        reg.set_retention("ada/train", Some(rule.clone()))
            .await
            .unwrap()
            .retention
            .as_ref(),
        Some(&rule)
    );
    assert_eq!(reg.run_retention().await.unwrap(), 0);
    rule.keep_within = None;
    reg.set_retention("ada/train", Some(rule)).await.unwrap();
    assert_eq!(reg.gc().await.unwrap().tags_removed, 1);
    let tags = reg.tags("ada/train").await.unwrap();
    assert_eq!(
        tags.iter().map(|t| t.tag.as_str()).collect::<Vec<_>>(),
        ["latest", "running", "v1.0"]
    );
    assert_eq!(tags[1].in_use, 1);
    assert_eq!(
        reg.set_retention("ada/train", None)
            .await
            .unwrap()
            .retention,
        None
    );
    f.host.pins.lock().unwrap().clear();
    for t in tags {
        reg.delete_tag("ada/train", &t.tag).await.unwrap();
    }
    f.pin(&d);
    assert_eq!(reg.garbage_collect().await.unwrap().manifests_removed, 0);
    assert!(reg.delete_repository("ada/train").await.is_err());
    f.host.pins.lock().unwrap().clear();
    let report = reg.garbage_collect().await.unwrap();
    assert_eq!(
        (
            report.manifests_removed,
            report.blobs_removed,
            report.bytes_freed
        ),
        (1, 1, CONFIG.len() as u64)
    );
    assert_eq!(reg.usage().await.unwrap().last_gc, Some(report));
    assert_eq!(reg.garbage_collect().await.unwrap().bytes_freed, 0);
}

#[tokio::test]
async fn transitive_indexes_referrers_and_shared_bytes_survive_sweep() {
    let f = Fixture::new(immediate(), None).await;
    let reg = &f.reg;
    upload(reg, "ada/train", CONFIG).await;
    upload(reg, "ada/alias", CONFIG).await;
    let doc = image(IMAGE);
    let child = descriptor(&doc.to_string(), IMAGE);
    let nested = index(INDEX, vec![child.clone()]);
    let parent = index(INDEX, vec![descriptor(&nested.to_string(), INDEX)]);
    let mut signature = image(IMAGE);
    signature["subject"] = child;
    for value in [&doc, &nested, &signature] {
        put(reg, &sha(&value.to_string()), value).await;
    }
    put(reg, "latest", &parent).await;
    let report = reg.garbage_collect().await.unwrap();
    assert_eq!((report.manifests_removed, report.blobs_removed), (0, 0));
    assert_eq!(reg.repository("ada/alias").await.unwrap().size_bytes, 0);
    call(
        reg,
        "GET",
        &format!("{BASE}/manifests/{}", sha(&signature.to_string())),
        "",
        200,
    )
    .await;
    reg.delete_tag("ada/train", "latest").await.unwrap();
    let report = reg.garbage_collect().await.unwrap();
    assert_eq!((report.manifests_removed, report.blobs_removed), (4, 1));
}

#[tokio::test]
async fn grace_open_and_expired_uploads() {
    let young = Fixture::default().await;
    upload(&young.reg, "ada/train", CONFIG).await;
    assert_eq!(young.reg.garbage_collect().await.unwrap().blobs_removed, 0);
    let f = Fixture::new(immediate(), None).await;
    let reg = &f.reg;
    upload(reg, "ada/train", CONFIG).await;
    let session = call(reg, "POST", &format!("{BASE}/blobs/uploads/"), "", 202).await;
    assert_eq!(reg.garbage_collect().await.unwrap().blobs_removed, 0);
    call(reg, "DELETE", session.location(), "", 204).await;
    assert_eq!(reg.garbage_collect().await.unwrap().blobs_removed, 1);
    let f = Fixture::new(
        Config {
            upload_timeout: Duration::ZERO,
            ..immediate()
        },
        None,
    )
    .await;
    let session = call(&f.reg, "POST", &format!("{BASE}/blobs/uploads/"), "", 202).await;
    f.reg.garbage_collect().await.unwrap();
    call(&f.reg, "GET", session.location(), "", 404).await;
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("uploads"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn manifest_put_racing_sweep_keeps_its_old_layer() {
    let f = Fixture::new(immediate(), None).await;
    let reg = &f.reg;
    let d = upload(reg, "ada/train", CONFIG).await;
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, paused) = tokio::sync::oneshot::channel();
    let body = Body::from_stream(futures::stream::once(async move {
        started.send(()).unwrap();
        paused.await.unwrap();
        Ok::<_, std::io::Error>(Bytes::from(image(IMAGE).to_string()))
    }));
    let writer = reg.clone();
    let push = tokio::spawn(async move {
        request(
            &writer,
            "PUT",
            "/v2/ada/train/manifests/new",
            ADA,
            &[],
            body,
        )
        .await
    });
    ready.await.unwrap();
    let sweep = reg.garbage_collect();
    tokio::pin!(sweep);
    // Poll the collector while the writer has received headers but no descriptors.
    assert!(futures::poll!(&mut sweep).is_pending());
    release.send(()).unwrap();
    check(push.await.unwrap(), 201).await;
    assert_eq!(sweep.await.unwrap().blobs_removed, 0);
    assert_eq!(
        call(reg, "GET", &format!("{BASE}/blobs/{d}"), "", 200)
            .await
            .bytes,
        CONFIG
    );
}

#[tokio::test]
async fn staging_is_bounded_and_survives_an_interrupted_chunk() {
    let Fixture { dir, host, reg } = Fixture::new(Config::default(), Some(4)).await;
    let start = format!("{BASE}/blobs/uploads/");
    let a = call(&reg, "POST", &start, "", 202).await;
    let b = call(&reg, "POST", &start, "", 202).await;
    call(&reg, "PATCH", a.location(), "abc", 202).await;
    call(&reg, "PATCH", b.location(), "de", 403).await;
    let id = a.headers["docker-upload-uuid"].to_str().unwrap();
    let path = dir.path().join("uploads").join(id);
    let stream = futures::stream::iter([
        Ok(Bytes::from_static(b"d")),
        Err(std::io::Error::other("connection lost")),
    ]);
    check(
        request(
            &reg,
            "PATCH",
            a.location(),
            ADA,
            &[],
            Body::from_stream(stream),
        )
        .await,
        400,
    )
    .await;
    assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    drop(reg);
    std::fs::write(&path, b"abc-unacknowledged").unwrap();
    let reg = Registry::open(dir.path(), Config::default(), host.clone(), host)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    call(
        &reg,
        "PUT",
        &format!("{}?digest={}", a.location(), sha("abcd")),
        "d",
        201,
    )
    .await;
}

#[tokio::test]
async fn exclusive_volume_and_missing_database() {
    let Fixture { dir, host, reg } = Fixture::default().await;
    let open = || Registry::open(dir.path(), Config::default(), host.clone(), host.clone());
    assert!(matches!(open().await, Err(quark_registry::Error::Locked)));
    upload(&reg, "ada/train", "data").await;
    drop(reg);
    std::fs::rename(
        dir.path().join("registry.sqlite"),
        dir.path().join("detached"),
    )
    .unwrap();
    assert!(matches!(
        open().await,
        Err(quark_registry::Error::MissingDatabase)
    ));
}

#[tokio::test]
async fn large_referrer_pages_preserve_the_artifact_filter() {
    let f = Fixture::default().await;
    let mut artifact = index(INDEX, vec![]);
    artifact["subject"] = descriptor("subject", IMAGE);
    artifact["artifactType"] = json!("application/example+json");
    let mut digests = Vec::new();
    for i in 0..2 {
        artifact["annotations"] = json!({"example":format!("{i}{}","a".repeat(4*1024*1024))});
        digests.push(put(&f.reg, &format!("item{i}"), &artifact).await);
    }
    digests.sort();
    let url = format!(
        "{BASE}/referrers/{}?artifactType=application%2Fexample%2Bjson",
        sha("subject")
    );
    let first = call(&f.reg, "GET", &url, "", 200).await;
    assert_eq!(first.json()["manifests"][0]["digest"], digests[0]);
    let next = first.headers["link"]
        .to_str()
        .unwrap()
        .strip_prefix('<')
        .unwrap()
        .split_once('>')
        .unwrap()
        .0;
    assert!(next.contains("artifactType=application%2Fexample%2Bjson"));
    let second = call(&f.reg, "GET", next, "", 200).await;
    assert_eq!(second.json()["manifests"][0]["digest"], digests[1]);
    assert!(!second.headers.contains_key("link"));
}

#[tokio::test]
async fn concurrent_chunks_acknowledge_each_offset_once() {
    let f = Fixture::default().await;
    let r = call(&f.reg, "POST", &format!("{BASE}/blobs/uploads/"), "", 202).await;
    let patch = || {
        request(
            &f.reg,
            "PATCH",
            r.location(),
            ADA,
            &[("content-range", "0-1")],
            "ab",
        )
    };
    let (a, b) = tokio::join!(patch(), patch());
    assert!(matches!(
        (a.status().as_u16(), b.status().as_u16()),
        (202, 416) | (416, 202)
    ));
    let url = format!("{}?digest={}", r.location(), sha("ab"));
    call(&f.reg, "PUT", &url, "", 201).await;
}
