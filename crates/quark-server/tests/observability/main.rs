//! Whole-server telemetry, including the real binary when QUARK_OBSERVE_DOCKER=1.
#[cfg(unix)]
mod observability_docker;
use quark_server::{
    AppState, Config, auth::secrets, clock::ManualClock, cluster::FakeCluster, config::Secret,
    seams::metrics_token, state::Parts,
};
use quark_store::Store;
use reqwest::{Client, Method, RequestBuilder, Response, header};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::net::TcpListener;

fn client() -> Client {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
}
struct Api {
    base: String,
    http: Client,
}
impl Api {
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("{}{path}", self.base))
    }
    async fn login(&self, r: RequestBuilder) -> Api {
        let resp = r.send().await.unwrap();
        assert!(resp.status().is_success(), "{}", resp.text().await.unwrap());
        let cookies: Vec<_> = resp
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().split(';').next().unwrap())
            .collect();
        let csrf = cookies
            .iter()
            .find(|v| v.contains("csrf="))
            .unwrap()
            .split_once('=')
            .unwrap()
            .1;
        let mut h = header::HeaderMap::new();
        h.insert(header::COOKIE, cookies.join("; ").parse().unwrap());
        h.insert("x-quark-csrf", csrf.parse().unwrap());
        Api {
            base: self.base.clone(),
            http: Client::builder()
                .default_headers(h)
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        }
    }
    async fn setup(&self, token: &str) -> Api {
        self.login(self.post("/api/v1/auth/setup").json(&json!({"setup_token":token,"username":"ada","email":"ada@example.com","password":secrets::opaque()}))).await
    }
    async fn member(&self, name: &str) -> Api {
        let pass = secrets::opaque();
        success(
            self.post("/api/v1/users")
                .json(&json!({"username":name,"role":"member","password":pass})),
        )
        .await;
        self.login(
            self.post("/api/v1/auth/login")
                .json(&json!({"login":name,"password":pass})),
        )
        .await
    }
    fn get(&self, path: &str) -> RequestBuilder {
        self.request(Method::GET, path)
    }
    fn post(&self, path: &str) -> RequestBuilder {
        self.request(Method::POST, path)
    }
}
async fn success(r: RequestBuilder) -> Response {
    let resp = r.send().await.unwrap();
    assert!(
        resp.status().is_success(),
        "{} {}",
        resp.status(),
        resp.text().await.unwrap()
    );
    resp
}
async fn value(r: RequestBuilder) -> Value {
    success(r).await.json().await.unwrap()
}
async fn status(r: RequestBuilder, want: u16) {
    let resp = r.send().await.unwrap();
    assert_eq!(resp.status(), want, "{}", resp.text().await.unwrap());
}

fn job() -> Value {
    json!({"name":"train","command":["sleep","240"],"image":"busybox","max_runtime":"2h","resources":{"cpu":"2","memory":"1Gi"},"metrics":{"port":9090,"path":"/custom"}})
}
fn dashboard() -> Value {
    json!({"name":"progress","target":{"job":"train"},"charts":[{"title":"Loss","query":"loss{quark_id=\"$job\"}"}]})
}

