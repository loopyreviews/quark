//! `quark image push`.
//!
//! The first tests use the fake API. The rest push to a real `registry:2` in Docker and pull the
//! result back with Docker; they run when `QUARK_TEST_DOCKER=1` is set, each with its own
//! uniquely named registry container that is removed when the test ends.

mod support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::GzEncoder;
use quark_model::exit;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{Fake, Quark, Reply};

// ---------------------------------------------------------------------------------------------
// Building images on disk
// ---------------------------------------------------------------------------------------------

fn sha(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// The architecture Docker on this machine runs.
fn host_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        other => other,
    }
}

/// A gzipped tar holding the files, and the digest of the uncompressed tar (its diff id).
fn layer(files: &[(&str, &[u8])]) -> (Vec<u8>, String) {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(1_700_000_000);
        h.set_cksum();
        tar.append_data(&mut h, name, *data).unwrap();
    }
    let raw = tar.into_inner().unwrap();
    let diff_id = sha(&raw);
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&raw).unwrap();
    (gz.finish().unwrap(), diff_id)
}

/// An OCI image layout directory being written.
struct Layout {
    dir: PathBuf,
}

impl Layout {
    fn new(dir: &Path) -> Layout {
        std::fs::create_dir_all(dir.join("blobs/sha256")).unwrap();
        std::fs::write(dir.join("oci-layout"), r#"{"imageLayoutVersion":"1.0.0"}"#).unwrap();
        Layout {
            dir: dir.to_path_buf(),
        }
    }

    fn blob(&self, bytes: &[u8]) -> Value {
        let d = sha(bytes);
        std::fs::write(
            self.dir
                .join("blobs/sha256")
                .join(d.trim_start_matches("sha256:")),
            bytes,
        )
        .unwrap();
        json!({"digest": d, "size": bytes.len()})
    }

    /// One platform's image; returns its manifest's descriptor.
    fn image(&self, arch: &str, layers: &[(Vec<u8>, String)]) -> Value {
        let config = json!({
            "architecture": arch, "os": "linux",
            "config": {"Cmd": ["/bin/sh"]},
            "rootfs": {"type": "layers", "diff_ids": layers.iter().map(|l| l.1.clone()).collect::<Vec<_>>()},
        });
        let mut c = self.blob(&serde_json::to_vec(&config).unwrap());
        c["mediaType"] = json!("application/vnd.oci.image.config.v1+json");
        let ls: Vec<Value> = layers
            .iter()
            .map(|(bytes, _)| {
                let mut d = self.blob(bytes);
                d["mediaType"] = json!("application/vnd.oci.image.layer.v1.tar+gzip");
                d
            })
            .collect();
        let manifest = json!({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json", "config": c, "layers": ls});
        let mut d = self.blob(&serde_json::to_vec(&manifest).unwrap());
        d["mediaType"] = json!("application/vnd.oci.image.manifest.v1+json");
        d["platform"] = json!({"os": "linux", "architecture": arch});
        d
    }

    /// Writes `index.json` naming one descriptor.
    fn finish(&self, top: Value) {
        let index = json!({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json", "manifests": [top]});
        std::fs::write(
            self.dir.join("index.json"),
            serde_json::to_vec(&index).unwrap(),
        )
        .unwrap();
    }

    /// An index blob over several platform manifests; returns its descriptor.
    fn index(&self, manifests: Vec<Value>) -> Value {
        let index = json!({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json", "manifests": manifests});
        let mut d = self.blob(&serde_json::to_vec(&index).unwrap());
        d["mediaType"] = json!("application/vnd.oci.image.index.v1+json");
        d
    }
}

// ---------------------------------------------------------------------------------------------
// Against the fake API
// ---------------------------------------------------------------------------------------------

#[test]
fn an_image_no_node_can_run_is_refused_before_uploading() {
    let fake = Fake::start();
    let mut info = support::info();
    info["registry"]["architectures"] = json!(["amd64"]);
    fake.ok("GET", "/info", info);
    let q = Quark::new(&fake);
    let dir = q.path("img");
    let l = Layout::new(&dir);
    let desc = l.image("arm64", &[layer(&[("hello.txt", b"hi")])]);
    l.finish(desc);

    let r = q.run(&[
        "image",
        "push",
        "ada/hello:1",
        "--from",
        dir.to_str().unwrap(),
        "--registry",
        "http://127.0.0.1:9",
    ]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    let e = r.error();
    assert_eq!(e["code"], "unschedulable");
    assert!(e["message"].as_str().unwrap().contains("linux/arm64"));
    assert!(
        e["hint"]
            .as_str()
            .unwrap()
            .contains("--platform linux/amd64"),
        "{e}"
    );
    assert!(
        fake.seen().iter().all(|s| !s.path.starts_with("/v2")),
        "nothing reached a registry"
    );
}

#[test]
fn quarks_registry_gets_basic_auth_and_existing_blobs_are_skipped() {
    let fake = Fake::start();
    fake.ok("GET", "/info", support::info());
    fake.ok(
        "GET",
        "/auth/me",
        support::me("ada", &["read", "write", "registry"]),
    );
    fake.ok(
        "GET",
        "/images",
        support::page(
            vec![json!({"name": "ada/base", "owner": "ada", "tags": 1, "size_bytes": 10})],
            None,
        ),
    );
    fake.on("GET", "/v2/", vec![Reply::ok(json!({}))]);
    fake.on("HEAD", "/v2/ada/hello/blobs/*", vec![Reply::empty(200)]);
    fake.on("PUT", "/v2/ada/hello/manifests/1", vec![Reply::empty(201)]);
    let q = Quark::new(&fake);
    let dir = q.path("img");
    let l = Layout::new(&dir);
    let desc = l.image("amd64", &[layer(&[("a", b"a")]), layer(&[("b", b"b")])]);
    l.finish(desc.clone());

    let r = q.run(&[
        "image",
        "push",
        "ada/hello:1",
        "--from",
        dir.to_str().unwrap(),
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v = r.json();
    assert_eq!(v["reference"], "ada/hello:1");
    assert_eq!(v["digest"], desc["digest"]);
    assert_eq!(
        v["blobs"],
        json!({"uploaded": 0, "mounted": 0, "existing": 3})
    );
    assert_eq!(v["platforms"], json!(["linux/amd64"]));

    let heads: Vec<_> = fake
        .seen()
        .into_iter()
        .filter(|s| s.method == "HEAD")
        .collect();
    assert_eq!(heads.len(), 3, "config and two layers");
    let auth = heads[0].header("authorization").unwrap();
    use base64::Engine;
    let expect = base64::engine::general_purpose::STANDARD.encode("ada:qk_test_token");
    assert_eq!(auth, format!("Basic {expect}"));
    let put = fake.seen().into_iter().find(|s| s.method == "PUT").unwrap();
    assert_eq!(
        put.header("content-type"),
        Some("application/vnd.oci.image.manifest.v1+json")
    );
    assert_eq!(sha(&put.body), desc["digest"].as_str().unwrap());
    assert!(r.stdout.lines().count() == 1, "one JSON document");
}

#[test]
fn a_server_without_a_registry_is_not_worth_retrying() {
    let fake = Fake::start();
    let mut info = support::info();
    info["features"]["registry"] = json!(false);
    fake.ok("GET", "/info", info);
    fake.ok(
        "GET",
        "/auth/me",
        support::me("ada", &["read", "write", "registry"]),
    );
    fake.ok("GET", "/images", support::page(vec![], None));
    fake.on("GET", "/v2/", vec![Reply::empty(404)]);
    let q = Quark::new(&fake);
    let dir = q.path("img");
    let l = Layout::new(&dir);
    let desc = l.image("amd64", &[layer(&[("a", b"a")])]);
    l.finish(desc);

    let r = q.run(&[
        "image",
        "push",
        "ada/hello:1",
        "--from",
        dir.to_str().unwrap(),
    ]);
    assert!(fake.requests("GET", "/v2/").is_empty());
    assert_eq!(r.code, exit::NOT_CONFIGURED, "{}", r.stderr);
    let e = r.error();
    assert_eq!(e["code"], "not_configured");
    assert_eq!(e["retryable"], false);
    assert!(e["hint"].as_str().unwrap().contains("quark version --json"));
}

#[test]
fn a_proxy_request_limit_is_not_a_storage_quota() {
    let fake = Fake::start();
    fake.ok("GET", "/info", support::info());
    fake.ok("GET", "/auth/me", support::me("ada", &["read", "registry"]));
    fake.ok("GET", "/images", support::page(vec![], None));
    fake.on("GET", "/v2/", vec![Reply::ok(json!({}))]);
    fake.on("HEAD", "/v2/ada/hello/blobs/*", vec![Reply::empty(200)]);
    fake.on(
        "PUT",
        "/v2/ada/hello/manifests/1",
        vec![Reply::text(413, "Request too large")],
    );
    let q = Quark::new(&fake);
    let dir = q.path("img");
    let layout = Layout::new(&dir);
    layout.finish(layout.image("amd64", &[layer(&[("a", b"a")])]));
    let result = q.run(&[
        "image",
        "push",
        "ada/hello:1",
        "--from",
        dir.to_str().unwrap(),
    ]);
    let error = result.error();
    assert_eq!(error["code"], "invalid_request");
    assert!(error["hint"].as_str().unwrap().contains("private address"));
    assert!(fake.requests("GET", "/nodes").is_empty());
}

#[test]
fn bad_sources_and_references_are_usage_errors() {
    let q = Quark::bare();
    let junk = support::write(
        q.home.path(),
        "junk.tar",
        "this is not a tar archive at all",
    );
    let r = q.run(&[
        "image",
        "push",
        "ada/x:1",
        "--from",
        junk.to_str().unwrap(),
        "--registry",
        "http://127.0.0.1:9",
    ]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    let r = q.run(&["image", "push", "Ada/X", "--from", junk.to_str().unwrap()]);
    assert_eq!(r.code, exit::USAGE);
    let r = q.run(&[
        "image",
        "push",
        "ada/x:1",
        "--from",
        q.path("missing.tar").to_str().unwrap(),
    ]);
    assert_ne!(r.code, 0);
    let r = q.run(&["image", "push", "ada/x:1"]);
    assert_eq!(r.code, exit::USAGE, "a source is required");
}

// ---------------------------------------------------------------------------------------------
// Against a real registry
// ---------------------------------------------------------------------------------------------

fn docker_enabled() -> bool {
    std::env::var("QUARK_TEST_DOCKER").is_ok_and(|v| v == "1")
}

fn docker(args: &[&str]) -> (bool, String) {
    let out = Command::new("docker")
        .args(args)
        .output()
        .expect("docker runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

/// A `registry:2` container with a unique name, removed on drop, and local image tags to clean.
struct Registry {
    name: String,
    pub host: String,
    tags: std::cell::RefCell<Vec<String>>,
}

impl Registry {
    fn start() -> Registry {
        // The test's own HTTP client needs the same TLS provider the command installs.
        quark_cli::client::install_crypto();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let name = format!("quark-cli-test-registry-{}-{nanos}", std::process::id());
        let (ok, out) = docker(&[
            "run",
            "-d",
            "--rm",
            "--name",
            &name,
            "-p",
            "127.0.0.1::5000",
            "registry:2",
        ]);
        assert!(ok, "could not start registry:2: {out}");
        // From here on the container is removed when `reg` is dropped, even if a step fails.
        let mut reg = Registry {
            name: name.clone(),
            host: String::new(),
            tags: Default::default(),
        };
        let (ok, port) = docker(&["port", &name, "5000/tcp"]);
        assert!(ok, "{port}");
        reg.host = port
            .lines()
            .next()
            .unwrap()
            .trim()
            .replace("0.0.0.0", "127.0.0.1");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !reqwest::blocking::get(format!("{}/v2/", reg.url()))
            .is_ok_and(|r| r.status().as_u16() == 200)
        {
            assert!(Instant::now() < deadline, "registry did not come up");
            std::thread::sleep(Duration::from_millis(100));
        }
        reg
    }

    fn url(&self) -> String {
        format!("http://{}", self.host)
    }

    /// Pulls an image back with Docker, and remembers the tag to remove it later.
    fn pull(&self, reference: &str) -> String {
        let full = format!("{}/{reference}", self.host);
        let (ok, out) = docker(&["pull", "-q", &full]);
        assert!(ok, "docker pull {full} failed: {out}");
        self.tags.borrow_mut().push(full.clone());
        full
    }

    fn manifest(&self, repo: &str, reference: &str) -> (String, Value) {
        let r = reqwest::blocking::Client::new()
            .get(format!("{}/v2/{repo}/manifests/{reference}", self.url()))
            .header("Accept", "application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json")
            .send()
            .unwrap();
        assert!(r.status().is_success(), "{}", r.status());
        let digest = r.headers()["docker-content-digest"]
            .to_str()
            .unwrap()
            .to_string();
        (digest, r.json().unwrap())
    }

    fn has_blob(&self, repo: &str, digest: &str) -> bool {
        reqwest::blocking::Client::new()
            .head(format!("{}/v2/{repo}/blobs/{digest}", self.url()))
            .send()
            .is_ok_and(|r| r.status().is_success())
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        for t in self.tags.borrow().iter() {
            let _ = docker(&["rmi", "-f", t]);
        }
        let _ = docker(&["rm", "-f", &self.name]);
    }
}

fn push(q: &Quark, reg: &Registry, reference: &str, extra: &[&str]) -> Value {
    let url = reg.url();
    let mut args = vec!["image", "push", reference, "--registry", url.as_str()];
    args.extend_from_slice(extra);
    let r = q.run(&args);
    assert_eq!(r.code, 0, "quark {}: {}", args.join(" "), r.stderr);
    r.json()
}

#[test]
fn docker_save_archives_push_and_pull_back() {
    if !docker_enabled() {
        eprintln!("skipped: set QUARK_TEST_DOCKER=1 to push to a real registry");
        return;
    }
    let reg = Registry::start();
    let q = Quark::bare();
    let (ok, out) = docker(&["image", "inspect", "busybox:1.36"]);
    if !ok {
        let (ok, out2) = docker(&["pull", "-q", "busybox:1.36"]);
        assert!(ok, "{out}\n{out2}");
    }
    // A docker save archive, through --from.
    let archive = q.path("busybox.tar");
    let (ok, out) = docker(&["save", "-o", archive.to_str().unwrap(), "busybox:1.36"]);
    assert!(ok, "{out}");
    let v = push(
        &q,
        &reg,
        "ada/busybox:1",
        &["--from", archive.to_str().unwrap()],
    );
    assert_eq!(v["repository"], "ada/busybox");
    assert!(
        v["platforms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p.as_str().unwrap().contains(host_arch())),
        "{v}"
    );
    assert!(v["blobs"]["uploaded"].as_u64().unwrap() >= 2, "{v}");
    let (digest, _) = reg.manifest("ada/busybox", "1");
    assert_eq!(digest, v["digest"].as_str().unwrap());

    // Pushing the same image under another tag uploads nothing.
    let again = push(
        &q,
        &reg,
        "ada/busybox:2",
        &["--from", archive.to_str().unwrap()],
    );
    assert_eq!(again["blobs"]["uploaded"], 0, "{again}");

    // A second repository mounts the layers instead of uploading them.
    let mounted = push(
        &q,
        &reg,
        "ada/other:1",
        &[
            "--from",
            archive.to_str().unwrap(),
            "--mount-from",
            "ada/busybox",
        ],
    );
    assert!(
        mounted["blobs"]["mounted"].as_u64().unwrap() >= 2,
        "{mounted}"
    );
    assert_eq!(mounted["blobs"]["uploaded"], 0, "{mounted}");

    // The pushed image runs.
    let full = reg.pull("ada/busybox:1");
    let (ok, out) = docker(&["run", "--rm", &full, "echo", "pulled back"]);
    assert!(ok && out.contains("pulled back"), "{out}");

    // --docker saves the image itself; the command needs docker on its PATH for that.
    let docker_dir = Command::new("sh")
        .args(["-c", "dirname \"$(command -v docker)\""])
        .output()
        .unwrap();
    let docker_dir = String::from_utf8_lossy(&docker_dir.stdout)
        .trim()
        .to_string();
    let mut q = q;
    q.set("PATH", &format!("{docker_dir}:/usr/bin:/bin"));
    // The test's HOME is a temporary directory, so name the daemon Docker's context points at.
    let host = Command::new("docker")
        .args([
            "context",
            "inspect",
            "--format",
            "{{.Endpoints.docker.Host}}",
        ])
        .output()
        .unwrap();
    q.set("DOCKER_HOST", String::from_utf8_lossy(&host.stdout).trim());
    let v = push(&q, &reg, "ada/fromdocker:1", &["--docker", "busybox:1.36"]);
    assert_eq!(v["tag"], "1");
    reg.pull("ada/fromdocker:1");
}

#[test]
fn oci_layouts_and_multi_platform_indexes() {
    if !docker_enabled() {
        eprintln!("skipped: set QUARK_TEST_DOCKER=1 to push to a real registry");
        return;
    }
    let reg = Registry::start();
    let q = Quark::bare();

    // One platform from a layout directory, then the same layout as a tar archive.
    let dir = q.path("single");
    let l = Layout::new(&dir);
    let desc = l.image(
        host_arch(),
        &[layer(&[("hello.txt", b"hello from a layout\n")])],
    );
    l.finish(desc.clone());
    let v = push(&q, &reg, "ada/layout:1", &["--from", dir.to_str().unwrap()]);
    assert_eq!(v["digest"], desc["digest"]);
    assert_eq!(
        v["media_type"],
        "application/vnd.oci.image.manifest.v1+json"
    );
    reg.pull("ada/layout:1");

    let tarball = q.path("single.tar");
    let (ok, out) = {
        let o = Command::new("tar")
            .arg("-cf")
            .arg(&tarball)
            .arg("-C")
            .arg(&dir)
            .arg(".")
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    assert!(ok, "{out}");
    let v = push(
        &q,
        &reg,
        "ada/layout:tar",
        &["--from", tarball.to_str().unwrap()],
    );
    assert_eq!(v["digest"], desc["digest"]);

    // Two platforms sharing a layer, under an index.
    let dir = q.path("multi");
    let l = Layout::new(&dir);
    let shared = layer(&[("shared.txt", b"in both\n")]);
    let amd = l.image(
        "amd64",
        &[shared.clone(), layer(&[("arch.txt", b"amd64\n")])],
    );
    let arm = l.image("arm64", &[shared, layer(&[("arch.txt", b"arm64\n")])]);
    let index = l.index(vec![amd.clone(), arm.clone()]);
    l.finish(index.clone());
    let v = push(&q, &reg, "ada/multi:1", &["--from", dir.to_str().unwrap()]);
    assert_eq!(v["platforms"], json!(["linux/amd64", "linux/arm64"]));
    assert_eq!(v["media_type"], "application/vnd.oci.image.index.v1+json");
    assert_eq!(
        v["digest"], index["digest"],
        "an index pushed whole keeps its digest"
    );
    assert_eq!(
        v["blobs"]["uploaded"], 5,
        "two configs, the shared layer once, two own layers"
    );
    let (digest, body) = reg.manifest("ada/multi", "1");
    assert_eq!(digest, index["digest"].as_str().unwrap());
    assert_eq!(body["manifests"].as_array().unwrap().len(), 2);
    // Each platform's manifest is there by digest.
    reg.manifest("ada/multi", amd["digest"].as_str().unwrap());
    reg.manifest("ada/multi", arm["digest"].as_str().unwrap());
    reg.pull("ada/multi:1");
}

/// An HTTP/1.1 proxy in front of the registry that drops the connection instead of forwarding
/// chosen PATCH requests, the way a network failure would, so the registry never sees them.
struct CutProxy {
    pub addr: String,
    patches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    cut: std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
}

impl CutProxy {
    fn start(upstream: &str) -> CutProxy {
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let patches = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cut = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (p, c, up) = (patches.clone(), cut.clone(), upstream.to_string());
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let (p, c, up) = (p.clone(), c.clone(), up.clone());
                std::thread::spawn(move || {
                    let Ok(mut server) = std::net::TcpStream::connect(&up) else {
                        return;
                    };
                    let mut client_r = std::io::BufReader::new(client.try_clone().unwrap());
                    let mut server_r = std::io::BufReader::new(server.try_clone().unwrap());
                    let mut client = client;
                    loop {
                        let Some((head, body, method)) = read_message(&mut client_r, None) else {
                            return;
                        };
                        if method == "PATCH" {
                            let n = p.fetch_add(1, Ordering::SeqCst);
                            if c.lock().unwrap().contains(&n) {
                                // Drop both connections without forwarding anything.
                                return;
                            }
                        }
                        if server
                            .write_all(&head)
                            .and_then(|_| server.write_all(&body))
                            .is_err()
                        {
                            return;
                        }
                        let Some((rhead, rbody, _)) = read_message(&mut server_r, Some(&method))
                        else {
                            return;
                        };
                        if client
                            .write_all(&rhead)
                            .and_then(|_| client.write_all(&rbody))
                            .is_err()
                        {
                            return;
                        }
                    }
                });
            }
        });
        CutProxy { addr, patches, cut }
    }

    /// Drops the PATCH requests with these numbers (counted from 0 since the proxy started).
    fn cut(&self, which: &[usize]) {
        *self.cut.lock().unwrap() = which.to_vec();
    }

    fn patches(&self) -> usize {
        self.patches.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Reads one HTTP/1.1 message: its head, its body (by Content-Length) and, for a request, its
/// method. `request_method` is set when reading a response, which has no body for HEAD.
fn read_message(
    r: &mut impl std::io::BufRead,
    request_method: Option<&str>,
) -> Option<(Vec<u8>, Vec<u8>, String)> {
    let mut head = Vec::new();
    loop {
        let mut line = Vec::new();
        if r.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        head.extend_from_slice(&line);
        if line == b"\r\n" {
            break;
        }
    }
    let text = String::from_utf8_lossy(&head).to_string();
    let first = text.lines().next().unwrap_or("").to_string();
    let len: usize = text
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse().unwrap_or(0))
        })
        .unwrap_or(0);
    let status_without_body =
        request_method == Some("HEAD") || first.contains(" 204 ") || first.contains(" 304 ");
    let mut body = vec![0u8; if status_without_body { 0 } else { len }];
    std::io::Read::read_exact(r, &mut body).ok()?;
    let method = first.split(' ').next().unwrap_or("").to_string();
    Some((head, body, method))
}

#[test]
fn an_interrupted_upload_resumes_where_it_stopped() {
    if !docker_enabled() {
        eprintln!("skipped: set QUARK_TEST_DOCKER=1 to push to a real registry");
        return;
    }
    let reg = Registry::start();
    let proxy = CutProxy::start(&reg.host);
    let mut q = Quark::bare();
    let dir = q.path("big");
    let l = Layout::new(&dir);
    // Random bytes do not compress, so the layer stays about as large as its content.
    let mut big = vec![0u8; 24 << 20];
    let mut f = std::fs::File::open("/dev/urandom").unwrap();
    std::io::Read::read_exact(&mut f, &mut big).unwrap();
    let big_layer = layer(&[("data.bin", &big)]);
    let layer_digest = sha(&big_layer.0);
    let layer_size = big_layer.0.len() as u64;
    let desc = l.image(host_arch(), &[big_layer]);
    l.finish(desc.clone());
    let via_proxy = format!("http://{}", proxy.addr);
    let args = [
        "image",
        "push",
        "ada/big:1",
        "--from",
        dir.to_str().unwrap(),
        "--registry",
        via_proxy.as_str(),
        "--chunk-size",
        "1Mi",
    ];

    // PATCH 0 is the small config blob; 1, 2 and 3 are the layer's first three chunks. The
    // connection breaks while the fourth chunk is sent and retries are off: the command stops.
    proxy.cut(&[4]);
    q.set("QUARK_RETRIES", "0");
    let r = q.run(&args);
    assert_eq!(r.code, exit::UNAVAILABLE, "{}", r.stderr);
    assert!(
        r.error()["hint"].as_str().unwrap().contains("resumes"),
        "{}",
        r.stderr
    );
    assert!(
        !reg.has_blob("ada/big", &layer_digest),
        "the layer is not complete"
    );
    let state = q.config_dir().join("push-state.json");
    assert!(
        std::fs::read_to_string(&state)
            .unwrap()
            .contains(&layer_digest),
        "the open upload was saved"
    );

    // The next run picks the upload up after the three chunks the registry has.
    proxy.cut(&[]);
    let r = q.run(&args);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v = r.json();
    assert_eq!(v["resumed_bytes"], 3 << 20, "{v}");
    assert_eq!(
        v["blobs"]["existing"], 1,
        "the config went up in the first run"
    );
    assert_eq!(v["digest"], desc["digest"]);
    assert!(reg.has_blob("ada/big", &layer_digest));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    assert!(
        saved["uploads"].as_object().unwrap().is_empty(),
        "finished uploads are forgotten"
    );
    let chunks = layer_size.div_ceil(1 << 20) as usize;
    assert_eq!(proxy.patches(), 5 + (chunks - 3), "no chunk was sent twice");
    reg.pull("ada/big:1");

    // Within one run, a broken chunk is retried after asking the registry what it has.
    let before = proxy.patches();
    proxy.cut(&[before + 2, before + 7]);
    q.set("QUARK_RETRIES", "3");
    let other = [
        "image",
        "push",
        "ada/big2:1",
        "--from",
        dir.to_str().unwrap(),
        "--registry",
        via_proxy.as_str(),
        "--chunk-size",
        "1Mi",
    ];
    let r = q.run(&other);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["blobs"]["uploaded"], 2, "the config and the layer");
    assert_eq!(
        proxy.patches() - before,
        1 + chunks + 2,
        "each broken chunk was sent once more"
    );
    assert!(reg.has_blob("ada/big2", &layer_digest));
}
