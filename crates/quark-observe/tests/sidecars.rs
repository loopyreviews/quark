//! QUARK_OBSERVE_DOCKER=1 cargo test -p quark-observe --test sidecars -- --nocapture
#![cfg(unix)]
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, Uri, header},
    routing::{any, get},
};
use quark_model::{ChartKind, MetricQuery, Role};
use quark_observe::*;
use serde_json::{Value, json};
use std::{
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const PROM: &str = "prom/prometheus:v3.5.1";
const GRAFANA: &str = "grafana/grafana:12.3.3";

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
        let name = format!("quark-observe-{}", Uuid::new_v4());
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

struct Mock {
    secret: String,
    prom: String,
    sd: Value,
    pushed: String,
    http: reqwest::Client,
}
impl Mock {
    fn auth(&self, h: &HeaderMap) -> Result<(), StatusCode> {
        if h.get(header::AUTHORIZATION)
            .is_some_and(|s| s == &format!("Bearer {}", self.secret))
        {
            Ok(())
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    }
}

async fn proxy(
    State(m): State<Arc<Mock>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    if !headers
        .get(DATASOURCE_HEADER)
        .is_some_and(|v| v == m.secret.as_str())
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let user = headers
        .get("X-Grafana-User")
        .and_then(|h| h.to_str().ok())
        .ok_or(StatusCode::FORBIDDEN)?;
    let viewer = Viewer {
        username: user,
        role: Role::Member,
    };
    let params = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .chain(url::form_urlencoded::parse(&body))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let req = upstream(
        viewer,
        uri.path().strip_prefix("/internal/prom").unwrap(),
        params,
    )
    .map_err(|e| {
        eprintln!("proxy: {e}");
        StatusCode::BAD_REQUEST
    })?;
    let Upstream::Request { path, params } = req else {
        return Ok(Json(json!({"status":"success","data":{}})));
    };
    let r = m
        .http
        .get(format!("{}{path}", m.prom))
        .query(&params)
        .send()
        .await
        .unwrap();
    Ok(Json(r.json().await.unwrap()))
}

async fn metrics(State(m): State<Arc<Mock>>, h: HeaderMap) -> Result<&'static str, StatusCode> {
    m.auth(&h)?;
    Ok("quark_registry_bytes 12\n")
}

async fn discovery(State(m): State<Arc<Mock>>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    m.auth(&h)?;
    Ok(Json(m.sd.clone()))
}

async fn pushed(State(m): State<Arc<Mock>>, h: HeaderMap) -> Result<String, StatusCode> {
    m.auth(&h)?;
    Ok(m.pushed.clone())
}

/// A workload as people write them: a script behind a file server, which sends the text format
/// and no Content-Type to say so. Prometheus 3 refuses that unless the scrape job names what
/// to assume.
async fn pod(h: HeaderMap) -> axum::response::Response {
    assert!(h.get(header::AUTHORIZATION).is_none());
    axum::response::Response::new(axum::body::Body::from(concat!(
        "loss{quark_owner=\"grace\",quark_id=\"bad\",quark_fake=\"bad\",",
        "quark_pipeline=\"bad\",job=\"bad\",instance=\"bad\"} 7\n"
    )))
}

async fn resource() -> &'static str {
    concat!(
        "pod_memory_working_set_bytes{namespace=\"quark-ada\",pod=\"j-0123456789-1-0\",quark_owner=\"grace\"} 13\n",
        "pod_memory_working_set_bytes{namespace=\"quark-grace\",pod=\"s-0123456789-3-0\"} 17\n",
        "pod_memory_working_set_bytes{namespace=\"other\",pod=\"j-0123456789-1-0\"} 99\n",
    )
}

