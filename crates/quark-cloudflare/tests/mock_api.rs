//! The client and reconciler against an in-process mock of Cloudflare's API.
//!
//! The mock checks every request the way the real API would refuse it (path, method, token,
//! body shape) and answers in the shapes the API reference documents, including the envelope,
//! `result_info` paging, error bodies and `Retry-After`. Faults can be queued to fail a chosen
//! request once, which is how rate limits and partial failures are tested.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use quark_cloudflare::*;
use serde_json::{Value, json};

const TOKEN: &str = "cf-test-token-7f3a9c";
const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";
const ZONE_ID: &str = "fedcba9876543210fedcba9876543210";
const TUNNEL: &str = "c1744f8b-faa1-48a4-9e5c-02ac921467fa";

#[derive(Clone, Debug)]
struct Recorded {
    method: Method,
    path: String,
    query: HashMap<String, String>,
    body: Option<Value>,
}

#[derive(Clone, Debug)]
struct Fault {
    method: Method,
    path_contains: String,
    status: u16,
    body: Value,
    retry_after: Option<String>,
}

#[derive(Default)]
struct MockState {
    requests: Vec<Recorded>,
    tunnels: Vec<Value>,
    configs: HashMap<String, (u64, Value)>,
    connections: HashMap<String, Vec<Value>>,
    records: Vec<Value>,
    next_id: u64,
    faults: VecDeque<Fault>,
    /// Pages are never bigger than this, whatever `per_page` asks, to exercise paging.
    max_per_page: usize,
    /// Paths containing any of these answer 403 as a token without that permission would.
    forbidden: Vec<String>,
    /// Bad requests the mock refused: the client must never cause one.
    refused: Vec<String>,
}

#[derive(Clone)]
struct Mock {
    state: Arc<Mutex<MockState>>,
    addr: SocketAddr,
}

fn envelope(result: Value) -> Value {
    json!({"success": true, "errors": [], "messages": [], "result": result})
}

fn error_body(code: u32, message: &str) -> Value {
    json!({"success": false, "errors": [{"code": code, "message": message}], "messages": [], "result": null})
}