struct Test {
    api: Api,
    state: AppState,
    cluster: Arc<FakeCluster>,
    clock: Arc<ManualClock>,
    token: String,
    setup: String,
    _dir: tempfile::TempDir,
}
impl Drop for Test {
    fn drop(&mut self) {
        self.state.begin_shutdown();
    }
}
impl Test {
    async fn new(adjust: impl FnOnce(&mut Config)) -> Self {
        let http = client();
        let dir = tempfile::tempdir().unwrap();
        let setup = secrets::opaque();
        let token = secrets::opaque();
        let mut config = Config::for_tests(dir.path(), &setup);
        config.metrics.token = Some(Secret::new(&token));
        adjust(&mut config);
        let cluster = Arc::new(FakeCluster::scripted());
        // As on a real cluster: the namespace Quark is installed in was made by whoever
        // installed it, and is not Quark's to make or adopt.
        cluster.add_namespace(&config.namespace);
        let capacity = quark_model::Resources::new(8000, 16384, 0);
        cluster.add_node(quark_kube::NodeObservation {
            name: "worker".into(),
            ready: true,
            capacity,
            allocatable: capacity,
            labels: [("kubernetes.io/hostname".into(), "worker".into())].into(),
            ..Default::default()
        });
        let clock = Arc::new(ManualClock::new(chrono::Utc::now()));
        let (state, _) = AppState::new(Parts {
            config,
            store: Store::open(dir.path()).await.unwrap(),
            clock: clock.clone(),
            cluster: cluster.clone(),
        })
        .await
        .unwrap();
        quark_server::control::nodes::pass(&state).await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut stop = state.shutdown_signal();
        tokio::spawn(quark_server::serve(listener, state.clone(), async move {
            AppState::stopping(&mut stop).await
        }));
        Self {
            api: Api { http, base },
            cluster,
            state,
            clock,
            token,
            setup,
            _dir: dir,
        }
    }
    async fn settle(&self) {
        quark_server::control::settle(&self.state).await.unwrap();
    }
    fn scrape(&self, path: &str) -> RequestBuilder {
        self.api.get(path).bearer_auth(&self.token)
    }
}
const SD: &str = "/internal/prometheus/sd";
const PUSH: &str = "/internal/metrics/push";
const PUSHED: &str = "/internal/metrics/pushed";
const QUERY: &str = "/api/v1/metrics/query";
const LIST: &str = "/api/v1/dashboards";

#[tokio::test]
async fn lifecycle() {
    let t = Test::new(|_| {}).await;
    let a = t.api.setup(&t.setup).await;
    for route in ["/metrics", SD, PUSHED] {
        status(a.get(route), 401).await;
        status(t.api.get(route).bearer_auth("wrong"), 401).await;
        success(t.scrape(route)).await;
    }
    status(a.post(PUSH).body("x 1"), 401).await;
    status(t.api.post(PUSH).bearer_auth(&t.token), 401).await;
    status(t.api.post(QUERY).json(&json!({"query":"x"})), 401).await;
    status(a.post(QUERY).json(&json!({"query":"x"})), 501).await;
    status(a.get("/grafana/"), 501).await;
    for path in [
        "/grafana/",
        "/grafana/login",
        "/grafana/api/user",
        "/grafana/dashboard/snapshot/x",
    ] {
        status(t.api.get(path), 401).await;
    }
    let id = value(a.post("/api/v1/jobs").json(&job())).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(value(t.scrape(SD)).await, json!([]));
    assert!(
        success(t.scrape("/metrics"))
            .await
            .text()
            .await
            .unwrap()
            .contains("quark_queue_depth{pool=\"any\",priority=\"normal\"} 1")
    );
    t.settle().await;
    let pod = format!("{id}-1-0");
    t.cluster.set_running("quark-ada", &pod).unwrap();
    t.cluster
        .set_addresses("quark-ada", &pod, "::1".into(), "::1".into())
        .unwrap();
    t.settle().await;
    let sd = value(t.scrape(SD)).await;
    assert_eq!(sd[0]["targets"][0], "[::1]:9090");
    assert_eq!(sd[0]["labels"]["__metrics_path__"], "/custom");
    assert_eq!(sd[0]["labels"]["quark_id"], id);
    let cred = metrics_token(&t.state.keys, &id);
    let push = |text: String| t.api.post(PUSH).bearer_auth(&cred).body(text);
    status(
        push("loss{quark_owner=\"grace\",quark_id=\"bad\"} 7".into()),
        204,
    )
    .await;
    let bad = push("x 1\ny !".into()).send().await.unwrap();
    assert_eq!(bad.status(), 400);
    assert!(bad.text().await.unwrap().contains("line 2"));
    status(push("x".repeat(1048577)), 413).await;
    status(push((0..5001).map(|i| format!("v{i} 1\n")).collect()), 429).await;
    status(
        push(format!(
            "x{{{}}} 1",
            (0..33)
                .map(|i| format!("l{i}=\"x\""))
                .collect::<Vec<_>>()
                .join(",")
        )),
        429,
    )
    .await;
    let start = t.state.store.open_intervals().await.unwrap()[0].started_at;
    t.clock.set(start + chrono::Duration::minutes(30));
    let scrape = success(t.scrape("/metrics")).await.text().await.unwrap();
    for target in [
        "quark_owner_cu_rate{quark_owner=\"ada\"} 2",
        "quark_node_cu_rate{node=\"worker\"} 2",
        "quark_running_pods{node=\"worker\",quark_owner=\"ada\"} 1",
        "quark_node_resources{category=\"allocated\",node=\"worker\",resource=\"cores\"} 2",
        "quark_scheduler_passes_total",
        "quark_api_requests_total",
    ] {
        assert!(scrape.contains(target), "{target}");
    }
    assert!(
        scrape
            .lines()
            .any(|l| l.starts_with("quark_workload_cu_used{") && l.ends_with(" 1"))
    );
    t.cluster.finish("quark-ada", &pod, 0).unwrap();
    t.settle().await;
    assert_eq!(value(t.scrape(SD)).await, json!([]));
    status(push("x 1".into()), 401).await;
    let output = success(t.scrape(PUSHED)).await.text().await.unwrap();
    assert!(
        output.contains(&id) && output.contains("quark_owner=\"ada\"") && !output.contains("grace"),
        "{output}"
    );
    assert_eq!(success(t.scrape(PUSHED)).await.text().await.unwrap(), "");
}

