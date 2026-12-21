//! An in-process mock of the parts of Cloudflare's API this crate calls, for tests here and in
//! the server. Enabled by the `mock` feature; never part of a release build.
//!
//! The mock checks every request the way the real API would refuse it (path, method, token,
//! body shape) and answers in the shapes the API reference documents, including the envelope,
//! `result_info` paging, error bodies and `Retry-After`. Faults can be queued to fail a chosen
//! request once, which is how rate limits and partial failures are tested. Responses carry the
//! fields the real API adds that Quark does not use (a created tunnel's `token` and
//! `credentials_file`, a configuration's `warp-routing`), so the client is tested against them.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::{ApiToken, Client, RetryPolicy};
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// The only API token the mock accepts.
pub const TOKEN: &str = "cf-test-token-7f3a9c";
/// The account the mock knows.
pub const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";
/// The id of `example.com`, the zone the mock knows.
pub const ZONE_ID: &str = "fedcba9876543210fedcba9876543210";
/// The tunnel `quark-main`, which exists before anything runs.
pub const TUNNEL: &str = "c1744f8b-faa1-48a4-9e5c-02ac921467fa";

#[derive(Clone, Debug)]
/// One request the mock received.
pub struct Recorded {
    pub method: Method,
    pub path: String,
    pub query: HashMap<String, String>,
    pub body: Option<Value>,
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
/// What the mock holds. Tests change it through [`Mock::with`].
pub struct MockState {
    pub requests: Vec<Recorded>,
    pub tunnels: Vec<Value>,
    pub configs: HashMap<String, (u64, Value)>,
    pub connections: HashMap<String, Vec<Value>>,
    pub records: Vec<Value>,
    pub next_id: u64,
    faults: VecDeque<Fault>,
    /// Pages are never bigger than this, whatever `per_page` asks, to exercise paging.
    pub max_per_page: usize,
    /// Paths containing any of these answer 403 as a token without that permission would.
    pub forbidden: Vec<String>,
    /// Bumped to rotate every tunnel's connector token.
    pub token_version: u32,
    /// Bad requests the mock refused: the client must never cause one.
    pub refused: Vec<String>,
}

#[derive(Clone)]
/// A running mock.
pub struct Mock {
    pub state: Arc<Mutex<MockState>>,
    pub addr: SocketAddr,
}

/// A success answer in the API's shape.
pub fn envelope(result: Value) -> Value {
    json!({"success": true, "errors": [], "messages": [], "result": result})
}

/// An error answer in the API's shape.
pub fn error_body(code: u32, message: &str) -> Value {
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
            // The real response also carries the connector's secrets; Quark must never keep or
            // log this body.
            let mut created = t;
            created["remote_config"] = json!(true);
            created["token"] = json!(format!("eyJhIjoi{}", created["id"].as_str().unwrap_or("")));
            created["credentials_file"] = json!({"AccountTag": ACCOUNT, "TunnelSecret": "c2VjcmV0", "TunnelID": created["id"].clone()});
            reply(200, envelope(created))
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
            let v = s.token_version;
            let token = if v == 0 {
                format!("eyJhIjoi{id}")
            } else {
                format!("eyJhIjoi{id}-{v}")
            };
            reply(200, envelope(json!(token)))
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
            // The real API adds `warp-routing` to the stored configuration.
            let mut config = b["config"].clone();
            if config.get("warp-routing").is_none() {
                config["warp-routing"] = json!({"enabled": false});
            }
            s.configs.insert(id.to_string(), (version, config.clone()));
            reply(
                200,
                envelope(
                    json!({"account_id": ACCOUNT, "tunnel_id": id, "version": version, "config": config, "source": "cloudflare"}),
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
    /// The address it listens on.
    pub fn base_url(&self) -> String {
        format!("http://{}/client/v4", self.addr)
    }

    /// Starts the mock on a free local port, with the tunnel `quark-main` already there.
    pub async fn start() -> Mock {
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

    /// A client with the accepted token, pointed at the mock, retrying quickly.
    pub fn client(&self) -> Client {
        self.client_with(TOKEN)
    }

    /// A client with `token`, pointed at the mock.
    pub fn client_with(&self, token: &str) -> Client {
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

    /// Reads or changes the mock's state.
    pub fn with<T>(&self, f: impl FnOnce(&mut MockState) -> T) -> T {
        f(&mut self.state.lock().unwrap())
    }

    /// The requests received since the last call.
    pub fn take_requests(&self) -> Vec<Recorded> {
        self.with(|s| std::mem::take(&mut s.requests))
    }

    /// Fails the next request whose method matches and whose path contains `path_contains`,
    /// once, with `status` and `body`.
    pub fn fault(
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

    /// The names of every DNS record in the zone.
    pub fn record_names(&self) -> BTreeSet<String> {
        self.with(|s| {
            s.records
                .iter()
                .map(|r| r["name"].as_str().unwrap().to_string())
                .collect()
        })
    }

    /// The hostnames of the ingress rules of `quark-main`, the catch-all as `*catch-all*`.
    pub fn ingress_hosts(&self) -> Vec<String> {
        self.with(|s| {
            s.configs[TUNNEL].1["ingress"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["hostname"].as_str().unwrap_or("*catch-all*").to_string())
                .collect()
        })
    }

    /// Panics if the client sent a request the real API would refuse as malformed.
    pub fn assert_nothing_refused(&self) {
        let refused = self.with(|s| s.refused.clone());
        assert!(refused.is_empty(), "the mock refused requests: {refused:?}");
    }
}
