//! QUARK_OBSERVE_DOCKER=1 cargo test -p quark-server --test observability
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use quark_observe::{DATASOURCE, ScrapeConfig, grafana_env};
use quark_server::keys::Keys;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::{Child, Command},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn docker(args: &[&str]) -> String {
    let output = Command::new("docker").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Container(String);
impl Container {
    fn run(port: &str, options: &[&str]) -> (Self, String) {
        let name = format!("quark-observe-{}", hex::encode(rand::random::<[u8; 8]>()));
        let binding = format!("127.0.0.1::{port}");
        let mut args = vec![
            "run",
            "-d",
            "--name",
            &name,
            "-p",
            &binding,
            "--add-host",
            "host.docker.internal:host-gateway",
        ];
        args.extend(options);
        docker(&args);
        let guard = Self(name);
        let local = docker(&["port", &guard.0, port]);
        (guard, format!("http://{local}"))
    }
}
impl Drop for Container {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = Command::new("docker")
                .args(["logs", "--tail", "10", &self.0])
                .status();
        }
        let _ = Command::new("docker")
            .args(["rm", "-f", "-v", &self.0])
            .output();
    }
}

#[tokio::test]
async fn binary_and_sidecars() {
    if std::env::var("QUARK_OBSERVE_DOCKER").as_deref() != Ok("1") {
        return;
    }
    let http = client();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let address = format!("host.docker.internal:{port}");
    let api = Api {
        base: format!("http://localhost:{port}"),
        http,
    };
    let values: Value =
        serde_yaml::from_str(include_str!("../../../../deploy/chart/values.yaml")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let token = secrets::opaque();
    let account = "/var/run/secrets/kubernetes.io/serviceaccount";
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join("token"), &token).unwrap();
    symlink(
        "/etc/ssl/certs/ca-certificates.crt",
        dir.path().join("ca.crt"),
    )
    .unwrap();
    let scrape = ScrapeConfig {
        address: &address,
        token_file: &format!("{account}/token"),
        interval: 1,
        refresh: 1,
    };
    fs::write(dir.path().join("prom.yml"), scrape.yaml().unwrap()).unwrap();
    let (_prom, prom) = Container::run(
        "9090",
        &[
            "--read-only",
            "--user",
            "65532:65532",
            "--tmpfs",
            "/prometheus:uid=65532,gid=65532",
            "-v",
            &format!("{}:{account}:ro", dir.path().display()),
            "--add-host",
            "kubernetes.default.svc:127.0.0.1",
            values["prometheus"]["image"].as_str().unwrap(),
            &format!("--config.file={account}/prom.yml"),
            "--storage.tsdb.path=/prometheus",
        ],
    );
    // Docker reaches the host across its bridge, unlike the chart's shared loopback.
    let env: Vec<_> = grafana_env(&api.base)
        .into_iter()
        .filter(|(k, _)| *k != "GF_AUTH_PROXY_WHITELIST")
        .map(|(k, v)| {
            if k == "GF_SERVER_HTTP_ADDR" {
                "GF_SERVER_HTTP_ADDR=0.0.0.0".to_owned()
            } else {
                format!("{k}={v}")
            }
        })
        .collect();
    let mut options: Vec<_> = env.iter().flat_map(|kv| ["-e", kv.as_str()]).collect();
    options.extend([
        "--read-only",
        "--user",
        "65532:65532",
        "--tmpfs",
        "/var/lib/grafana:uid=65532,gid=65532",
        values["grafana"]["image"].as_str().unwrap(),
    ]);
    let (_grafana, grafana) = Container::run("3000", &options);
    let key = rand::random::<[u8; 32]>();
    let setup = secrets::opaque();
    let log = data.path().join("server.log");
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_quark-server"))
            .env_clear()
            .env("QUARK_DATA_DIR", data.path())
            .env("QUARK_CLUSTER", "fake")
            .env("QUARK_MASTER_KEY", STANDARD.encode(key))
            .env("QUARK_SETUP_TOKEN", &setup)
            .env("QUARK_LISTEN", format!("0.0.0.0:{port}"))
            .env("QUARK_BASE_URL", &api.base)
            // Grafana's own way back to the server, which the chart points at the pod's loopback.
            // The way workloads take keeps its default, an address that leads nowhere from here.
            .env("QUARK_GRAFANA_DATASOURCE_URL", format!("http://{address}"))
            .env("QUARK_PROMETHEUS_URL", &prom)
            .env("QUARK_GRAFANA_URL", &grafana)
            .env("QUARK_METRICS_TOKEN", &token)
            .stdout(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let pause = Duration::from_millis(500);
    for _ in 0..60 {
        if api
            .get("/readyz")
            .send()
            .await
            .is_ok_and(|r| r.status() == 200)
        {
            break;
        }
        tokio::time::sleep(pause).await;
    }
    let admin = api.setup(&setup).await;
    let owner = admin.member("grace").await;
    let other = admin.member("linus").await;
    let j = value(owner.post("/api/v1/jobs").json(&job())).await;
    let id = j["id"].as_str().unwrap();
    let cred = metrics_token(&Keys::new(key), id);
    for _ in 0..60 {
        if value(owner.get(&format!("/api/v1/jobs/{id}"))).await["state"] == "running" {
            break;
        }
        tokio::time::sleep(pause).await;
    }
    status(
        api.post(PUSH)
            .bearer_auth(&cred)
            .body("loss{quark_owner=\"linus\"} 7"),
        204,
    )
    .await;
    let mut spec = dashboard();
    spec["charts"][0]["kind"] = json!("stat");
    let d = value(owner.post(LIST).json(&spec)).await;
    let path = format!("/grafana/api/dashboards/uid/{}", d["id"].as_str().unwrap());
    let query = |u: &Api| u.post(QUERY).json(&json!({"query":"loss"}));
    for _ in 0..120 {
        if owner.get(&path).send().await.unwrap().status() == 200
            && value(query(&owner)).await["series"]
                .as_array()
                .unwrap()
                .len()
                == 1
        {
            break;
        }
        tokio::time::sleep(pause).await;
    }
    // Each scrape job keeps its own clock, so the first visits land at different moments: the
    // pushed series arriving says nothing yet about the other two routes.
    let mut unvisited = vec![SD, PUSHED, "/metrics"];
    for _ in 0..60 {
        let logs = fs::read_to_string(&log).unwrap();
        unvisited.retain(|route| {
            !logs
                .lines()
                .any(|l| l.contains(&format!("path={route} ")) && l.contains("status=200"))
        });
        if unvisited.is_empty() {
            break;
        }
        tokio::time::sleep(pause).await;
    }
    assert!(unvisited.is_empty(), "never scraped: {unvisited:?}");
    assert_eq!(value(query(&owner)).await["series"][0]["points"][0][1], 7.);
    assert_eq!(value(query(&other)).await["series"], json!([]));
    assert_eq!(
        value(
            owner
                .post(&format!("{QUERY}?job=train"))
                .json(&json!({"query":"loss{quark_id=\"$job\"}"}))
        )
        .await["series"][0]["labels"]["quark_id"],
        id
    );
    let view = value(owner.get(&path)).await;
    let embed = d["embed_path"].as_str().unwrap();
    status(owner.get(embed), 200).await;
    status(other.get(embed), 403).await;
    status(other.get(&path), 403).await;
    let mut target = view["dashboard"]["panels"][0]["targets"][0].clone();
    target["intervalMs"] = json!(1000);
    target["maxDataPoints"] = json!(400);
    for (u, mine) in [(&owner, true), (&other, false)] {
        let result = value(
            u.post("/grafana/api/ds/query")
                .json(&json!({"queries":[target],"from":"now-5m","to":"now"})),
        )
        .await;
        let a = &result["results"]["A"];
        assert_eq!(a["status"], 200, "{a}");
        assert_eq!(
            a["frames"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["data"]["values"][1][0] == 7.),
            mine,
            "{a}"
        );
        let direct = value(
            u.get(&format!(
                "/grafana/api/datasources/proxy/uid/{DATASOURCE}/api/v1/query?query=loss"
            ))
            .header("X-Grafana-User", "ada")
            .header("X-WEBAUTH-ROLE", "Admin"),
        )
        .await;
        assert_eq!(
            direct["data"]["result"].as_array().unwrap().len(),
            usize::from(mine),
            "{direct}"
        );
    }
}