#[tokio::test]
async fn definitions_and_manifests() {
    let t =
        Test::new(|c| c.metrics.prometheus_url = Some("http://localhost:1".parse().unwrap())).await;
    let a = t.api.setup(&t.setup).await;
    let u = a.member("grace").await;
    let one = "/api/v1/dashboards/progress";
    for (m, path) in [
        (Method::GET, LIST),
        (Method::POST, LIST),
        (Method::GET, one),
        (Method::PUT, one),
        (Method::DELETE, one),
    ] {
        status(t.api.request(m, path).json(&dashboard()), 401).await;
    }
    status(u.post(LIST).json(&dashboard()), 422).await;
    let manifest = json!({"pipeline":"exp","jobs":[job()],"dashboards":[dashboard()]});
    status(u.post("/api/v1/apply?dry_run=true").json(&manifest), 200).await;
    status(u.get(one), 404).await;
    let created = value(u.post("/api/v1/apply").json(&manifest)).await;
    let j = created["jobs"][0]["id"].as_str().unwrap();
    let stored = value(u.get(one)).await;
    assert_eq!(stored["spec"]["target"]["job"], j);
    assert_eq!(value(u.get(&format!("{LIST}/{j}"))).await["builtin"], true);
    assert_eq!(
        value(u.get("/api/v1/pipelines/exp")).await["dashboards"][0]["id"],
        stored["id"]
    );
    // The stage is run again. The pipeline's dashboard was made for the stage, so it follows to
    // the job that holds it now; the job's own built-in dashboard stays the job's.
    status(u.post(&format!("/api/v1/jobs/{j}/cancel")), 200).await;
    let again = value(u.post(&format!("/api/v1/jobs/{j}/retry"))).await;
    let j2 = again["id"].as_str().unwrap();
    assert_ne!(j2, j);
    assert_eq!(value(u.get(one)).await["spec"]["target"]["job"], j2);
    assert_eq!(
        value(u.get(&format!("{LIST}/{j}"))).await["spec"]["target"]["job"],
        j
    );
    status(u.get(&format!("{LIST}/pipeline:exp")), 200).await;
    status(u.get(&format!("{LIST}/platform")), 404).await;
    status(a.get(&format!("{LIST}/platform")), 200).await;
    status(a.get(&format!("{LIST}/{j}")), 404).await;
    status(u.request(Method::DELETE, &format!("{LIST}/my-work")), 403).await;
    status(u.post(LIST).json(&dashboard()), 409).await;
    let mut edited = dashboard();
    edited["title"] = json!("Changed");
    assert_eq!(
        value(u.request(Method::PUT, one).json(&edited)).await["spec"]["title"],
        "Changed"
    );
    edited["name"] = json!("standalone");
    let submit = || {
        u.post(LIST)
            .header("Idempotency-Key", "create")
            .json(&edited)
    };
    let (a1, a2) = tokio::join!(value(submit()), value(submit()));
    assert_eq!(a1, a2);
    let saved = a1;
    let path = format!("{LIST}/{}", saved["id"].as_str().unwrap());
    status(a.request(Method::DELETE, &path), 404).await;
    status(u.request(Method::DELETE, "/api/v1/pipelines/exp"), 204).await;
    status(u.get(one), 404).await;
    status(u.request(Method::DELETE, &path), 204).await;
    status(u.get(&path), 404).await;
    status(u.post(QUERY).json(&json!({"query":"bad("})), 400).await;
    status(u.post(QUERY).json(&json!({"query":"up"})), 503).await;
    success(
        a.request(Method::PATCH, "/api/v1/users/grace")
            .json(&json!({"overrides":{"manage_dashboards":false}})),
    )
    .await;
    status(u.post(LIST).json(&dashboard()), 403).await;
    status(u.post("/api/v1/apply").json(&manifest), 403).await;
}