fn reply(status: u16, body: Value) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn page(items: Vec<Value>, q: &HashMap<String, String>, max: usize, total_pages: bool) -> Value {
    let per_page: usize = q
        .get("per_page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(100)
        .min(max);
    let page: usize = q.get("page").and_then(|v| v.parse().ok()).unwrap_or(1);
    let total = items.len();
    let slice: Vec<Value> = items
        .into_iter()
        .skip((page - 1) * per_page)
        .take(per_page)
        .collect();
    let mut info =
        json!({"page": page, "per_page": per_page, "count": slice.len(), "total_count": total});
    if total_pages {
        info["total_pages"] = json!(total.div_ceil(per_page).max(1));
    }
    json!({"success": true, "errors": [], "messages": [], "result": slice, "result_info": info})
}

async fn handle(
    State(mock): State<Arc<Mutex<MockState>>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().trim_start_matches("/client/v4").to_string();
    let query: HashMap<String, String> = uri
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    let json_body: Option<Value> = if body.is_empty() {
        None
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => Some(v),
            Err(_) => return reply(400, error_body(6007, "Malformed JSON in request body")),
        }
    };
    let mut s = mock.lock().unwrap();
    s.requests.push(Recorded {
        method: method.clone(),
        path: path.clone(),
        query: query.clone(),
        body: json_body.clone(),
    });

    // The token, exactly as the real API reads it.
    match headers.get("authorization").and_then(|v| v.to_str().ok()) {
        Some(v) if v == format!("Bearer {TOKEN}") => {}
        Some(v) if v.starts_with("Bearer ") => {
            return reply(401, error_body(1000, "Invalid API Token"));
        }
        _ => return reply(400, error_body(6003, "Invalid request headers")),
    }
    if json_body.is_some()
        && headers.get("content-type").and_then(|v| v.to_str().ok()) != Some("application/json")
    {
        s.refused
            .push(format!("{method} {path}: body without JSON content type"));
        return reply(400, error_body(6003, "Invalid request headers"));
    }

    if let Some(i) = s
        .faults
        .iter()
        .position(|f| f.method == method && path.contains(&f.path_contains))
    {
        let f = s.faults.remove(i).unwrap();
        let mut resp = reply(f.status, f.body);
        if let Some(ra) = f.retry_after {
            resp.headers_mut()
                .insert("retry-after", ra.parse().unwrap());
        }
        return resp;
    }
    if s.forbidden.iter().any(|p| path.ends_with(p.as_str())) {
        return reply(403, error_body(10000, "Authentication error"));
    }

    let max = s.max_per_page;
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (method.clone(), segs.as_slice()) {
        (Method::GET, ["user", "tokens", "verify"]) => reply(
            200,
            envelope(json!({"id": "ed17574386854bf78a67040be0a770b0", "status": "active"})),
        ),
        (Method::GET, ["zones"]) => {
            if query.get("account.id").map(String::as_str) != Some(ACCOUNT) {
                return reply(200, page(vec![], &query, 50, true));
            }
            let zones: Vec<Value> = ["example.com", "example.net"]
                .iter()
                .filter(|n| query.get("name").is_none_or(|q| q == *n))
                .map(|n| json!({"id": if *n == "example.com" { ZONE_ID } else { "other" }, "name": n, "status": "active", "account": {"id": ACCOUNT, "name": "Ada's account"}}))
                .collect();
            reply(200, page(zones, &query, 50, true))
        }
        (Method::GET, ["accounts", acct, "cfd_tunnel"]) => {
            if *acct != ACCOUNT {
                return reply(
                    404,
                    error_body(
                        7003,
                        "Could not route to /accounts, perhaps your object identifier is invalid?",
                    ),
                );
            }
            let items: Vec<Value> = s
                .tunnels
                .iter()
                .filter(|t| query.get("name").is_none_or(|n| t["name"] == json!(n)))
                .filter(|t| {
                    query.get("is_deleted").map(String::as_str) != Some("false")
                        || t["deleted_at"].is_null()
                })
                .cloned()
                .collect();
            // The tunnel list documents total_count but not total_pages.
            reply(200, page(items, &query, max, false))
        }
        (Method::POST, ["accounts", _, "cfd_tunnel"]) => {
            let b = json_body.unwrap_or(Value::Null);
            let Some(name) = b["name"].as_str() else {
                s.refused.push("tunnel create without a name".into());
                return reply(400, error_body(1001, "name is required"));
            };
            if b["config_src"] != json!("cloudflare") {
                s.refused.push("tunnel create not remotely managed".into());
            }
            if s.tunnels
                .iter()
                .any(|t| t["name"] == json!(name) && t["deleted_at"].is_null())
            {
                return reply(
                    409,
                    error_body(1013, "You already have a tunnel with this name."),
                );
            }
            s.next_id += 1;
            let t = json!({"id": format!("00000000-0000-4000-8000-{:012}", s.next_id), "name": name, "status": "inactive", "config_src": "cloudflare", "created_at": "2026-12-20T10:00:00Z", "deleted_at": null, "account_tag": ACCOUNT, "tun_type": "cfd_tunnel"});
            s.tunnels.push(t.clone());
            reply(200, envelope(t))
        }
        (Method::GET, ["accounts", _, "cfd_tunnel", id]) => {
            match s
                .tunnels
                .iter()
                .find(|t| t["id"] == json!(id) && t["deleted_at"].is_null())
            {
                Some(t) => reply(200, envelope(t.clone())),
                None => reply(404, error_body(1003, "Tunnel not found")),
            }
        }
        (Method::DELETE, ["accounts", _, "cfd_tunnel", id]) => {
            if s.connections.get(*id).is_some_and(|c| !c.is_empty()) {
                return reply(
                    400,
                    error_body(1022, "Cannot delete a tunnel with active connections"),
                );
            }
            let id = id.to_string();
            match s
                .tunnels
                .iter_mut()
                .find(|t| t["id"] == json!(id) && t["deleted_at"].is_null())
            {
                Some(t) => {
                    t["deleted_at"] = json!("2026-12-20T11:00:00Z");
                    let t = t.clone();
                    reply(200, envelope(t))
                }
                None => reply(404, error_body(1003, "Tunnel not found")),
            }
        }
        (Method::GET, ["accounts", _, "cfd_tunnel", id, "token"]) => {
            reply(200, envelope(json!(format!("eyJhIjoi{id}"))))
        }
        (Method::GET, ["accounts", _, "cfd_tunnel", id, "configurations"]) => {
            let (version, config) = s.configs.get(*id).cloned().unwrap_or((0, Value::Null));
            reply(
                200,
                envelope(
                    json!({"account_id": ACCOUNT, "tunnel_id": id, "version": version, "config": config, "source": "cloudflare", "created_at": "2026-12-20T10:00:00Z"}),
                ),
            )
        }
        (Method::PUT, ["accounts", _, "cfd_tunnel", id, "configurations"]) => {
            let b = json_body.unwrap_or(Value::Null);
            let ingress = b["config"]["ingress"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let n = ingress.len();
            let ok = n > 0
                && ingress.iter().all(|r| r["service"].is_string())
                && ingress[..n - 1].iter().all(|r| r["hostname"].is_string())
                && ingress[n - 1].get("hostname").is_none();
            if !ok {
                s.refused.push(format!("bad ingress: {b}"));
                return reply(
                    400,
                    error_body(
                        1056,
                        "Bad ingress configuration: the last rule must match all URLs",
                    ),
                );
            }
            let version = s.configs.get(*id).map(|c| c.0).unwrap_or(0) + 1;
            s.configs
                .insert(id.to_string(), (version, b["config"].clone()));
            reply(
                200,
                envelope(
                    json!({"account_id": ACCOUNT, "tunnel_id": id, "version": version, "config": b["config"], "source": "cloudflare"}),
                ),
            )
        }
        (Method::GET, ["accounts", _, "cfd_tunnel", id, "connections"]) => {
            let conns = s.connections.get(*id).cloned().unwrap_or_default();
            reply(200, envelope(json!(conns)))
        }
        (Method::DELETE, ["accounts", _, "cfd_tunnel", id, "connections"]) => {
            s.connections.remove(*id);
            reply(200, envelope(Value::Null))
        }
        (Method::GET, ["zones", zone, "dns_records"]) => {
            if *zone != ZONE_ID {
                return reply(404, error_body(7003, "Could not route to /zones"));
            }
            let items: Vec<Value> = s
                .records
                .iter()
                .filter(|r| {
                    query
                        .get("name.exact")
                        .is_none_or(|n| r["name"].as_str().unwrap().eq_ignore_ascii_case(n))
                })
                .filter(|r| {
                    query
                        .get("comment.exact")
                        .is_none_or(|c| r["comment"] == json!(c))
                })
                .cloned()
                .collect();
            reply(200, page(items, &query, max, true))
        }
        (Method::POST, ["zones", _, "dns_records"]) => {
            let b = json_body.unwrap_or(Value::Null);
            let name = b["name"].as_str().unwrap_or("").to_string();
            let fine = b["type"] == json!("CNAME")
                && b["proxied"] == json!(true)
                && b["ttl"] == json!(1)
                && b["content"]
                    .as_str()
                    .is_some_and(|c| c.ends_with(".cfargotunnel.com"))
                && b["comment"].as_str().is_some_and(|c| c.len() <= 100)
                && (name == "example.com" || name.ends_with(".example.com"));
            if !fine {
                s.refused.push(format!("bad record: {b}"));
                return reply(400, error_body(9000, "DNS name is invalid."));
            }
            if s.records.iter().any(|r| r["name"] == json!(name)) {
                return reply(
                    400,
                    error_body(
                        81053,
                        "An A, AAAA, or CNAME record with that host already exists.",
                    ),
                );
            }
            s.next_id += 1;
            let mut r = b.clone();
            r["id"] = json!(format!("rec{:029}", s.next_id));
            s.records.push(r.clone());
            reply(200, envelope(r))
        }
        (Method::DELETE, ["zones", _, "dns_records", id]) => {
            let before = s.records.len();
            s.records.retain(|r| r["id"] != json!(id));
            if s.records.len() == before {
                reply(404, error_body(81044, "Record does not exist."))
            } else {
                reply(200, envelope(json!({"id": id})))
            }
        }
        _ => reply(404, error_body(7003, "No route for the URI")),
    }
}

impl Mock {
    async fn start() -> Mock {
        // The server installs ring at startup; tests do the same. The mock speaks plain HTTP,
        // so the provider's algorithm list does not matter here.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let state = Arc::new(Mutex::new(MockState {
            max_per_page: 1000,
            ..MockState::default()
        }));
        let app = Router::new().fallback(handle).with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mock = Mock { state, addr };
        mock.with(|s| {
            s.tunnels.push(json!({"id": TUNNEL, "name": "quark-main", "status": "healthy", "config_src": "cloudflare", "created_at": "2026-12-01T00:00:00Z", "deleted_at": null}));
        });
        mock
    }

    fn client(&self) -> Client {
        self.client_with(TOKEN)
    }

    fn client_with(&self, token: &str) -> Client {
        Client::new(ApiToken::new(token))
            .unwrap()
            .with_base_url(&format!("http://{}/client/v4", self.addr))
            .unwrap()
            .with_retry(RetryPolicy {
                max_attempts: 3,
                base_delay: Duration::from_millis(5),
                max_delay: Duration::from_millis(20),
                max_retry_after: Duration::from_secs(5),
            })
    }

    fn with<T>(&self, f: impl FnOnce(&mut MockState) -> T) -> T {
        f(&mut self.state.lock().unwrap())
    }

    fn take_requests(&self) -> Vec<Recorded> {
        self.with(|s| std::mem::take(&mut s.requests))
    }

    fn fault(
        &self,
        method: Method,
        path_contains: &str,
        status: u16,
        body: Value,
        retry_after: Option<&str>,
    ) {
        self.with(|s| {
            s.faults.push_back(Fault {
                method,
                path_contains: path_contains.into(),
                status,
                body,
                retry_after: retry_after.map(str::to_string),
            })
        });
    }

    fn record_names(&self) -> BTreeSet<String> {
        self.with(|s| {
            s.records
                .iter()
                .map(|r| r["name"].as_str().unwrap().to_string())
                .collect()
        })
    }

    fn ingress_hosts(&self) -> Vec<String> {
        self.with(|s| {
            s.configs[TUNNEL].1["ingress"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["hostname"].as_str().unwrap_or("*catch-all*").to_string())
                .collect()
        })
    }

    fn assert_nothing_refused(&self) {
        let refused = self.with(|s| s.refused.clone());
        assert!(refused.is_empty(), "the mock refused requests: {refused:?}");
    }
}

