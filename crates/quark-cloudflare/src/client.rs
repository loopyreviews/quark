//! The HTTP client: one method per Cloudflare API call Quark makes.
//!
//! Every call was checked against the API reference on developers.cloudflare.com (see the crate
//! documentation for the list of pages). Calls go through [`Client::call`], which reads the
//! `{success, errors, messages, result, result_info}` envelope, turns failures into
//! [`CloudflareError`], and retries what is worth retrying.

use std::time::Duration;

use rand::Rng;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use url::Url;

use crate::error::{CloudflareError, Permission, Result};
use crate::types::{
    ApiToken, Connector, DnsRecord, NewDnsRecord, TokenInfo, TokenOwner, TokenStatus, Tunnel,
    TunnelConfig, TunnelConfiguration, TunnelToken, Zone, cname_target,
};

/// Cloudflare's API, version 4.
pub const DEFAULT_BASE_URL: &str = "https://api.cloudflare.com/client/v4/";

/// How failed calls are retried.
#[derive(Clone, Debug)]
pub struct RetryPolicy {
    /// Tries in all, the first included. 1 means no retries.
    pub max_attempts: u32,
    /// The wait before the first retry; it doubles each time, with jitter.
    pub base_delay: Duration,
    /// The longest wait between two tries when Cloudflare does not say.
    pub max_delay: Duration,
    /// The longest `Retry-After` Quark waits out inside one call. Longer ones come back as
    /// [`CloudflareError::RateLimited`] for the caller to schedule.
    pub max_retry_after: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            max_attempts: 4,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(8),
            max_retry_after: Duration::from_secs(60),
        }
    }
}

impl RetryPolicy {
    /// No retries at all.
    pub fn none() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        }
    }

    fn backoff(&self, retry: u32) -> Duration {
        let exp = self
            .base_delay
            .saturating_mul(1u32.checked_shl(retry).unwrap_or(u32::MAX));
        let capped = exp.min(self.max_delay);
        // Up to a quarter of jitter so several Quark servers sharing an account do not retry in
        // lock step.
        let jitter_ms = (capped.as_millis() as u64) / 4;
        let extra = if jitter_ms > 0 {
            rand::rng().random_range(0..=jitter_ms)
        } else {
            0
        };
        capped + Duration::from_millis(extra)
    }
}

/// A Cloudflare API client for one token.
#[derive(Clone, Debug)]
pub struct Client {
    http: reqwest::Client,
    base: Url,
    token: ApiToken,
    retry: RetryPolicy,
}

/// The envelope every v4 answer comes in.
#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    errors: Vec<ApiMessage>,
    #[serde(default = "Option::default")]
    result: Option<T>,
    #[serde(default)]
    result_info: Option<ResultInfo>,
}

#[derive(Clone, Debug, Deserialize)]
struct ApiMessage {
    #[serde(default)]
    code: u32,
    #[serde(default)]
    message: String,
}

/// Paging details of a list answer. Which fields appear differs between endpoints.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct ResultInfo {
    #[serde(default)]
    total_pages: Option<u64>,
    #[serde(default)]
    total_count: Option<u64>,
}

/// One request, described well enough to send it again and to explain its failure.
struct Call<'a> {
    method: Method,
    path: String,
    query: Vec<(&'a str, String)>,
    body: Option<Value>,
    /// The permission the call needs, named in a `Forbidden` error.
    permission: Permission,
    /// What a 404 means, like `tunnel 1234`.
    what: String,
}

impl<'a> Call<'a> {
    fn new(method: Method, path: String, permission: Permission, what: String) -> Call<'a> {
        Call {
            method,
            path,
            query: Vec::new(),
            body: None,
            permission,
            what,
        }
    }

    fn query(mut self, key: &'a str, value: impl Into<String>) -> Call<'a> {
        self.query.push((key, value.into()));
        self
    }

    fn body(mut self, body: Value) -> Call<'a> {
        self.body = Some(body);
        self
    }

    /// Sending it twice has the same effect as sending it once, so it may be retried after a
    /// failure that happened once the request might have arrived.
    fn idempotent(&self) -> bool {
        self.method != Method::POST
    }
}