/// The data source addresses the stand-in Grafana was given, oldest first.
type Sources = Arc<std::sync::Mutex<Vec<String>>>;

async fn fixture(sources: Sources, req: axum::extract::Request) -> axum::Json<Value> {
    let h = req.headers();
    let name = h.get("x-webauth-user").and_then(|v| v.to_str().ok());
    let v = match req.uri().path() {
        "/grafana/api/health" => json!({"database":"ok"}),
        "/grafana/api/datasources/uid/quark-prometheus" if req.method() == Method::PUT => {
            let body = axum::body::to_bytes(req.into_body(), 1048576)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let url = body["url"].as_str().unwrap().to_owned();
            sources.lock().unwrap().push(url);
            json!({})
        }
        "/grafana/api/search" => json!([]),
        "/grafana/api/user" => json!({"login":name,"id":2}),
        "/grafana/check" => {
            json!({"name":name,"role":h["x-webauth-role"].to_str().unwrap(),"leaked":h.contains_key("cookie")||h.contains_key("x-grafana-user")||h.contains_key("x-quark-datasource")})
        }
        "/api/v1/query" => {
            let body = axum::body::to_bytes(req.into_body(), 1048576)
                .await
                .unwrap();
            let params: std::collections::HashMap<_, _> =
                url::form_urlencoded::parse(&body).into_owned().collect();
            json!({"status":"success","data":{"resultType":"vector","result":[{"metric":{"expr":params["query"]},"value":[1,"5"]}]}})
        }
        _ => json!({}),
    };
    axum::Json(v)
}
#[tokio::test]
async fn both_proxy_boundaries() {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let sources = Sources::default();
    let seen = sources.clone();
    let fixture = tokio::spawn(async move {
        let grafana = axum::Router::new().fallback(move |req| fixture(seen.clone(), req));
        axum::serve(socket, grafana).await.unwrap()
    });
    // A Grafana beside the server is told to come back over loopback, not the way workloads do.
    let loopback = "http://127.0.0.1:8080";
    let t = Test::new(|c| {
        c.metrics.prometheus_url = Some(url.parse().unwrap());
        c.metrics.grafana_url = Some(url.parse().unwrap());
        c.metrics.grafana_datasource_url = Some(loopback.parse().unwrap());
    })
    .await;
    let a = t.api.setup(&t.setup).await;
    let u = a.member("grace").await;
    let tasks: Vec<_> = t
        .state
        .modules
        .iter()
        .flat_map(|m| m.start(&t.state))
        .collect();
    for _ in 0..150 {
        if value(a.get("/api/v1/info")).await["features"]["grafana"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_ne!(
        t.state.config.api_internal_url.as_str(),
        format!("{loopback}/")
    );
    assert_eq!(
        sources.lock().unwrap().first().map(String::as_str),
        Some(format!("{loopback}/internal/prom").as_str())
    );
    let path = "/grafana/check";
    let token = value(
        a.post("/api/v1/tokens")
            .json(&json!({"name":"read","scopes":["read"]})),
    )
    .await;
    let token = token["secret"].as_str().unwrap();
    status(t.api.get(path).bearer_auth(token), 403).await;
    status(t.api.post(LIST).bearer_auth(token).json(&dashboard()), 403).await;
    // A read-only token of an admin cannot opt out of tenant confinement.
    let response = value(
        t.api
            .post(QUERY)
            .bearer_auth(token)
            .json(&json!({"query":"x"})),
    )
    .await;
    assert_eq!(
        response["series"][0]["labels"]["expr"],
        r#"x{quark_owner="ada"}"#
    );
    status(u.get(path).header("Origin", "https://example.com"), 403).await;
    // Grafana's own pages cannot add the CSRF header, so the proxy adds it for a page of
    // Quark's own: one at the configured address, or at the address the request itself asks
    // for, which is how the dashboard is opened behind a node port or a port forward.
    let pass = secrets::opaque();
    success(
        a.post("/api/v1/users")
            .json(&json!({"username":"linus","role":"member","password":pass})),
    )
    .await;
    let signed = success(
        t.api
            .post("/api/v1/auth/login")
            .json(&json!({"login":"linus","password":pass})),
    )
    .await;
    let cookies: Vec<_> = signed
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap())
        .collect();
    let cookies = cookies.join("; ");
    let panel = |origin: Option<&str>| {
        let mut r = t
            .api
            .post("/grafana/api/ds/query")
            .header(header::COOKIE, &cookies);
        if let Some(origin) = origin {
            r = r.header("Origin", origin);
        }
        r
    };
    let here = t.api.base.as_str();
    let (host, port) = here.rsplit_once(':').unwrap();
    let port: u16 = port.parse().unwrap();
    status(panel(Some(here)), 200).await;
    status(panel(Some("http://localhost:8080")), 200).await;
    for elsewhere in [
        "https://example.com".to_owned(),
        format!("{host}:{}", port.wrapping_add(1).max(1024)),
        here.replacen("http://", "https://", 1),
        format!("{here}/"),
        "null".to_owned(),
    ] {
        status(panel(Some(&elsewhere)), 403).await;
    }
    // Two origins are nobody's page, and no origin leaves the header for the sender to add.
    status(panel(Some(here)).header("Origin", here), 403).await;
    status(panel(None), 403).await;
    for upgrade in [false, true] {
        let mut req = u
            .get(path)
            .header("x-webauth-user", "ada")
            .header("X-WEBAUTH-USER", "admin")
            .header("X-WEBAUTH-ROLE", "Admin")
            .header("x-grafana-user", "ada")
            .header("x-quark-datasource", "bad");
        if upgrade {
            req = req
                .header("Connection", "upgrade, X-WEBAUTH-USER")
                .header("Upgrade", "websocket");
        }
        let resp = success(req).await;
        assert_eq!(resp.headers()["x-frame-options"], "SAMEORIGIN");
        assert_eq!(
            resp.json::<Value>().await.unwrap(),
            json!({"role":"Viewer","name":"grace","leaked":false})
        );
    }
    let callback = "/internal/prom/api/v1/query?query=x";
    status(a.get(callback).header("x-grafana-user", "ada"), 401).await;
    let key = hex::encode(t.state.keys.subkey("grafana datasource"));
    let request = |path: &str| t.api.get(path).header("x-quark-datasource", &key);
    status(request(callback), 403).await;
    status(
        request(callback)
            .header("x-grafana-user", "ada")
            .header("x-grafana-user", "grace"),
        403,
    )
    .await;
    status(
        request("/internal/prom/api/v1/query?query=x&query=y").header("x-grafana-user", "grace"),
        400,
    )
    .await;
    status(
        request("/internal/prom/api/v1/targets").header("x-grafana-user", "ada"),
        403,
    )
    .await;
    for name in ["ada", "grace"] {
        let resp = value(request(callback).header("x-grafana-user", name)).await;
        assert_eq!(
            resp["data"]["result"][0]["metric"]["expr"],
            if name == "ada" {
                "x"
            } else {
                "x{quark_owner=\"grace\"}"
            }
        );
    }
    let resp = value(
        u.post(QUERY)
            .json(&json!({"query":"count by(pod) (x or y{quark_owner=~\".*\"})"})),
    )
    .await;
    assert_eq!(
        resp["series"][0]["labels"]["expr"]
            .as_str()
            .unwrap()
            .matches("quark_owner=\"grace\"")
            .count(),
        2
    );
    t.state.begin_shutdown();
    for task in tasks {
        task.await.unwrap();
    }
    fixture.abort();
}