fn hosts(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn publication<'a>(hostnames: &'a BTreeSet<String>) -> Publication<'a> {
    Publication {
        account_id: ACCOUNT,
        zone: "example.com",
        domain: "example.com",
        tunnel_id: TUNNEL,
        target: "http://quark.quark.svc.cluster.local:8082",
        hostnames,
    }
}

fn writes(reqs: &[Recorded]) -> Vec<String> {
    reqs.iter()
        .filter(|r| r.method != Method::GET)
        .map(|r| format!("{} {}", r.method, r.path))
        .collect()
}

#[tokio::test]
async fn first_reconcile_publishes_the_wildcard_and_explicit_names() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&[
        "demo-ada.example.com",
        "a.b.example.com",
        "shop.elsewhere.org",
    ]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();

    assert_eq!(
        mock.record_names(),
        hosts(&["*.example.com", "a.b.example.com"]),
        "one wildcard and one explicit record; the name under the wildcard needs none"
    );
    assert_eq!(
        mock.ingress_hosts(),
        ["a.b.example.com", "*.example.com", "*catch-all*"]
    );
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "*.example.com".into()
    }));
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "a.b.example.com".into()
    }));
    assert!(matches!(
        report.changes.last(),
        Some(Change::UpdatedIngress { .. })
    ));
    // The name outside the zone is refused plainly; the deep one is warned about.
    assert_eq!(report.failures.len(), 1);
    assert!(matches!(
        report.failures[0].error,
        FailureKind::OutsideZone { .. }
    ));
    assert!(
        report.failures[0]
            .to_string()
            .contains("shop.elsewhere.org")
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.hostname.as_deref() == Some("a.b.example.com"))
    );

    let reqs = mock.take_requests();
    let create = reqs
        .iter()
        .find(|r| r.method == Method::POST && r.path.ends_with("/dns_records"))
        .unwrap();
    assert_eq!(create.path, format!("/zones/{ZONE_ID}/dns_records"));
    let body = create.body.as_ref().unwrap();
    assert_eq!(body["type"], "CNAME");
    assert_eq!(body["content"], format!("{TUNNEL}.cfargotunnel.com"));
    assert_eq!(body["proxied"], true);
    assert_eq!(body["comment"], record_comment(TUNNEL));
    let put = reqs.iter().find(|r| r.method == Method::PUT).unwrap();
    assert_eq!(
        put.path,
        format!("/accounts/{ACCOUNT}/cfd_tunnel/{TUNNEL}/configurations")
    );
    assert_eq!(
        put.body.as_ref().unwrap()["config"]["ingress"][2],
        json!({"service": "http_status:404"})
    );
    let zone_lookup = reqs.iter().find(|r| r.path == "/zones").unwrap();
    assert_eq!(zone_lookup.query["name"], "example.com");
    assert_eq!(zone_lookup.query["account.id"], ACCOUNT);
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn reconciling_again_changes_nothing_and_new_names_under_the_wildcard_need_no_write() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["demo-ada.example.com", "example.com"]);
    reconcile(&client, &publication(&names)).await.unwrap();
    mock.take_requests();

    let again = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(again.changes.is_empty(), "{:?}", again.changes);
    assert!(again.is_complete());
    assert!(writes(&mock.take_requests()).is_empty());

    let more = hosts(&[
        "demo-ada.example.com",
        "example.com",
        "notebook-grace.example.com",
        "board-linus.example.com",
    ]);
    let report = reconcile(&client, &publication(&more)).await.unwrap();
    assert!(report.changes.is_empty());
    assert!(writes(&mock.take_requests()).is_empty());
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn names_that_are_no_longer_published_are_removed() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["example.com", "a.b.example.com"]);
    reconcile(&client, &publication(&names)).await.unwrap();
    assert_eq!(
        mock.record_names(),
        hosts(&["*.example.com", "a.b.example.com", "example.com"])
    );

    let fewer = hosts(&["example.com"]);
    let report = reconcile(&client, &publication(&fewer)).await.unwrap();
    assert_eq!(
        mock.record_names(),
        hosts(&["*.example.com", "example.com"])
    );
    assert!(report.changes.contains(&Change::DeletedRecord {
        name: "a.b.example.com".into()
    }));
    assert!(report.changes.contains(&Change::UpdatedIngress {
        added: vec![],
        removed: vec!["a.b.example.com".into()]
    }));
    assert_eq!(
        mock.ingress_hosts(),
        ["example.com", "*.example.com", "*catch-all*"]
    );
}