fn mock_server(state: Mock) -> Router {
    Router::new()
        .route("/metrics", get(metrics))
        .route("/internal/prometheus/sd", get(discovery))
        .route("/internal/metrics/pushed", get(pushed))
        .route("/pod", get(pod))
        .route("/resource", get(resource))
        .route("/internal/prom/{*path}", any(proxy))
        .with_state(Arc::new(state))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sidecars() {
    if std::env::var("QUARK_OBSERVE_DOCKER").as_deref() != Ok("1") {
        return;
    }
    #[allow(deprecated)] // Match the server’s explicitly selected provider.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let address = format!(
        "host.docker.internal:{}",
        listener.local_addr().unwrap().port()
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    use std::os::unix::fs::{PermissionsExt, symlink};
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let secret = Uuid::new_v4().to_string();
    std::fs::write(path.join("token"), &secret).unwrap();
    symlink("/etc/ssl/certs/ca-certificates.crt", path.join("ca.crt")).unwrap();
    let account = "/var/run/secrets/kubernetes.io/serviceaccount";
    let config = ScrapeConfig {
        address: &address,
        token_file: &format!("{account}/token"),
        interval: 1,
        refresh: 1,
    };
    std::fs::write(path.join("prometheus.yml"), config.yaml().unwrap()).unwrap();
    let mount = format!("{}:{account}:ro", path.display());
    let file = format!("{account}/prometheus.yml");
    docker(&[
        "run",
        "--rm",
        "--name",
        &format!("quark-observe-check-{}", Uuid::new_v4()),
        "-v",
        &mount,
        "--entrypoint",
        "/bin/promtool",
        PROM,
        "check",
        "config",
        &file,
    ]);
    // Keep the generated jobs intact. Exercise the same node relabelling
    // against a resource exposition fixture without connecting to Kubernetes.
    let snapshot = config
        .yaml_with_workloads(&[Workload {
            owner: "grace".into(),
            id: "s-0123456789".into(),
            name: "serve".into(),
            pipeline: Some("run".into()),
        }])
        .unwrap();
    let mut fixture: Value = serde_yaml::from_str(&snapshot).unwrap();
    let jobs = fixture["scrape_configs"].as_array_mut().unwrap();
    let rules =
        jobs.iter().find(|j| j["job_name"] == "nodes").unwrap()["metric_relabel_configs"].clone();
    jobs.push(
        json!({"job_name":"fixture","static_configs":[{"targets":[address]}],
        "metrics_path":"/resource","metric_relabel_configs":rules}),
    );
    std::fs::write(
        path.join("fixture.yml"),
        serde_yaml::to_string(&fixture).unwrap(),
    )
    .unwrap();
    let (_prom, prom_url) = Container::run(
        "9090",
        &[
            "-v",
            &mount,
            "--add-host",
            "kubernetes.default.svc:127.0.0.1",
            PROM,
            &format!("--config.file={account}/fixture.yml"),
        ],
    );
    let workload = Workload {
        owner: "ada".into(),
        id: "j-0123456789".into(),
        name: "train".into(),
        pipeline: None,
    };
    let sd = http_sd(&[Target {
        address: address.clone(),
        path: "/pod".into(),
        interval: 1,
        workload,
    }]);
    let mut store = PushStore::default();
    store
        .push(
            &Workload {
                owner: "grace".into(),
                id: "s-0123456789".into(),
                name: "serve".into(),
                pipeline: Some("run".into()),
            },
            b"loss{quark_owner=\"ada\"} 11",
            Instant::now(),
        )
        .unwrap();
    let app = mock_server(Mock {
        secret: secret.clone(),
        prom: prom_url.clone(),
        sd,
        pushed: store.render(Instant::now()),
        http: http.clone(),
    });
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let env: Vec<_> = grafana_env("http://localhost")
        .into_iter()
        .filter(|(k, _)| *k != "GF_AUTH_PROXY_WHITELIST")
        .map(|(k, v)| {
            let v = if k == "GF_SERVER_HTTP_ADDR" {
                "0.0.0.0".into()
            } else {
                v
            };
            format!("{k}={v}")
        })
        .collect();
    let mut args: Vec<_> = env.iter().flat_map(|kv| ["-e", kv.as_str()]).collect();
    args.extend(["--tmpfs", "/var/lib/grafana:uid=472,gid=0", GRAFANA]);
    let (_grafana, grafana_url) = Container::run("3000", &args);
    let grafana = Grafana::new(&grafana_url).unwrap();
    let prom = Prometheus::new(&prom_url).unwrap();
    let admin = Viewer {
        username: "linus",
        role: Role::Admin,
    };
    let ada = Viewer {
        username: "ada",
        role: Role::Member,
    };
    let grace = Viewer {
        username: "grace",
        role: Role::Viewer,
    };
    let mut q = MetricQuery {
        query: "loss".into(),
        start: None,
        end: None,
        step: None,
    };
    for _ in 0..120 {
        if prom
            .query(admin, &q)
            .await
            .is_ok_and(|r| r.series.len() == 2)
            && prom
                .query(
                    admin,
                    &MetricQuery {
                        query: "pod_memory_working_set_bytes".into(),
                        ..q.clone()
                    },
                )
                .await
                .is_ok_and(|r| r.series.len() == 2)
            && grafana.health().await.is_ok()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let all = prom.query(admin, &q).await.unwrap();
    assert_eq!(all.series.len(), 2, "{all:?}");
    for (viewer, job, value) in [(ada, "workloads", 7.), (grace, "pushed", 11.)] {
        let result = prom.query(viewer, &q).await.unwrap();
        assert_eq!(result.series.len(), 1);
        let sample = &result.series[0];
        assert_eq!(sample.labels["quark_owner"], viewer.username);
        assert_eq!(sample.points[0].1, value);
        assert_eq!(sample.labels["job"], job);
        assert!(sample.labels.values().all(|v| v != "bad"));
    }
    let node_query = MetricQuery {
        query: "pod_memory_working_set_bytes".into(),
        ..q.clone()
    };
    assert_eq!(
        prom.query(admin, &node_query).await.unwrap().series.len(),
        2
    );
    for (viewer, kind, id) in [
        (ada, "job", "j-0123456789"),
        (grace, "service", "s-0123456789"),
    ] {
        let r = prom.query(viewer, &node_query).await.unwrap();
        assert_eq!(r.series.len(), 1);
        assert_eq!(r.series[0].labels["quark_id"], id);
        assert_eq!(r.series[0].labels["quark_kind"], kind);
        if kind == "service" {
            assert_eq!(r.series[0].labels["quark_name"], "serve");
            assert_eq!(r.series[0].labels["quark_pipeline"], "run");
        }
    }
    let registry_query = MetricQuery {
        query: "quark_registry_bytes".into(),
        ..q.clone()
    };
    assert_eq!(
        prom.query(admin, &registry_query)
            .await
            .unwrap()
            .series
            .len(),
        1
    );
    assert!(
        prom.query(ada, &registry_query)
            .await
            .unwrap()
            .series
            .is_empty()
    );
    let now = std::time::SystemTime::now();
    let range = MetricQuery {
        start: Some((now - Duration::from_secs(30)).into()),
        end: Some(now.into()),
        step: Some(quark_model::DurationSecs(1)),
        ..q.clone()
    };
    let result = prom.query(ada, &range).await.unwrap();
    assert_eq!(result.series.len(), 1);
    assert!(!result.series[0].points.is_empty());
    assert!(result.series[0].points.iter().all(|p| p.1 == 7.));
    q.query = "loss{quark_owner=\"grace\"}".into();
    assert!(prom.query(ada, &q).await.unwrap().series.is_empty());
    q.query = "invalid(".into();
    assert!(matches!(
        prom.query(admin, &q).await,
        Err(PromError::BadQuery(_))
    ));
    grafana.health().await.unwrap();
    for _ in 0..2 {
        grafana
            .ensure_datasource(&format!("http://{address}"), &secret)
            .await
            .unwrap();
    }
    grafana.ensure_user(grace).await.unwrap();
    grafana.ensure_user(admin).await.unwrap();
    let mut spec = job_dashboard("j-0123456789");
    spec.charts.truncate(2);
    spec.charts[0].query = "loss{quark_id=\"$job\"}".into();
    spec.charts[0].kind = ChartKind::Stat;
    // Not a bare selector: a panel asks what it is as the range ends, joined by what it last
    // was along the range.
    spec.charts[1].query = "sum(loss{quark_id=\"$job\"})".into();
    spec.charts[1].kind = ChartKind::Gauge;
    for _ in 0..2 {
        let folder = grafana.ensure_folder(ada).await.unwrap();
        let link = grafana.save(&folder, "example", &spec).await.unwrap();
        assert!(link.starts_with("/grafana/d/example/") && link.ends_with("?kiosk"));
    }
    let api = format!("{grafana_url}/grafana/api");
    let dashboard = http
        .get(format!("{api}/dashboards/uid/example"))
        .header(USER_HEADER, "ada")
        .header(ROLE_HEADER, "Viewer")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let denied = http
        .get(format!("{api}/dashboards/uid/example"))
        .header(USER_HEADER, "grace")
        .header(ROLE_HEADER, "Viewer")
        .send()
        .await
        .unwrap();
    assert!(matches!(
        denied.status(),
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    // Panels of latest values ask for the last value in the dashboard's range. Grafana fills the
    // range in, and the datasource confines what it sends like any other query.
    let panels = &dashboard["dashboard"]["panels"];
    assert_eq!(
        panels[0]["targets"][0]["expr"],
        "last_over_time(loss{quark_id=\"j-0123456789\"}[$__range])"
    );
    assert_eq!(
        panels[1]["targets"][0]["expr"],
        "(sum(loss{quark_id=\"j-0123456789\"})) or \
         last_over_time((sum(loss{quark_id=\"j-0123456789\"}))[$__range:$__interval])"
    );
    for panel in 0..2 {
        let mut target = panels[panel]["targets"][0].clone();
        assert_eq!(target["instant"], true);
        target["intervalMs"] = json!(15000);
        target["maxDataPoints"] = json!(50);
        for viewer in [ada, grace] {
            let resp = http
                .post(format!("{api}/ds/query"))
                .header(USER_HEADER, viewer.username)
                .header(ROLE_HEADER, "Viewer")
                .json(&json!({"queries":[target],"from":"now-5m","to":"now"}))
                .send()
                .await
                .unwrap();
            let body = resp.text().await.unwrap();
            let result: Value = serde_json::from_str(&body).unwrap();
            let a = &result["results"]["A"];
            assert!(a["error"].is_null(), "{body}");
            let frames = a["frames"].as_array().unwrap_or_else(|| panic!("{body}"));
            assert_eq!(a["status"], 200, "{body}");
            assert!(!body.contains("$__"), "{body}");
            if viewer.username == "grace" {
                // Grafana may return a schema-only frame even when there are no samples.
                assert!(
                    frames.iter().all(|f| f["data"]["values"] == json!([])),
                    "{body}"
                );
            }
            if viewer.username == "ada" {
                assert_eq!(frames[0]["data"]["values"][1][0], 7, "{body}");
            }
        }
    }
    grafana.delete("example").await.unwrap();
    grafana.delete("example").await.unwrap();
    server.abort();
}