/// How sending a request failed before an answer came.
enum SendFailure {
    /// It never reached Cloudflare: always safe to try again.
    NotSent(String),
    /// It may have reached Cloudflare.
    MaybeSent(String),
}

impl Client {
    /// A client for Cloudflare's real API.
    ///
    /// Building the HTTP client needs a process-wide rustls crypto provider, which the server
    /// installs at startup. Without one this returns [`CloudflareError::Config`].
    pub fn new(token: ApiToken) -> Result<Client> {
        // reqwest is built without a bundled provider and panics without one; say so instead.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            return Err(CloudflareError::Config {
                message: "no TLS crypto provider is installed; install rustls's ring provider at startup before making a Cloudflare client".into(),
            });
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("quark/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| CloudflareError::Config {
                message: format!("the HTTP client could not be built: {e}"),
            })?;
        let base = Url::parse(DEFAULT_BASE_URL).map_err(|e| CloudflareError::Config {
            message: e.to_string(),
        })?;
        Ok(Client {
            http,
            base,
            token,
            retry: RetryPolicy::default(),
        })
    }

    /// Talk to another address, like a mock of the API in tests.
    pub fn with_base_url(mut self, base: &str) -> Result<Client> {
        let mut url = Url::parse(base).map_err(|e| CloudflareError::Config {
            message: format!("\"{base}\" is not a URL: {e}"),
        })?;
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        self.base = url;
        Ok(self)
    }

    /// Use this retry policy instead of the default.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Client {
        self.retry = retry;
        self
    }

    /// Use this HTTP client, for its timeouts or proxy settings.
    pub fn with_http_client(mut self, http: reqwest::Client) -> Client {
        self.http = http;
        self
    }

    fn url(&self, path: &str) -> Result<Url> {
        self.base
            .join(path.trim_start_matches('/'))
            .map_err(|e| CloudflareError::Config {
                message: format!("bad API path {path}: {e}"),
            })
    }

    async fn send_once(
        &self,
        call: &Call<'_>,
    ) -> Result<(StatusCode, Option<Duration>, Vec<u8>), SendFailure> {
        let url = self
            .url(&call.path)
            .map_err(|e| SendFailure::NotSent(e.to_string()))?;
        let mut req = self
            .http
            .request(call.method.clone(), url)
            .bearer_auth(self.token.expose())
            .header("accept", "application/json");
        if !call.query.is_empty() {
            req = req.query(&call.query);
        }
        if let Some(body) = &call.body {
            req = req.json(body);
        }
        let resp = req.send().await.map_err(|e| {
            let message = describe_reqwest(&e);
            if e.is_connect() {
                SendFailure::NotSent(message)
            } else {
                SendFailure::MaybeSent(message)
            }
        })?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_retry_after);
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| SendFailure::MaybeSent(describe_reqwest(&e)))?;
        Ok((status, retry_after, bytes.to_vec()))
    }

    /// Sends a call, retrying what is worth retrying, and returns the envelope of a success.
    async fn call<T: DeserializeOwned>(&self, call: &Call<'_>) -> Result<Envelope<T>> {
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            let last = attempt >= self.retry.max_attempts.max(1);
            let (err, maybe_applied) = match self.send_once(call).await {
                Ok((status, retry_after, body)) => {
                    match interpret::<T>(call, status, retry_after, &body) {
                        Ok(env) => return Ok(env),
                        // A rate-limited request was turned away before it did anything; any
                        // other answered failure may have done something.
                        Err(e) => {
                            let applied = !matches!(e, CloudflareError::RateLimited { .. });
                            (e, applied)
                        }
                    }
                }
                Err(SendFailure::NotSent(m)) => (
                    CloudflareError::Unavailable {
                        message: format!("could not connect: {m}"),
                    },
                    false,
                ),
                Err(SendFailure::MaybeSent(m)) => {
                    (CloudflareError::Unavailable { message: m }, true)
                }
            };
            // A create that may have reached Cloudflare is not sent again: a second tunnel or
            // record could come of it. Callers look before they create, so the next reconcile
            // finds what the first one made.
            let retryable = err.is_transient() && (call.idempotent() || !maybe_applied);
            if last || !retryable {
                return Err(err);
            }
            let wait = match &err {
                CloudflareError::RateLimited {
                    retry_after: Some(d),
                } => {
                    if *d > self.retry.max_retry_after {
                        return Err(err);
                    }
                    *d
                }
                _ => self.retry.backoff(attempt - 1),
            };
            tracing::debug!(
                method = %call.method,
                path = %call.path,
                attempt,
                wait_ms = wait.as_millis() as u64,
                "retrying a Cloudflare call: {err}"
            );
            tokio::time::sleep(wait).await;
        }
    }

    async fn result<T: DeserializeOwned>(&self, call: &Call<'_>) -> Result<T> {
        let env = self.call::<T>(call).await?;
        env.result.ok_or_else(|| CloudflareError::InvalidResponse {
            message: format!("the answer to {} {} had no result", call.method, call.path),
        })
    }

    /// Fetches every page of a list.
    async fn all_pages<T: DeserializeOwned>(
        &self,
        call: Call<'_>,
        per_page: u32,
    ) -> Result<Vec<T>> {
        let mut out = Vec::new();
        // A hard stop, so a misbehaving answer cannot keep us paging forever.
        for page in 1..=1000u64 {
            let mut c = Call {
                method: call.method.clone(),
                path: call.path.clone(),
                query: call.query.clone(),
                body: None,
                permission: call.permission,
                what: call.what.clone(),
            };
            c.query.push(("page", page.to_string()));
            c.query.push(("per_page", per_page.to_string()));
            let env = self.call::<Vec<T>>(&c).await?;
            let items = env.result.unwrap_or_default();
            let got = items.len() as u64;
            out.extend(items);
            let info = env.result_info.unwrap_or_default();
            let more = match (info.total_pages, info.total_count) {
                (Some(pages), _) => page < pages,
                (None, Some(total)) => (out.len() as u64) < total,
                (None, None) => got >= u64::from(per_page),
            };
            if !more || got == 0 {
                return Ok(out);
            }
        }
        Ok(out)
    }

    // ---------------------------------------------------------------------------------------
    // Tokens
    // ---------------------------------------------------------------------------------------

    /// Checks the token is valid and active.
    ///
    /// A user's token is verified at `GET /user/tokens/verify`, an account-owned token at
    /// `GET /accounts/{account_id}/tokens/verify`; the first is tried, then the second.
    pub async fn verify_token(&self, account_id: &str) -> Result<TokenInfo> {
        let user = Call::new(
            Method::GET,
            "user/tokens/verify".into(),
            Permission::TunnelRead,
            "token".into(),
        );
        let info = match self.result::<TokenInfo>(&user).await {
            Ok(info) => info,
            Err(CloudflareError::Unauthorized { .. })
            | Err(CloudflareError::Forbidden { .. })
            | Err(CloudflareError::NotFound { .. }) => {
                let account = Call::new(
                    Method::GET,
                    format!("accounts/{}/tokens/verify", seg(account_id)),
                    Permission::TunnelRead,
                    "token".into(),
                );
                let mut info = self.result::<TokenInfo>(&account).await?;
                info.owner = TokenOwner::Account;
                info
            }
            Err(e) => return Err(e),
        };
        match info.status {
            TokenStatus::Active => Ok(info),
            TokenStatus::Disabled => Err(CloudflareError::Unauthorized {
                message: "the token is disabled".into(),
            }),
            TokenStatus::Expired => Err(CloudflareError::Unauthorized {
                message: "the token has expired".into(),
            }),
            TokenStatus::Unknown => Err(CloudflareError::Unauthorized {
                message: "the token is not active".into(),
            }),
        }
    }

    // ---------------------------------------------------------------------------------------
    // Zones
    // ---------------------------------------------------------------------------------------

    /// Finds a zone by its name within an account: `GET /zones?name=&account.id=`.
    pub async fn find_zone(&self, account_id: &str, name: &str) -> Result<Zone> {
        let name = name.trim().trim_end_matches('.').to_ascii_lowercase();
        let call = Call::new(
            Method::GET,
            "zones".into(),
            Permission::ZoneRead,
            format!("zone {name}"),
        )
        .query("name", name.clone())
        .query("account.id", account_id.to_string());
        let zones: Vec<Zone> = self.all_pages(call, 50).await?;
        zones
            .into_iter()
            .find(|z| z.name.eq_ignore_ascii_case(&name) && z.account.id == account_id)
            .ok_or_else(|| CloudflareError::NotFound {
                what: format!("zone {name} in account {account_id}"),
                message:
                    "check the zone's name and the account id, and that the token covers this zone"
                        .into(),
            })
    }

    // ---------------------------------------------------------------------------------------
    // Tunnels
    // ---------------------------------------------------------------------------------------

    fn tunnels_path(account_id: &str) -> String {
        format!("accounts/{}/cfd_tunnel", seg(account_id))
    }

    fn tunnel_path(account_id: &str, tunnel_id: &str) -> String {
        format!("accounts/{}/cfd_tunnel/{}", seg(account_id), seg(tunnel_id))
    }

    /// Lists the account's tunnels that are not deleted, optionally only those with this name.
    pub async fn list_tunnels(&self, account_id: &str, name: Option<&str>) -> Result<Vec<Tunnel>> {
        let mut call = Call::new(
            Method::GET,
            Self::tunnels_path(account_id),
            Permission::TunnelRead,
            format!("account {account_id}"),
        )
        .query("is_deleted", "false");
        if let Some(n) = name {
            call = call.query("name", n.to_string());
        }
        self.all_pages(call, 100).await
    }

    /// The live tunnel with exactly this name, if there is one.
    pub async fn find_tunnel(&self, account_id: &str, name: &str) -> Result<Option<Tunnel>> {
        let tunnels = self.list_tunnels(account_id, Some(name)).await?;
        Ok(tunnels
            .into_iter()
            .find(|t| t.name == name && t.deleted_at.is_none()))
    }

    /// Creates a remotely managed tunnel (`config_src: cloudflare`), whose ingress is set
    /// through the API. Prefer [`Client::ensure_tunnel`], which does not make a second one.
    pub async fn create_tunnel(&self, account_id: &str, name: &str) -> Result<Tunnel> {
        let call = Call::new(
            Method::POST,
            Self::tunnels_path(account_id),
            Permission::TunnelEdit,
            format!("account {account_id}"),
        )
        .body(json!({ "name": name, "config_src": "cloudflare" }));
        self.result(&call).await
    }

    /// The tunnel with this name, created if there is none. The flag is true when it was made now.
    pub async fn ensure_tunnel(&self, account_id: &str, name: &str) -> Result<(Tunnel, bool)> {
        if let Some(t) = self.find_tunnel(account_id, name).await? {
            return Ok((t, false));
        }
        match self.create_tunnel(account_id, name).await {
            Ok(t) => Ok((t, true)),
            // Someone (or an earlier try whose answer was lost) made it in the meantime.
            Err(CloudflareError::Conflict { .. }) => {
                match self.find_tunnel(account_id, name).await? {
                    Some(t) => Ok((t, false)),
                    None => Err(CloudflareError::Conflict {
                        message: format!(
                            "a tunnel named {name} could not be created, and none could be found"
                        ),
                    }),
                }
            }
            Err(e) => Err(e),
        }
    }

    /// One tunnel by its id.
    pub async fn get_tunnel(&self, account_id: &str, tunnel_id: &str) -> Result<Tunnel> {
        let call = Call::new(
            Method::GET,
            Self::tunnel_path(account_id, tunnel_id),
            Permission::TunnelRead,
            format!("tunnel {tunnel_id}"),
        );
        self.result(&call).await
    }

    /// The token a connector runs the tunnel with: `GET .../cfd_tunnel/{id}/token`.
    pub async fn tunnel_token(&self, account_id: &str, tunnel_id: &str) -> Result<TunnelToken> {
        let call = Call::new(
            Method::GET,
            format!("{}/token", Self::tunnel_path(account_id, tunnel_id)),
            Permission::TunnelEdit,
            format!("tunnel {tunnel_id}"),
        );
        let token: String = self.result(&call).await?;
        Ok(TunnelToken::from(token))
    }

    /// The tunnel's configuration: `GET .../cfd_tunnel/{id}/configurations`.
    pub async fn tunnel_configuration(
        &self,
        account_id: &str,
        tunnel_id: &str,
    ) -> Result<TunnelConfiguration> {
        let call = Call::new(
            Method::GET,
            format!(
                "{}/configurations",
                Self::tunnel_path(account_id, tunnel_id)
            ),
            Permission::TunnelRead,
            format!("tunnel {tunnel_id}"),
        );
        self.result(&call).await
    }

    /// Replaces the tunnel's configuration: `PUT .../cfd_tunnel/{id}/configurations`.
    pub async fn put_tunnel_configuration(
        &self,
        account_id: &str,
        tunnel_id: &str,
        config: &TunnelConfig,
    ) -> Result<TunnelConfiguration> {
        let call = Call::new(
            Method::PUT,
            format!(
                "{}/configurations",
                Self::tunnel_path(account_id, tunnel_id)
            ),
            Permission::TunnelEdit,
            format!("tunnel {tunnel_id}"),
        )
        .body(json!({ "config": config }));
        self.result(&call).await
    }

    /// The tunnel's connectors and their connections: `GET .../cfd_tunnel/{id}/connections`.
    pub async fn tunnel_connections(
        &self,
        account_id: &str,
        tunnel_id: &str,
    ) -> Result<Vec<Connector>> {
        let call = Call::new(
            Method::GET,
            format!("{}/connections", Self::tunnel_path(account_id, tunnel_id)),
            Permission::TunnelRead,
            format!("tunnel {tunnel_id}"),
        );
        let env = self.call::<Vec<Connector>>(&call).await?;
        Ok(env.result.unwrap_or_default())
    }

    /// Drops every connection record of the tunnel: `DELETE .../cfd_tunnel/{id}/connections`.
    /// A tunnel can only be deleted once it has none.
    pub async fn clean_tunnel_connections(&self, account_id: &str, tunnel_id: &str) -> Result<()> {
        let call = Call::new(
            Method::DELETE,
            format!("{}/connections", Self::tunnel_path(account_id, tunnel_id)),
            Permission::TunnelEdit,
            format!("tunnel {tunnel_id}"),
        );
        self.call::<Value>(&call).await.map(|_| ())
    }

    /// Deletes a tunnel, first clearing its connections. Deleting one that is already gone
    /// succeeds. Stop its connector first, or it will connect again in between.
    pub async fn delete_tunnel(&self, account_id: &str, tunnel_id: &str) -> Result<()> {
        match self.clean_tunnel_connections(account_id, tunnel_id).await {
            Ok(()) | Err(CloudflareError::NotFound { .. }) => {}
            Err(e) => return Err(e),
        }
        let call = Call::new(
            Method::DELETE,
            Self::tunnel_path(account_id, tunnel_id),
            Permission::TunnelEdit,
            format!("tunnel {tunnel_id}"),
        );
        match self.call::<Value>(&call).await {
            Ok(_) | Err(CloudflareError::NotFound { .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    // ---------------------------------------------------------------------------------------
    // DNS records
    // ---------------------------------------------------------------------------------------

    /// Every record in the zone with exactly this name, of any type: `name.exact=`.
    pub async fn dns_records_named(&self, zone_id: &str, name: &str) -> Result<Vec<DnsRecord>> {
        let call = Call::new(
            Method::GET,
            format!("zones/{}/dns_records", seg(zone_id)),
            Permission::DnsRead,
            format!("zone {zone_id}"),
        )
        .query("name.exact", name.to_string());
        let records: Vec<DnsRecord> = self.all_pages(call, 100).await?;
        // The filter is case-insensitive on Cloudflare's side; compare again to be sure.
        Ok(records
            .into_iter()
            .filter(|r| r.name.eq_ignore_ascii_case(name))
            .collect())
    }

    /// Every record in the zone whose comment is exactly `comment`: `comment.exact=`.
    pub async fn dns_records_with_comment(
        &self,
        zone_id: &str,
        comment: &str,
    ) -> Result<Vec<DnsRecord>> {
        let call = Call::new(
            Method::GET,
            format!("zones/{}/dns_records", seg(zone_id)),
            Permission::DnsRead,
            format!("zone {zone_id}"),
        )
        .query("comment.exact", comment.to_string());
        let records: Vec<DnsRecord> = self.all_pages(call, 100).await?;
        Ok(records
            .into_iter()
            .filter(|r| r.comment.as_deref() == Some(comment))
            .collect())
    }

    /// Creates a record: `POST /zones/{zone_id}/dns_records`.
    pub async fn create_dns_record(
        &self,
        zone_id: &str,
        record: &NewDnsRecord,
    ) -> Result<DnsRecord> {
        let body = serde_json::to_value(record).map_err(|e| CloudflareError::Config {
            message: e.to_string(),
        })?;
        let call = Call::new(
            Method::POST,
            format!("zones/{}/dns_records", seg(zone_id)),
            Permission::DnsEdit,
            format!("zone {zone_id}"),
        )
        .body(body);
        self.result(&call).await
    }

    /// Creates a proxied CNAME from `name` to the tunnel, marked with `comment`.
    pub async fn create_tunnel_cname(
        &self,
        zone_id: &str,
        name: &str,
        tunnel_id: &str,
        comment: &str,
    ) -> Result<DnsRecord> {
        self.create_dns_record(
            zone_id,
            &NewDnsRecord {
                record_type: "CNAME".into(),
                name: name.to_string(),
                content: cname_target(tunnel_id),
                proxied: true,
                ttl: 1,
                comment: Some(comment.to_string()),
            },
        )
        .await
    }

    /// Deletes a record: `DELETE /zones/{zone_id}/dns_records/{id}`. Deleting one that is already
    /// gone succeeds.
    pub async fn delete_dns_record(&self, zone_id: &str, record_id: &str) -> Result<()> {
        let call = Call::new(
            Method::DELETE,
            format!("zones/{}/dns_records/{}", seg(zone_id), seg(record_id)),
            Permission::DnsEdit,
            format!("DNS record {record_id}"),
        );
        match self.call::<Value>(&call).await {
            Ok(_) | Err(CloudflareError::NotFound { .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// Percent-encodes one path segment, so an id can never change the path it is put in.
fn seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A reqwest error without anything that could hold a credential: only its kind and the URL,
/// which carries ids but never the token.
fn describe_reqwest(e: &reqwest::Error) -> String {
    let kind = if e.is_timeout() {
        "timed out"
    } else if e.is_connect() {
        "connection failed"
    } else if e.is_body() || e.is_decode() {
        "the answer broke off"
    } else {
        "the request failed"
    };
    match e.url() {
        Some(u) => format!("{kind} ({} {})", u.host_str().unwrap_or(""), u.path()),
        None => kind.to_string(),
    }
}

/// `Retry-After` is either seconds or an HTTP date.
fn parse_retry_after(v: &str) -> Option<Duration> {
    let v = v.trim();
    if let Ok(secs) = v.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let when = chrono::DateTime::parse_from_rfc2822(v).ok()?;
    let delta = when.with_timezone(&chrono::Utc) - chrono::Utc::now();
    Some(delta.to_std().unwrap_or(Duration::ZERO))
}

/// Codes Cloudflare uses for a token it does not accept, whatever the HTTP status.
const INVALID_TOKEN_CODES: [u32; 6] = [1000, 6003, 6102, 6111, 9106, 9109];
/// Codes for "this already exists": DNS records (8105x) and tunnel names (1013).
const ALREADY_EXISTS_CODES: [u32; 5] = [1013, 81053, 81054, 81057, 81058];

fn interpret<T: DeserializeOwned>(
    call: &Call<'_>,
    status: StatusCode,
    retry_after: Option<Duration>,
    body: &[u8],
) -> Result<Envelope<T>> {
    if status.is_success() {
        let env: Envelope<T> =
            serde_json::from_slice(body).map_err(|e| CloudflareError::InvalidResponse {
                message: format!("{} {}: {e}", call.method, call.path),
            })?;
        if env.success {
            return Ok(env);
        }
        return Err(failure(
            call,
            StatusCode::BAD_REQUEST,
            retry_after,
            &env.errors,
        ));
    }
    // Error bodies are read leniently: a proxy in front of Cloudflare may answer HTML.
    let errors = serde_json::from_slice::<Envelope<Value>>(body)
        .map(|e| e.errors)
        .unwrap_or_default();
    Err(failure(call, status, retry_after, &errors))
}

fn failure(
    call: &Call<'_>,
    status: StatusCode,
    retry_after: Option<Duration>,
    errors: &[ApiMessage],
) -> CloudflareError {
    let message = if errors.is_empty() {
        format!("HTTP {} on {} {}", status.as_u16(), call.method, call.path)
    } else {
        errors
            .iter()
            .map(|e| format!("{} (code {})", e.message.trim_end_matches('.'), e.code))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let has = |codes: &[u32]| errors.iter().any(|e| codes.contains(&e.code));
    let says_invalid = errors.iter().any(|e| {
        let m = e.message.to_ascii_lowercase();
        m.contains("invalid")
            && (m.contains("token") || m.contains("authorization") || m.contains("header"))
    });
    match status.as_u16() {
        401 => CloudflareError::Unauthorized { message },
        403 if has(&INVALID_TOKEN_CODES) && says_invalid => {
            CloudflareError::Unauthorized { message }
        }
        403 => CloudflareError::Forbidden {
            permission: Some(call.permission),
            message,
        },
        404 => CloudflareError::NotFound {
            what: call.what.clone(),
            message,
        },
        409 => CloudflareError::Conflict { message },
        429 => CloudflareError::RateLimited { retry_after },
        400 if has(&INVALID_TOKEN_CODES) && says_invalid => {
            CloudflareError::Unauthorized { message }
        }
        400 if has(&ALREADY_EXISTS_CODES) => CloudflareError::Conflict { message },
        s if s >= 500 => CloudflareError::Unavailable { message },
        s => CloudflareError::BadRequest { status: s, message },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_crypto_provider_is_an_error_not_a_panic() {
        // Unit tests never install a provider, so this sees the bare process.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let e = Client::new(ApiToken::new("x")).unwrap_err();
            assert!(matches!(e, CloudflareError::Config { .. }));
        }
    }

    #[test]
    fn path_segments_are_encoded() {
        assert_eq!(seg("abc-123"), "abc-123");
        assert_eq!(seg("../x"), "..%2Fx");
        assert_eq!(seg("a b?c"), "a%20b%3Fc");
    }

    #[test]
    fn retry_after_reads_seconds_and_dates() {
        assert_eq!(parse_retry_after("7"), Some(Duration::from_secs(7)));
        assert_eq!(
            parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(parse_retry_after("soon"), None);
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let p = RetryPolicy {
            max_attempts: 5,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(300),
            max_retry_after: Duration::from_secs(1),
        };
        let first = p.backoff(0);
        assert!(first >= Duration::from_millis(100) && first <= Duration::from_millis(125));
        let late = p.backoff(10);
        assert!(late >= Duration::from_millis(300) && late <= Duration::from_millis(375));
        // Shifting past the width of the integer must not panic.
        let _ = p.backoff(40);
    }

    #[test]
    fn errors_map_by_status_and_code() {
        let call = Call::new(
            Method::POST,
            "zones/z/dns_records".into(),
            Permission::DnsEdit,
            "zone z".into(),
        );
        let msg = |code: u32, m: &str| {
            vec![ApiMessage {
                code,
                message: m.into(),
            }]
        };
        assert!(matches!(
            failure(
                &call,
                StatusCode::FORBIDDEN,
                None,
                &msg(10000, "Authentication error")
            ),
            CloudflareError::Forbidden {
                permission: Some(Permission::DnsEdit),
                ..
            }
        ));
        assert!(matches!(
            failure(
                &call,
                StatusCode::BAD_REQUEST,
                None,
                &msg(81058, "An identical record already exists.")
            ),
            CloudflareError::Conflict { .. }
        ));
        assert!(matches!(
            failure(
                &call,
                StatusCode::BAD_REQUEST,
                None,
                &msg(1000, "Invalid API Token")
            ),
            CloudflareError::Unauthorized { .. }
        ));
        assert!(matches!(
            failure(
                &call,
                StatusCode::BAD_REQUEST,
                None,
                &msg(9005, "Content for CNAME record is invalid.")
            ),
            CloudflareError::BadRequest { status: 400, .. }
        ));
        assert!(matches!(
            failure(&call, StatusCode::BAD_GATEWAY, None, &[]),
            CloudflareError::Unavailable { .. }
        ));
        assert_eq!(
            failure(
                &call,
                StatusCode::TOO_MANY_REQUESTS,
                Some(Duration::from_secs(3)),
                &[]
            ),
            CloudflareError::RateLimited {
                retry_after: Some(Duration::from_secs(3))
            }
        );
    }
}