#[tokio::test]
async fn records_quark_did_not_create_are_never_touched() {
    let mock = Mock::start().await;
    mock.with(|s| {
        s.records.push(json!({"id": "apex-a", "name": "example.com", "type": "A", "content": "192.0.2.10", "proxied": true, "ttl": 1}));
        s.records.push(json!({"id": "other-quark", "name": "old.example.com", "type": "CNAME", "content": "deadbeef.cfargotunnel.com", "proxied": true, "ttl": 1, "comment": record_comment("deadbeef")}));
        s.records.push(json!({"id": "hand", "name": "mail.example.com", "type": "CNAME", "content": "mx.example.net", "proxied": false, "ttl": 300, "comment": "Managed by Quark? no, by hand"}));
    });
    let client = mock.client();
    let names = hosts(&["example.com", "old.example.com.", "MAIL.example.com"]);
    // Every one of these is under the wildcard or the apex, so only the apex needs a record.
    let report = reconcile(&client, &publication(&names)).await.unwrap();

    let names_now = mock.record_names();
    assert!(
        names_now.contains("example.com")
            && names_now.contains("old.example.com")
            && names_now.contains("mail.example.com")
    );
    let apex = mock.with(|s| {
        s.records
            .iter()
            .filter(|r| r["name"] == "example.com")
            .count()
    });
    assert_eq!(
        apex, 1,
        "the A record stays and no CNAME is added next to it"
    );
    assert_eq!(report.failures.len(), 1);
    match &report.failures[0].error {
        FailureKind::Occupied { message } => {
            assert!(
                message.contains("example.com already has a DNS record (A)"),
                "{message}"
            )
        }
        other => panic!("expected an occupied name, got {other:?}"),
    }
    // The ingress still went ahead for everything else.
    assert_eq!(
        mock.ingress_hosts(),
        ["example.com", "*.example.com", "*catch-all*"]
    );
}

#[tokio::test]
async fn stale_records_are_found_across_pages() {
    let mock = Mock::start().await;
    mock.with(|s| {
        s.max_per_page = 2;
        for i in 0..5 {
            s.records.push(json!({"id": format!("stale{i}"), "name": format!("x{i}.y.example.com"), "type": "CNAME", "content": format!("{TUNNEL}.cfargotunnel.com"), "proxied": true, "ttl": 1, "comment": record_comment(TUNNEL)}));
        }
        // The tunnel list pages too, documenting only total_count.
        for i in 0..3 {
            s.tunnels.push(json!({"id": format!("t{i}"), "name": format!("other-{i}"), "status": "down", "deleted_at": null}));
        }
    });
    let client = mock.client();
    let names = hosts(&[]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert_eq!(mock.record_names(), hosts(&["*.example.com"]));
    let deleted = report
        .changes
        .iter()
        .filter(|c| matches!(c, Change::DeletedRecord { .. }))
        .count();
    assert_eq!(deleted, 5);
    let listing_pages = mock
        .take_requests()
        .iter()
        .filter(|r| r.method == Method::GET && r.query.contains_key("comment.exact"))
        .count();
    assert_eq!(listing_pages, 3, "five records two to a page");

    let all = client.list_tunnels(ACCOUNT, None).await.unwrap();
    assert_eq!(all.len(), 4);
}

#[tokio::test]
async fn rate_limits_are_waited_out_when_short_and_reported_when_long() {
    let mock = Mock::start().await;
    let client = mock.client();
    mock.fault(
        Method::GET,
        "/zones",
        429,
        error_body(10013, "Rate limited"),
        Some("1"),
    );
    let started = Instant::now();
    let zone = client.find_zone(ACCOUNT, "Example.com.").await.unwrap();
    assert_eq!(zone.id, ZONE_ID);
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "Retry-After was honoured"
    );
    assert_eq!(mock.take_requests().len(), 2);

    mock.fault(
        Method::GET,
        "/zones",
        429,
        error_body(10013, "Rate limited"),
        Some("120"),
    );
    let err = client.find_zone(ACCOUNT, "example.com").await.unwrap_err();
    assert_eq!(
        err,
        CloudflareError::RateLimited {
            retry_after: Some(Duration::from_secs(120))
        }
    );
    assert_eq!(
        mock.take_requests().len(),
        1,
        "a long wait is the caller's to schedule"
    );

    // A rate-limited create was turned away, so it is safe to send again.
    mock.fault(
        Method::POST,
        "/cfd_tunnel",
        429,
        error_body(10013, "Rate limited"),
        Some("0"),
    );
    let (t, created) = client.ensure_tunnel(ACCOUNT, "quark-second").await.unwrap();
    assert!(created);
    assert_eq!(t.name, "quark-second");
}

#[tokio::test]
async fn server_errors_are_retried_for_reads_but_not_for_creates() {
    let mock = Mock::start().await;
    let client = mock.client();
    mock.fault(
        Method::GET,
        "/configurations",
        503,
        error_body(10001, "Service unavailable"),
        None,
    );
    mock.fault(
        Method::GET,
        "/configurations",
        502,
        json!("<html>bad gateway</html>"),
        None,
    );
    let cfg = client.tunnel_configuration(ACCOUNT, TUNNEL).await.unwrap();
    assert!(cfg.config.is_none());
    assert_eq!(mock.take_requests().len(), 3);

    mock.fault(
        Method::POST,
        "/cfd_tunnel",
        500,
        error_body(1002, "Internal error"),
        None,
    );
    let err = client.create_tunnel(ACCOUNT, "once").await.unwrap_err();
    assert!(
        matches!(err, CloudflareError::Unavailable { .. }),
        "{err:?}"
    );
    assert_eq!(
        mock.take_requests().len(),
        1,
        "a create that may have landed is not repeated"
    );

    // Three failures in a row exhaust the retries.
    for _ in 0..3 {
        mock.fault(
            Method::GET,
            "/connections",
            500,
            error_body(1002, "Internal error"),
            None,
        );
    }
    let err = client
        .tunnel_connections(ACCOUNT, TUNNEL)
        .await
        .unwrap_err();
    assert!(err.is_transient());
}

#[tokio::test]
async fn a_failure_in_the_middle_is_reported_and_the_next_run_finishes() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["example.com", "a.b.example.com", "c.d.example.com"]);
    // Let the wildcard through, then fail the next create.
    mock.with(|s| {
        s.records.push(json!({"id": "pre", "name": "*.example.com", "type": "CNAME", "content": format!("{TUNNEL}.cfargotunnel.com"), "proxied": true, "ttl": 1, "comment": record_comment(TUNNEL)}));
    });
    mock.fault(
        Method::POST,
        "/dns_records",
        500,
        error_body(1002, "Internal error"),
        None,
    );
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(!report.is_complete());
    assert_eq!(report.failures.len(), 1);
    assert_eq!(
        report.failures[0].hostname.as_deref(),
        Some("a.b.example.com")
    );
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "c.d.example.com".into()
    }));
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "example.com".into()
    }));
    assert!(matches!(
        report.changes.last(),
        Some(Change::UpdatedIngress { .. })
    ));

    let second = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(second.is_complete(), "{:?}", second.failures);
    assert_eq!(
        second.changes,
        vec![Change::CreatedRecord {
            name: "a.b.example.com".into()
        }]
    );
    assert_eq!(
        mock.record_names(),
        hosts(&[
            "*.example.com",
            "example.com",
            "a.b.example.com",
            "c.d.example.com"
        ])
    );
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn a_missing_permission_stops_early_and_names_it() {
    let mock = Mock::start().await;
    let client = mock.client();
    mock.fault(
        Method::POST,
        "/dns_records",
        403,
        error_body(10000, "Authentication error"),
        None,
    );
    let names = hosts(&["a.b.example.com"]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert_eq!(report.failures.len(), 1);
    match &report.failures[0].error {
        FailureKind::Api(CloudflareError::Forbidden { permission, .. }) => {
            assert_eq!(*permission, Some(Permission::DnsEdit))
        }
        other => panic!("expected forbidden, got {other:?}"),
    }
    assert!(report.failures[0].to_string().contains("Zone · DNS · Edit"));
    let w = writes(&mock.take_requests());
    assert_eq!(w.len(), 1, "nothing after the refusal: {w:?}");
}

#[tokio::test]
async fn a_wrong_token_is_unauthorized_and_never_shown() {
    let mock = Mock::start().await;
    let secret = "cf-wrong-secret-value-1234";
    let client = mock.client_with(secret);
    let names = hosts(&["demo-ada.example.com"]);
    let err = reconcile(&client, &publication(&names)).await.unwrap_err();
    assert!(
        matches!(err, CloudflareError::Unauthorized { .. }),
        "{err:?}"
    );
    for text in [err.to_string(), format!("{err:?}"), format!("{client:?}")] {
        assert!(!text.contains(secret), "the token leaked into: {text}");
    }
    let check = check_access(&client, ACCOUNT, "example.com", None)
        .await
        .unwrap();
    assert!(!check.ok());
    assert!(
        check.summary().contains("does not accept the token"),
        "{}",
        check.summary()
    );
}

#[tokio::test]
async fn access_check_says_what_is_missing_in_cloudflares_words() {
    let mock = Mock::start().await;
    let client = mock.client();
    let ok = check_access(&client, ACCOUNT, "example.com", Some(TUNNEL))
        .await
        .unwrap();
    assert!(ok.ok(), "{:?}", ok.problems);
    assert_eq!(ok.zone.as_ref().unwrap().id, ZONE_ID);
    assert_eq!(ok.unconfirmed, vec![Permission::DnsEdit]);
    assert!(
        ok.summary()
            .contains("Zone · DNS · Edit will be confirmed by the first change")
    );

    mock.with(|s| s.forbidden = vec!["/dns_records".into(), "/token".into()]);
    let check = check_access(&client, ACCOUNT, "example.com", Some(TUNNEL))
        .await
        .unwrap();
    let missing: Vec<Option<Permission>> = check.problems.iter().map(|p| p.permission).collect();
    assert_eq!(
        missing,
        vec![Some(Permission::DnsEdit), Some(Permission::TunnelEdit)]
    );
    let summary = check.summary();
    assert!(
        summary.contains("missing Zone · DNS · Edit for the zone example.com"),
        "{summary}"
    );
    assert!(
        summary.contains("Account · Cloudflare Tunnel · Edit"),
        "{summary}"
    );

    mock.with(|s| s.forbidden.clear());
    let wrong_zone = check_access(&client, ACCOUNT, "example.org", None)
        .await
        .unwrap();
    assert!(
        wrong_zone
            .summary()
            .contains("could not find the zone example.org")
    );
    let wrong_account = check_access(
        &client,
        "ffffffffffffffffffffffffffffffff",
        "example.com",
        None,
    )
    .await
    .unwrap();
    assert!(
        wrong_account.summary().contains("no account"),
        "{}",
        wrong_account.summary()
    );
}

#[tokio::test]
async fn tunnels_are_created_once_and_deleted_cleanly() {
    let mock = Mock::start().await;
    let client = mock.client();
    let (t, created) = client.ensure_tunnel(ACCOUNT, "quark-ada").await.unwrap();
    assert!(created);
    assert_eq!(t.status, TunnelStatus::Inactive);
    let (again, created) = client.ensure_tunnel(ACCOUNT, "quark-ada").await.unwrap();
    assert!(!created);
    assert_eq!(again.id, t.id);
    let post = mock
        .take_requests()
        .into_iter()
        .find(|r| r.method == Method::POST)
        .unwrap();
    assert_eq!(
        post.body.unwrap(),
        json!({"name": "quark-ada", "config_src": "cloudflare"})
    );

    let token = client.tunnel_token(ACCOUNT, &t.id).await.unwrap();
    assert!(token.expose().starts_with("eyJ"));
    assert!(!format!("{token:?}").contains("eyJ"));

    mock.with(|s| {
        s.connections.insert(
            t.id.clone(),
            vec![json!({"id": "1bedc50d-42b3-473c-b108-ff3d10c0d925", "arch": "linux_amd64", "version": "2026.11.1", "run_at": "2026-12-20T10:00:00Z", "conns": [{"colo_name": "ams01", "id": "c1", "opened_at": "2026-12-20T10:00:01Z", "origin_ip": "198.51.100.4"}]})],
        )
    });
    let conns = client.tunnel_connections(ACCOUNT, &t.id).await.unwrap();
    assert_eq!(conns[0].conns[0].colo_name.as_deref(), Some("ams01"));
    client.delete_tunnel(ACCOUNT, &t.id).await.unwrap();
    assert!(
        client
            .find_tunnel(ACCOUNT, "quark-ada")
            .await
            .unwrap()
            .is_none()
    );
    // Deleting it again is not an error.
    client.delete_tunnel(ACCOUNT, &t.id).await.unwrap();
}

#[tokio::test]
async fn ingress_settings_made_by_hand_survive() {
    let mock = Mock::start().await;
    mock.with(|s| {
        s.configs.insert(
            TUNNEL.into(),
            (3, json!({"ingress": [
                {"hostname": "*.example.com", "service": "http://quark.quark.svc.cluster.local:8082", "originRequest": {"connectTimeout": 10}},
                {"hostname": "legacy.example.com", "service": "http://old:80"},
                {"service": "http_status:404"}
            ], "warp-routing": {"enabled": false}})),
        )
    });
    let client = mock.client();
    let names = hosts(&[]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(report.changes.contains(&Change::UpdatedIngress {
        added: vec![],
        removed: vec!["legacy.example.com".into()]
    }));
    let cfg = mock.with(|s| s.configs[TUNNEL].1.clone());
    assert_eq!(cfg["ingress"][0]["originRequest"]["connectTimeout"], 10);
    assert_eq!(cfg["warp-routing"]["enabled"], false);
}

#[tokio::test]
async fn deeper_domains_are_warned_about_and_foreign_domains_refused() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["demo-ada.apps.example.com"]);
    let mut p = publication(&names);
    p.domain = "apps.example.com";
    let report = reconcile(&client, &p).await.unwrap();
    assert!(report.warnings[0].message.contains("universal certificate"));
    assert_eq!(mock.record_names(), hosts(&["*.apps.example.com"]));

    p.domain = "example.org";
    let err = reconcile(&client, &p).await.unwrap_err();
    assert!(matches!(err, CloudflareError::Invalid { .. }));
    assert!(err.to_string().contains("not in the zone example.com"));
}

#[tokio::test]
async fn teardown_removes_records_then_the_tunnel() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["example.com", "demo-ada.example.com"]);
    reconcile(&client, &publication(&names)).await.unwrap();
    mock.with(|s| {
        s.records.push(json!({"id": "keep", "name": "www.example.com", "type": "A", "content": "192.0.2.1", "proxied": true, "ttl": 1}))
    });
    let report = teardown(&client, ACCOUNT, "example.com", TUNNEL)
        .await
        .unwrap();
    assert!(report.is_complete());
    assert_eq!(mock.record_names(), hosts(&["www.example.com"]));
    assert!(
        report
            .changes
            .contains(&Change::DeletedTunnel { id: TUNNEL.into() })
    );
    assert!(client.get_tunnel(ACCOUNT, TUNNEL).await.is_err());
}
