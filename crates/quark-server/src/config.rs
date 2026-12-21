//! The server's configuration, exactly as `docs/configuration.md` describes it.
//!
//! Every setting is an environment variable with a flag of the same name (`QUARK_DATA_DIR` is
//! `--data-dir`). Secrets also take a `_FILE` variant naming a file to read them from. [`Args`] is
//! what was given; [`Config`] is that, checked, with defaults worked out. Every check names the
//! variable it is about, so a misconfigured deployment says what to fix.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use clap::Parser;
use url::Url;

/// The connector image used when `QUARK_CLOUDFLARED_IMAGE` is not set.
pub const DEFAULT_CLOUDFLARED_IMAGE: &str = "cloudflare/cloudflared:2026.12.2";

/// The command line and environment, as given.
#[derive(Clone, Debug, Parser)]
#[command(
    name = "quark-server",
    version,
    about = "The Quark control plane: API, dashboard, registry, gateway and controllers."
)]
pub struct Args {
    /// The database, image blobs and archived logs. One volume, one writer.
    #[arg(long, env = "QUARK_DATA_DIR", default_value = "/var/lib/quark")]
    pub data_dir: PathBuf,
    /// The API, the dashboard, the registry (/v2/) and Grafana (/grafana/).
    #[arg(long, env = "QUARK_LISTEN", default_value = "0.0.0.0:8080")]
    pub listen: String,
    /// The gateway for private access.
    #[arg(long, env = "QUARK_GATEWAY_LISTEN", default_value = "0.0.0.0:8081")]
    pub gateway_listen: String,
    /// The gateway the tunnel connector talks to.
    #[arg(
        long,
        env = "QUARK_PUBLIC_GATEWAY_LISTEN",
        default_value = "0.0.0.0:8082"
    )]
    pub public_gateway_listen: String,
    /// How people reach the dashboard and API.
    #[arg(long, env = "QUARK_BASE_URL", default_value = "http://localhost:8080")]
    pub base_url: String,
    /// Other addresses the dashboard and API answer at, separated by commas.
    #[arg(long, env = "QUARK_ALIAS_URLS", default_value = "")]
    pub alias_urls: String,
    /// The address links that people are sent lead to. `QUARK_BASE_URL` when not set.
    #[arg(long, env = "QUARK_LINK_URL", default_value = "")]
    pub link_url: String,
    /// 32 random bytes in base64. Encrypts secrets and integration tokens at rest.
    #[arg(long, env = "QUARK_MASTER_KEY", hide_env_values = true)]
    pub master_key: Option<String>,
    #[arg(long, env = "QUARK_MASTER_KEY_FILE")]
    pub master_key_file: Option<PathBuf>,
    /// Lets the first visitor create the admin. Generated and logged when not set.
    #[arg(long, env = "QUARK_SETUP_TOKEN", hide_env_values = true)]
    pub setup_token: Option<String>,
    #[arg(long, env = "QUARK_SETUP_TOKEN_FILE")]
    pub setup_token_file: Option<PathBuf>,
    /// text or json.
    #[arg(long, env = "QUARK_LOG_FORMAT", default_value = "text")]
    pub log_format: String,

    /// in-cluster, kubeconfig or fake.
    #[arg(long, env = "QUARK_CLUSTER", default_value = "in-cluster")]
    pub cluster: String,
    #[arg(long, env = "QUARK_KUBECONFIG")]
    pub kubeconfig: Option<PathBuf>,
    #[arg(long, env = "QUARK_KUBE_CONTEXT")]
    pub kube_context: Option<String>,
    #[arg(long, env = "QUARK_NAMESPACE", default_value = "quark")]
    pub namespace: String,
    #[arg(
        long,
        env = "QUARK_API_INTERNAL_URL",
        default_value = "http://quark.quark.svc.cluster.local:8080"
    )]
    pub api_internal_url: String,
    #[arg(long, env = "QUARK_STORAGE_CLASS")]
    pub storage_class: Option<String>,
    #[arg(long, env = "QUARK_NATIVE_RUNTIME_CLASS")]
    pub native_runtime_class: Option<String>,
    #[arg(long, env = "QUARK_GPU_RESOURCE", default_value = "nvidia.com/gpu")]
    pub gpu_resource: String,

    #[arg(long, env = "QUARK_REGISTRY_PUSH_HOST")]
    pub registry_push_host: Option<String>,
    #[arg(long, env = "QUARK_REGISTRY_PULL_HOST")]
    pub registry_pull_host: Option<String>,
    /// The push host is plain HTTP.
    #[arg(long, env = "QUARK_REGISTRY_INSECURE", default_value = "false")]
    pub registry_insecure: String,

    #[arg(long, env = "QUARK_GATEWAY_PRIVATE_URL")]
    pub gateway_private_url: Option<String>,
    #[arg(
        long,
        env = "QUARK_GATEWAY_TUNNEL_TARGET",
        default_value = "http://quark.quark.svc.cluster.local:8082"
    )]
    pub gateway_tunnel_target: String,
    #[arg(long, env = "QUARK_CLOUDFLARED_IMAGE", default_value = DEFAULT_CLOUDFLARED_IMAGE)]
    pub cloudflared_image: String,
    /// auto, http2 or quic: how tunnel connectors reach Cloudflare.
    #[arg(long, env = "QUARK_CLOUDFLARED_PROTOCOL", default_value = "auto")]
    pub cloudflared_protocol: String,
    /// Comma-separated CIDRs whose forwarding headers the public gateway believes.
    #[arg(long, env = "QUARK_TRUSTED_PROXIES", default_value = "")]
    pub trusted_proxies: String,
    /// A port range like 31000-31099: each private route also holds a port of it.
    #[arg(long, env = "QUARK_GATEWAY_PORTS", default_value = "")]
    pub gateway_ports: String,

    #[arg(long, env = "QUARK_PROMETHEUS_URL")]
    pub prometheus_url: Option<String>,
    #[arg(long, env = "QUARK_GRAFANA_URL")]
    pub grafana_url: Option<String>,
    /// How Grafana reaches this API for its data source. `QUARK_API_INTERNAL_URL` when not set.
    #[arg(long, env = "QUARK_GRAFANA_DATASOURCE_URL")]
    pub grafana_datasource_url: Option<String>,
    /// The bearer token Prometheus presents. Generated when not set.
    #[arg(long, env = "QUARK_METRICS_TOKEN", hide_env_values = true)]
    pub metrics_token: Option<String>,
    #[arg(long, env = "QUARK_METRICS_TOKEN_FILE")]
    pub metrics_token_file: Option<PathBuf>,

    /// The address email comes from, like `Quark <noreply@example.com>`. Configuring email here
    /// makes the dashboard's email settings read-only.
    #[arg(long, env = "QUARK_MAIL_FROM")]
    pub mail_from: Option<String>,
    /// Amazon SES: the region of the verified identity.
    #[arg(long, env = "QUARK_MAIL_SES_REGION")]
    pub mail_ses_region: Option<String>,
    #[arg(long, env = "QUARK_MAIL_SES_ACCESS_KEY_ID")]
    pub mail_ses_access_key_id: Option<String>,
    #[arg(long, env = "QUARK_MAIL_SES_SECRET_ACCESS_KEY", hide_env_values = true)]
    pub mail_ses_secret_access_key: Option<String>,
    #[arg(long, env = "QUARK_MAIL_SES_SECRET_ACCESS_KEY_FILE")]
    pub mail_ses_secret_access_key_file: Option<PathBuf>,
    /// 465 (implicit TLS) or 587 (STARTTLS).
    #[arg(long, env = "QUARK_MAIL_SES_PORT")]
    pub mail_ses_port: Option<String>,
    /// Any SMTP server, as a URL with its credentials.
    #[arg(long, env = "QUARK_MAIL_SMTP_URL", hide_env_values = true)]
    pub mail_smtp_url: Option<String>,
    #[arg(long, env = "QUARK_MAIL_SMTP_URL_FILE")]
    pub mail_smtp_url_file: Option<PathBuf>,
    /// The name the server gives itself to the mail server. The host of QUARK_BASE_URL when not set.
    #[arg(long, env = "QUARK_MAIL_HELO")]
    pub mail_helo: Option<String>,
    /// Writes each message to this directory as an `.eml` file instead of sending it.
    #[arg(long, env = "QUARK_MAIL_DIR")]
    pub mail_dir: Option<PathBuf>,
}

/// A setting that is wrong, naming the variable so the fix is obvious.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{variable}: {message}")]
pub struct ConfigError {
    pub variable: &'static str,
    pub message: String,
}

fn bad(variable: &'static str, message: impl Into<String>) -> ConfigError {
    ConfigError {
        variable,
        message: message.into(),
    }
}

/// A value that must not show up in logs or debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The 32-byte master key.
#[derive(Clone, PartialEq, Eq)]
pub struct MasterKey(pub [u8; 32]);

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Text,
    Json,
}

/// How the server reaches Kubernetes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClusterMode {
    /// The pod's service account.
    InCluster,
    /// A kubeconfig file and a context in it; the machine's default is never used.
    Kubeconfig { path: PathBuf, context: String },
    /// An in-memory cluster that pretends to run pods.
    Fake,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryConfig {
    pub push_host: String,
    pub pull_host: String,
    pub insecure: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayConfig {
    /// The private address pattern with `{label}` in it.
    pub private_url: Option<String>,
    pub tunnel_target: Url,
    pub cloudflared_image: String,
    /// `auto`, `http2` or `quic`: the transport tunnel connectors use.
    pub cloudflared_protocol: String,
    /// Peers whose `X-Forwarded-*` and `CF-Connecting-IP` headers the public gateway believes,
    /// besides the connectors Quark runs itself.
    pub trusted_proxies: Vec<Cidr>,
    /// The port range of port mode, both ends included. Each private route also holds one port
    /// of it, and the private gateway listens on all of them.
    pub ports: Option<PortRange>,
}

/// The most ports port mode may listen on.
pub const MAX_GATEWAY_PORTS: u32 = 1000;

/// A range of ports, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortRange {
    pub first: u16,
    pub last: u16,
}

impl PortRange {
    /// Whether `port` is in the range.
    pub fn contains(&self, port: u16) -> bool {
        (self.first..=self.last).contains(&port)
    }

    /// How many ports it has.
    pub fn len(&self) -> u32 {
        u32::from(self.last) - u32::from(self.first) + 1
    }

    /// Never true: a range has at least one port.
    pub fn is_empty(&self) -> bool {
        false
    }
}

impl std::fmt::Display for PortRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", self.first, self.last)
    }
}

impl std::str::FromStr for PortRange {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let shape = || format!("\"{s}\" is not a port range; write it like 31000-31099.");
        let (a, b) = s.trim().split_once('-').ok_or_else(shape)?;
        let (first, last): (u16, u16) = (
            a.trim().parse().map_err(|_| shape())?,
            b.trim().parse().map_err(|_| shape())?,
        );
        if first == 0 || first > last {
            return Err(format!(
                "{s} is not a port range: the first port must be at least 1 and not above the last."
            ));
        }
        let range = PortRange { first, last };
        if range.len() > MAX_GATEWAY_PORTS {
            return Err(format!(
                "{s} has {} ports; the gateway listens on at most {MAX_GATEWAY_PORTS}.",
                range.len()
            ));
        }
        Ok(range)
    }
}

/// An address range like `10.0.0.0/8` or `fd00::/8`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    pub addr: std::net::IpAddr,
    pub prefix: u8,
}

impl Cidr {
    /// Whether `ip` is in the range. An IPv4 address written as IPv6 (`::ffff:10.0.0.1`) counts
    /// as the IPv4 address.
    pub fn contains(&self, ip: std::net::IpAddr) -> bool {
        use std::net::IpAddr;
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

impl std::str::FromStr for Cidr {
    type Err = String;

    fn from_str(s: &str) -> Result<Cidr, String> {
        let s = s.trim();
        let (addr, prefix) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: std::net::IpAddr = addr
            .parse()
            .map_err(|_| format!("\"{s}\" is not an address range like 10.0.0.0/8."))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix =
            match prefix {
                None => max,
                Some(p) => p.parse::<u8>().ok().filter(|p| *p <= max).ok_or_else(|| {
                    format!("\"{s}\" has a prefix length that is not 0 to {max}.")
                })?,
            };
        Ok(Cidr { addr, prefix })
    }
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MetricsConfig {
    pub prometheus_url: Option<Url>,
    pub grafana_url: Option<Url>,
    /// How Grafana reaches this API. `None` means the way workloads do.
    pub grafana_datasource_url: Option<Url>,
    /// `None` means the server generates one.
    pub token: Option<Secret>,
}

/// Email as the environment configures it.
#[derive(Clone, Debug)]
pub struct MailConfig {
    pub from: String,
    pub provider: quark_mail::Provider,
    /// The EHLO name.
    pub helo: Option<String>,
}

/// The checked configuration.
#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub listen: SocketAddr,
    pub gateway_listen: SocketAddr,
    pub public_gateway_listen: SocketAddr,
    /// Without a trailing slash.
    pub base_url: Url,
    /// The other addresses the dashboard and API answer at: the same Quark under another name,
    /// with its own sign-in, since a browser keeps a session for one host.
    pub alias_urls: Vec<Url>,
    /// Where links that people are sent lead, when that is one of `alias_urls` rather than
    /// `base_url`.
    pub link_url: Option<Url>,
    pub master_key: MasterKey,
    pub setup_token: Option<Secret>,
    pub log_format: LogFormat,
    pub cluster: ClusterMode,
    pub namespace: String,
    pub api_internal_url: Url,
    pub storage_class: Option<String>,
    pub native_runtime_class: Option<String>,
    pub gpu_resource: String,
    pub registry: RegistryConfig,
    pub gateway: GatewayConfig,
    pub metrics: MetricsConfig,
    /// `None` leaves email to the dashboard's settings.
    pub mail: Option<MailConfig>,
}

impl Config {
    /// Reads the command line and the environment and checks them.
    pub fn load() -> Result<Config, ConfigError> {
        Config::from_args(Args::parse())
    }

    /// Checks what was given and works out the defaults.
    pub fn from_args(a: Args) -> Result<Config, ConfigError> {
        let base_url = base_url("QUARK_BASE_URL", &a.base_url)?;
        let alias_urls = alias_urls(&a.alias_urls, &base_url)?;
        let link_url = link_url(&a.link_url, &base_url, &alias_urls)?;
        let master_key = master_key(secret(
            "QUARK_MASTER_KEY",
            a.master_key,
            a.master_key_file.as_deref(),
        )?)?;
        let setup_token = secret(
            "QUARK_SETUP_TOKEN",
            a.setup_token,
            a.setup_token_file.as_deref(),
        )?;
        if let Some(t) = &setup_token
            && t.expose().len() < 16
        {
            return Err(bad(
                "QUARK_SETUP_TOKEN",
                "must be at least 16 characters, so it cannot be guessed. Leave it unset to have one generated.",
            ));
        }
        let metrics_token = secret(
            "QUARK_METRICS_TOKEN",
            a.metrics_token,
            a.metrics_token_file.as_deref(),
        )?;
        if let Some(t) = &metrics_token
            && t.expose().len() < 16
        {
            return Err(bad(
                "QUARK_METRICS_TOKEN",
                "must be at least 16 characters. Leave it unset to have one generated.",
            ));
        }

        let log_format = match a.log_format.as_str() {
            "text" => LogFormat::Text,
            "json" => LogFormat::Json,
            other => {
                return Err(bad(
                    "QUARK_LOG_FORMAT",
                    format!("\"{other}\" is not a log format; use text or json."),
                ));
            }
        };

        let kubeconfig = nonempty_path(a.kubeconfig);
        let kube_context = nonempty(a.kube_context);
        let cluster = match a.cluster.as_str() {
            "in-cluster" => ClusterMode::InCluster,
            "fake" => ClusterMode::Fake,
            "kubeconfig" => {
                let path = kubeconfig.ok_or_else(|| {
                    bad(
                        "QUARK_KUBECONFIG",
                        "is required with QUARK_CLUSTER=kubeconfig: name the file. The machine's default kubeconfig is never used.",
                    )
                })?;
                let context = kube_context.ok_or_else(|| {
                    bad(
                        "QUARK_KUBE_CONTEXT",
                        "is required with QUARK_CLUSTER=kubeconfig: name the context, so the current one is never used by accident.",
                    )
                })?;
                ClusterMode::Kubeconfig { path, context }
            }
            other => {
                return Err(bad(
                    "QUARK_CLUSTER",
                    format!(
                        "\"{other}\" is not a cluster mode; use in-cluster, kubeconfig or fake."
                    ),
                ));
            }
        };

        let namespace = a.namespace.trim().to_string();
        if namespace.is_empty() || !is_dns_label(&namespace) {
            return Err(bad(
                "QUARK_NAMESPACE",
                format!(
                    "\"{namespace}\" is not a valid namespace: lowercase letters, digits and hyphens, at most 63."
                ),
            ));
        }

        let gpu_resource = a.gpu_resource.trim().to_string();
        if gpu_resource.is_empty() || !gpu_resource.contains('/') {
            return Err(bad(
                "QUARK_GPU_RESOURCE",
                format!("\"{gpu_resource}\" is not an extended resource name like nvidia.com/gpu."),
            ));
        }

        let push_host = match nonempty(a.registry_push_host) {
            Some(h) => host("QUARK_REGISTRY_PUSH_HOST", &h)?,
            None => host_of(&base_url),
        };
        let pull_host = match nonempty(a.registry_pull_host) {
            Some(h) => host("QUARK_REGISTRY_PULL_HOST", &h)?,
            None => push_host.clone(),
        };
        let insecure = boolean("QUARK_REGISTRY_INSECURE", &a.registry_insecure)?;

        let private_url = nonempty(a.gateway_private_url)
            .map(|p| private_url(&p))
            .transpose()?;

        let cloudflared_image = a.cloudflared_image.trim().to_string();
        if cloudflared_image.is_empty() || cloudflared_image.contains(char::is_whitespace) {
            return Err(bad(
                "QUARK_CLOUDFLARED_IMAGE",
                "must be an image reference like cloudflare/cloudflared:2026.12.2.",
            ));
        }

        let cloudflared_protocol = a.cloudflared_protocol.trim().to_ascii_lowercase();
        if !matches!(cloudflared_protocol.as_str(), "auto" | "http2" | "quic") {
            return Err(bad(
                "QUARK_CLOUDFLARED_PROTOCOL",
                format!(
                    "\"{}\" is not a connector protocol; use auto, http2 or quic.",
                    a.cloudflared_protocol.trim()
                ),
            ));
        }
        let trusted_proxies = a
            .trusted_proxies
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<Cidr>()
                    .map_err(|m| bad("QUARK_TRUSTED_PROXIES", m))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let listen = addr("QUARK_LISTEN", &a.listen)?;
        let gateway_listen = addr("QUARK_GATEWAY_LISTEN", &a.gateway_listen)?;
        let public_gateway_listen = addr("QUARK_PUBLIC_GATEWAY_LISTEN", &a.public_gateway_listen)?;
        let ports = match nonempty(Some(a.gateway_ports)) {
            None => None,
            Some(r) => {
                let range = r
                    .parse::<PortRange>()
                    .map_err(|m| bad("QUARK_GATEWAY_PORTS", m))?;
                for (name, a) in [
                    ("QUARK_LISTEN", listen),
                    ("QUARK_GATEWAY_LISTEN", gateway_listen),
                    ("QUARK_PUBLIC_GATEWAY_LISTEN", public_gateway_listen),
                ] {
                    if range.contains(a.port()) {
                        return Err(bad(
                            "QUARK_GATEWAY_PORTS",
                            format!(
                                "{range} includes port {}, which {name} uses; choose a range without it.",
                                a.port()
                            ),
                        ));
                    }
                }
                Some(range)
            }
        };

        let mail = mail_config(
            &base_url,
            MailArgs {
                from: a.mail_from,
                ses_region: a.mail_ses_region,
                ses_access_key_id: a.mail_ses_access_key_id,
                ses_secret: secret(
                    "QUARK_MAIL_SES_SECRET_ACCESS_KEY",
                    a.mail_ses_secret_access_key,
                    a.mail_ses_secret_access_key_file.as_deref(),
                )?,
                ses_port: a.mail_ses_port,
                smtp_url: secret(
                    "QUARK_MAIL_SMTP_URL",
                    a.mail_smtp_url,
                    a.mail_smtp_url_file.as_deref(),
                )?,
                helo: a.mail_helo,
                dir: a.mail_dir,
            },
        )?;

        Ok(Config {
            data_dir: a.data_dir,
            listen,
            gateway_listen,
            public_gateway_listen,
            base_url,
            alias_urls,
            link_url,
            master_key,
            setup_token,
            log_format,
            cluster,
            namespace,
            api_internal_url: http_url("QUARK_API_INTERNAL_URL", &a.api_internal_url)?,
            storage_class: nonempty(a.storage_class),
            native_runtime_class: nonempty(a.native_runtime_class),
            gpu_resource,
            registry: RegistryConfig {
                push_host,
                pull_host,
                insecure,
            },
            gateway: GatewayConfig {
                private_url,
                tunnel_target: http_url("QUARK_GATEWAY_TUNNEL_TARGET", &a.gateway_tunnel_target)?,
                cloudflared_image,
                cloudflared_protocol,
                trusted_proxies,
                ports,
            },
            metrics: MetricsConfig {
                prometheus_url: nonempty(a.prometheus_url)
                    .map(|u| http_url("QUARK_PROMETHEUS_URL", &u))
                    .transpose()?,
                grafana_url: nonempty(a.grafana_url)
                    .map(|u| http_url("QUARK_GRAFANA_URL", &u))
                    .transpose()?,
                grafana_datasource_url: nonempty(a.grafana_datasource_url)
                    .map(|u| http_url("QUARK_GRAFANA_DATASOURCE_URL", &u))
                    .transpose()?,
                token: metrics_token,
            },
            mail,
        })
    }

    /// A configuration for tests: a fake cluster, the given data directory and setup token, and a
    /// fixed master key.
    pub fn for_tests(data_dir: &Path, setup_token: &str) -> Config {
        let args = Args::parse_from([
            "quark-server",
            // Each value is joined to its flag: a random token or a path may begin with a dash,
            // and on its own such a value is read as a flag nobody knows.
            &format!("--data-dir={}", data_dir.display()),
            "--listen=127.0.0.1:0",
            "--cluster=fake",
            // 32 bytes of 0x2a.
            "--master-key=KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=",
            &format!("--setup-token={setup_token}"),
        ]);
        match Config::from_args(args) {
            Ok(c) => c,
            Err(e) => panic!("the test configuration is invalid: {e}"),
        }
    }

    /// `path` at the address links lead to, for links people open: an invite, a job's page, the
    /// page that signs a command-line client in.
    pub fn link(&self, path: &str) -> String {
        let to = self.link_url.as_ref().unwrap_or(&self.base_url);
        format!("{}{}", to.as_str().trim_end_matches('/'), path)
    }

    /// Every address the dashboard and API answer at: `base_url`, then the aliases.
    pub fn addresses(&self) -> impl Iterator<Item = &Url> {
        std::iter::once(&self.base_url).chain(&self.alias_urls)
    }

    /// Where Grafana reaches this API for its data source. A Grafana beside the server reaches
    /// it over loopback: a pod's own Service address does not lead back to it on every cluster.
    pub fn grafana_datasource_url(&self) -> &Url {
        self.metrics
            .grafana_datasource_url
            .as_ref()
            .unwrap_or(&self.api_internal_url)
    }
}

/// The email variables, as given.
struct MailArgs {
    from: Option<String>,
    ses_region: Option<String>,
    ses_access_key_id: Option<String>,
    ses_secret: Option<Secret>,
    ses_port: Option<String>,
    smtp_url: Option<Secret>,
    helo: Option<String>,
    dir: Option<PathBuf>,
}

/// Email from the environment: nothing, or a from address and exactly one way to send. A
/// half-configured environment is an error naming the variable to fix.
fn mail_config(base_url: &Url, a: MailArgs) -> Result<Option<MailConfig>, ConfigError> {
    use quark_mail::Provider;
    const ONE_WAY: &str = "Set one way to send: Amazon SES (QUARK_MAIL_SES_*), QUARK_MAIL_SMTP_URL or QUARK_MAIL_DIR.";
    let from = nonempty(a.from);
    let region = nonempty(a.ses_region);
    let key_id = nonempty(a.ses_access_key_id);
    let port = nonempty(a.ses_port);
    let helo = nonempty(a.helo);
    let dir = nonempty_path(a.dir);
    let ses = region.is_some() || key_id.is_some() || a.ses_secret.is_some() || port.is_some();
    let smtp = a.smtp_url.is_some();
    let ways = [ses, smtp, dir.is_some()].iter().filter(|w| **w).count();
    if ways == 0 {
        if from.is_some() {
            return Err(bad(
                "QUARK_MAIL_FROM",
                format!("is set, but no way to send is. {ONE_WAY}"),
            ));
        }
        if helo.is_some() {
            return Err(bad(
                "QUARK_MAIL_HELO",
                format!("is set, but no way to send is. {ONE_WAY}"),
            ));
        }
        return Ok(None);
    }
    if ways > 1 {
        let variable = if dir.is_some() {
            "QUARK_MAIL_DIR"
        } else {
            "QUARK_MAIL_SMTP_URL"
        };
        return Err(bad(
            variable,
            format!("is set along with another way to send. {ONE_WAY}"),
        ));
    }
    let from = from.ok_or_else(|| {
        bad("QUARK_MAIL_FROM", "is required to send email: the address mail comes from, like Quark <noreply@example.com>.")
    })?;
    quark_mail::parse_from(&from).map_err(|e| bad("QUARK_MAIL_FROM", e.to_string()))?;
    let provider = if ses {
        let region = region.ok_or_else(|| {
            bad(
                "QUARK_MAIL_SES_REGION",
                "is required for Amazon SES: the region of the verified identity, like eu-west-1.",
            )
        })?;
        if !quark_mail::SES_REGIONS.contains(&region.as_str()) {
            return Err(bad(
                "QUARK_MAIL_SES_REGION",
                format!("\"{region}\" is not an AWS region with an SES SMTP endpoint."),
            ));
        }
        let access_key_id = key_id.ok_or_else(|| {
            bad(
                "QUARK_MAIL_SES_ACCESS_KEY_ID",
                "is required for Amazon SES: the IAM user's access key ID.",
            )
        })?;
        if !valid_access_key_id(&access_key_id) {
            return Err(bad(
                "QUARK_MAIL_SES_ACCESS_KEY_ID",
                "does not look like an access key ID: 16 to 128 letters and digits, like AKIAIOSFODNN7EXAMPLE.",
            ));
        }
        let secret = a.ses_secret.ok_or_else(|| bad("QUARK_MAIL_SES_SECRET_ACCESS_KEY", "is required for Amazon SES: set QUARK_MAIL_SES_SECRET_ACCESS_KEY_FILE to a file holding the IAM user's secret access key."))?;
        let port = match port.as_deref() {
            None | Some("465") => 465,
            Some("587") => 587,
            Some(other) => {
                return Err(bad(
                    "QUARK_MAIL_SES_PORT",
                    format!("\"{other}\" is not 465 (TLS) or 587 (STARTTLS)."),
                ));
            }
        };
        Provider::Ses {
            region,
            access_key_id,
            secret_access_key: quark_mail::Secret::new(secret.expose()),
            port,
        }
    } else if let Some(url) = a.smtp_url {
        Provider::SmtpUrl(quark_mail::Secret::new(url.expose()))
    } else {
        Provider::File(dir.unwrap_or_default())
    };
    let helo = quark_mail::hello_name(base_url.as_str(), helo.as_deref());
    // Build it once, so a URL that cannot be used fails now and not at the first send.
    quark_mail::Mailer::new(&provider, &from, helo.clone()).map_err(|e| {
        let variable = match provider {
            Provider::SmtpUrl(_) => "QUARK_MAIL_SMTP_URL",
            Provider::File(_) => "QUARK_MAIL_DIR",
            _ => "QUARK_MAIL_SES_REGION",
        };
        bad(variable, e.to_string())
    })?;
    Ok(Some(MailConfig {
        from,
        provider,
        helo,
    }))
}

/// An AWS access key ID: letters and digits, 16 to 128 of them.
pub fn valid_access_key_id(id: &str) -> bool {
    (16..=128).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric())
}

fn nonempty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn nonempty_path(v: Option<PathBuf>) -> Option<PathBuf> {
    v.filter(|p| !p.as_os_str().is_empty())
}

/// A secret from its variable or from the file its `_FILE` variant names, never both.
fn secret(
    variable: &'static str,
    value: Option<String>,
    file: Option<&Path>,
) -> Result<Option<Secret>, ConfigError> {
    let value = nonempty(value);
    let file = file.filter(|p| !p.as_os_str().is_empty());
    match (value, file) {
        (Some(_), Some(_)) => Err(bad(
            variable,
            format!("is set both directly and through {variable}_FILE; set only one."),
        )),
        (Some(v), None) => Ok(Some(Secret(v))),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                bad(
                    variable,
                    format!(
                        "cannot read the file {} named by {variable}_FILE: {e}.",
                        path.display()
                    ),
                )
            })?;
            let text = text.trim().to_string();
            if text.is_empty() {
                return Err(bad(
                    variable,
                    format!(
                        "the file {} named by {variable}_FILE is empty.",
                        path.display()
                    ),
                ));
            }
            Ok(Some(Secret(text)))
        }
        (None, None) => Ok(None),
    }
}

fn master_key(s: Option<Secret>) -> Result<MasterKey, ConfigError> {
    const HOW: &str = "Generate one with: openssl rand -base64 32";
    let s = s.ok_or_else(|| {
        bad(
            "QUARK_MASTER_KEY",
            format!("is required: 32 random bytes in base64. It encrypts secrets at rest. {HOW}"),
        )
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(s.expose())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(s.expose()))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.expose()))
        .map_err(|_| bad("QUARK_MASTER_KEY", format!("is not valid base64. {HOW}")))?;
    let key: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
        bad(
            "QUARK_MASTER_KEY",
            format!(
                "must decode to exactly 32 bytes, not {}. {HOW}",
                bytes.len()
            ),
        )
    })?;
    Ok(MasterKey(key))
}

fn addr(variable: &'static str, s: &str) -> Result<SocketAddr, ConfigError> {
    s.trim().parse().map_err(|_| {
        bad(
            variable,
            format!("\"{s}\" is not an address to listen on, like 0.0.0.0:8080."),
        )
    })
}

fn http_url(variable: &'static str, s: &str) -> Result<Url, ConfigError> {
    let url =
        Url::parse(s.trim()).map_err(|e| bad(variable, format!("\"{s}\" is not a URL ({e}).")))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(bad(
            variable,
            format!("\"{s}\" must be an http:// or https:// URL with a host."),
        ));
    }
    Ok(url)
}

/// An address people open the dashboard at: the root of a host, with nothing after it.
fn base_url(variable: &'static str, s: &str) -> Result<Url, ConfigError> {
    let mut url = http_url(variable, s)?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err(bad(
            variable,
            "must not have a query or a fragment: give the address people open, like https://quark.example.com.",
        ));
    }
    if url.path() != "/" {
        return Err(bad(
            variable,
            "must be the root of a host, like https://quark.example.com: Quark does not run under a sub-path.",
        ));
    }
    url.set_path("");
    Ok(url)
}

/// `QUARK_ALIAS_URLS`: addresses like `QUARK_BASE_URL`, separated by commas. Naming the base
/// address again, or an alias twice, changes nothing and is left out.
fn alias_urls(s: &str, base: &Url) -> Result<Vec<Url>, ConfigError> {
    let mut out: Vec<Url> = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let url = base_url("QUARK_ALIAS_URLS", part)?;
        if url != *base && !out.contains(&url) {
            out.push(url);
        }
    }
    Ok(out)
}

/// `QUARK_LINK_URL`: one of the addresses Quark answers at, so a link it hands out leads back
/// to it.
fn link_url(s: &str, base: &Url, aliases: &[Url]) -> Result<Option<Url>, ConfigError> {
    if s.trim().is_empty() {
        return Ok(None);
    }
    let url = base_url("QUARK_LINK_URL", s)?;
    if url == *base {
        return Ok(None);
    }
    if !aliases.contains(&url) {
        return Err(bad(
            "QUARK_LINK_URL",
            format!(
                "\"{}\" is not an address Quark answers at: use QUARK_BASE_URL or one of QUARK_ALIAS_URLS.",
                s.trim()
            ),
        ));
    }
    Ok(Some(url))
}

/// `host[:port]` of a URL, the way Docker names a registry.
fn host_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or("localhost");
    match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    }
}

fn host(variable: &'static str, s: &str) -> Result<String, ConfigError> {
    let parsed = Url::parse(&format!("http://{s}"));
    match parsed {
        Ok(u) if u.path() == "/" && u.query().is_none() && u.host_str().is_some() => {
            Ok(host_of(&u))
        }
        _ => Err(bad(
            variable,
            format!(
                "\"{s}\" is not a host, like registry.example.com or localhost:30500 (no scheme, no path)."
            ),
        )),
    }
}

fn boolean(variable: &'static str, s: &str) -> Result<bool, ConfigError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" | "" => Ok(false),
        other => Err(bad(variable, format!("\"{other}\" is not true or false."))),
    }
}

fn private_url(s: &str) -> Result<String, ConfigError> {
    if !s.contains("{label}") {
        return Err(bad(
            "QUARK_GATEWAY_PRIVATE_URL",
            "must contain {label}, which stands for <service>-<owner>, like https://{label}.apps.example.com.",
        ));
    }
    http_url(
        "QUARK_GATEWAY_PRIVATE_URL",
        &s.replace("{label}", "demo-ada"),
    )?;
    Ok(s.trim_end_matches('/').to_string())
}

fn is_dns_label(s: &str) -> bool {
    s.len() <= 63
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=";

    fn parse(extra: &[&str]) -> Result<Config, ConfigError> {
        let mut args = vec!["quark-server", "--master-key", KEY];
        args.extend_from_slice(extra);
        Config::from_args(Args::try_parse_from(args).unwrap())
    }

    #[test]
    fn the_test_configuration_takes_values_that_begin_with_a_dash() {
        // Random tokens come from an alphabet that has a dash in it, so one in sixty-four begins
        // with one. Passed as a word of its own it was read as a flag, and the refusal ended the
        // whole test run it happened in.
        let c = Config::for_tests(Path::new("-data"), "-Qz9_0123456789abcdefghij");
        assert_eq!(
            c.setup_token.as_ref().map(Secret::expose),
            Some("-Qz9_0123456789abcdefghij")
        );
        assert_eq!(c.data_dir, PathBuf::from("-data"));
        assert_eq!(c.cluster, ClusterMode::Fake);
    }

    #[test]
    fn more_addresses_than_one() {
        let c = parse(&[]).unwrap();
        assert!(c.alias_urls.is_empty());
        assert_eq!(c.link_url, None);
        assert_eq!(c.addresses().count(), 1);

        let c = parse(&[
            "--base-url",
            "https://quark.example.com",
            "--alias-urls",
            " https://quark.example.org , http://quark.example.net:8080/,https://quark.example.com,https://quark.example.org",
        ])
        .unwrap();
        // The base address again and a repeated alias are left out.
        let aliases: Vec<&str> = c.alias_urls.iter().map(Url::as_str).collect();
        assert_eq!(
            aliases,
            [
                "https://quark.example.org/",
                "http://quark.example.net:8080/"
            ]
        );
        assert_eq!(c.addresses().count(), 3);
        assert_eq!(c.addresses().next(), Some(&c.base_url));
        // Links lead to the base address until told otherwise.
        assert_eq!(c.link("/invite/x"), "https://quark.example.com/invite/x");

        let c = parse(&[
            "--base-url",
            "https://quark.example.com",
            "--alias-urls",
            "https://quark.example.org",
            "--link-url",
            "https://quark.example.org/",
        ])
        .unwrap();
        assert_eq!(c.link("/invite/x"), "https://quark.example.org/invite/x");
        assert_eq!(c.base_url.as_str(), "https://quark.example.com/");
        // Naming the base address is the default, said aloud.
        let c = parse(&[
            "--base-url",
            "https://quark.example.com",
            "--link-url",
            "https://quark.example.com",
        ])
        .unwrap();
        assert_eq!(c.link_url, None);

        // An alias is an address like the base one; a link leads only where Quark answers.
        assert_eq!(
            variable_of(&["--alias-urls", "https://quark.example.org/app"]),
            "QUARK_ALIAS_URLS"
        );
        assert_eq!(
            variable_of(&["--alias-urls", "quark.example.org"]),
            "QUARK_ALIAS_URLS"
        );
        assert_eq!(
            variable_of(&["--link-url", "https://elsewhere.example.org"]),
            "QUARK_LINK_URL"
        );
        assert_eq!(
            variable_of(&["--link-url", "https://quark.example.org?x=1"]),
            "QUARK_LINK_URL"
        );
    }

    #[test]
    fn defaults() {
        let c = parse(&[]).unwrap();
        assert_eq!(c.data_dir, PathBuf::from("/var/lib/quark"));
        assert_eq!(c.listen.to_string(), "0.0.0.0:8080");
        assert_eq!(c.gateway_listen.port(), 8081);
        assert_eq!(c.public_gateway_listen.port(), 8082);
        assert_eq!(c.base_url.as_str(), "http://localhost:8080/");
        assert_eq!(c.link("/invite/x"), "http://localhost:8080/invite/x");
        assert_eq!(c.master_key.0, [42u8; 32]);
        assert_eq!(c.setup_token, None);
        assert_eq!(c.log_format, LogFormat::Text);
        assert_eq!(c.cluster, ClusterMode::InCluster);
        assert_eq!(c.namespace, "quark");
        assert_eq!(c.gpu_resource, "nvidia.com/gpu");
        assert_eq!(c.registry.push_host, "localhost:8080");
        assert_eq!(c.registry.pull_host, "localhost:8080");
        assert!(!c.registry.insecure);
        assert_eq!(c.gateway.private_url, None);
        assert_eq!(c.gateway.cloudflared_image, DEFAULT_CLOUDFLARED_IMAGE);
        assert_eq!(c.metrics.prometheus_url, None);
        assert_eq!(c.grafana_datasource_url(), &c.api_internal_url);
        assert!(
            !format!("{c:?}").contains(KEY),
            "debug output hides the key"
        );
    }

    #[test]
    fn everything_set() {
        let c = parse(&[
            "--base-url",
            "https://quark.example.com/",
            "--registry-pull-host",
            "localhost:30500",
            "--registry-insecure",
            "true",
            "--cluster",
            "kubeconfig",
            "--kubeconfig",
            "/tmp/kc",
            "--kube-context",
            "kind-quark",
            "--gateway-private-url",
            "https://{label}.apps.example.com",
            "--prometheus-url",
            "http://127.0.0.1:9090",
            "--grafana-datasource-url",
            "http://127.0.0.1:8080",
            "--log-format",
            "json",
        ])
        .unwrap();
        assert_eq!(c.link("/device"), "https://quark.example.com/device");
        assert_eq!(c.registry.push_host, "quark.example.com");
        assert_eq!(c.registry.pull_host, "localhost:30500");
        assert!(c.registry.insecure);
        assert_eq!(
            c.cluster,
            ClusterMode::Kubeconfig {
                path: "/tmp/kc".into(),
                context: "kind-quark".into()
            }
        );
        assert_eq!(
            c.gateway.private_url.as_deref(),
            Some("https://{label}.apps.example.com")
        );
        assert_eq!(c.log_format, LogFormat::Json);
        assert_eq!(
            c.grafana_datasource_url().as_str(),
            "http://127.0.0.1:8080/"
        );
        assert_ne!(c.grafana_datasource_url(), &c.api_internal_url);
    }

    fn variable_of(extra: &[&str]) -> &'static str {
        parse(extra).unwrap_err().variable
    }

    #[test]
    fn errors_name_the_variable() {
        let e = Config::from_args(Args::try_parse_from(["quark-server"]).unwrap()).unwrap_err();
        assert_eq!(e.variable, "QUARK_MASTER_KEY");
        assert!(e.to_string().contains("openssl rand -base64 32"), "{e}");

        assert_eq!(
            Config::from_args(
                Args::try_parse_from(["quark-server", "--master-key", "c2hvcnQ="]).unwrap()
            )
            .unwrap_err()
            .variable,
            "QUARK_MASTER_KEY"
        );
        assert_eq!(variable_of(&["--listen", "nowhere"]), "QUARK_LISTEN");
        assert_eq!(variable_of(&["--base-url", "ftp://x"]), "QUARK_BASE_URL");
        assert_eq!(
            variable_of(&["--base-url", "https://x.example.com/quark"]),
            "QUARK_BASE_URL"
        );
        assert_eq!(variable_of(&["--log-format", "xml"]), "QUARK_LOG_FORMAT");
        assert_eq!(variable_of(&["--cluster", "magic"]), "QUARK_CLUSTER");
        assert_eq!(
            variable_of(&["--cluster", "kubeconfig"]),
            "QUARK_KUBECONFIG"
        );
        assert_eq!(
            variable_of(&["--cluster", "kubeconfig", "--kubeconfig", "/tmp/kc"]),
            "QUARK_KUBE_CONTEXT"
        );
        assert_eq!(variable_of(&["--namespace", "Quark"]), "QUARK_NAMESPACE");
        assert_eq!(
            variable_of(&["--gpu-resource", "gpu"]),
            "QUARK_GPU_RESOURCE"
        );
        assert_eq!(
            variable_of(&["--registry-push-host", "https://r.example.com/x"]),
            "QUARK_REGISTRY_PUSH_HOST"
        );
        assert_eq!(
            variable_of(&["--registry-insecure", "maybe"]),
            "QUARK_REGISTRY_INSECURE"
        );
        assert_eq!(
            variable_of(&["--gateway-private-url", "https://apps.example.com"]),
            "QUARK_GATEWAY_PRIVATE_URL"
        );
        assert_eq!(
            variable_of(&["--prometheus-url", "localhost:9090"]),
            "QUARK_PROMETHEUS_URL"
        );
        assert_eq!(
            variable_of(&["--grafana-datasource-url", "127.0.0.1:8080"]),
            "QUARK_GRAFANA_DATASOURCE_URL"
        );
        assert_eq!(
            variable_of(&["--setup-token", "short"]),
            "QUARK_SETUP_TOKEN"
        );
        assert_eq!(
            variable_of(&["--metrics-token", "short"]),
            "QUARK_METRICS_TOKEN"
        );
        assert_eq!(
            variable_of(&["--cloudflared-protocol", "udp"]),
            "QUARK_CLOUDFLARED_PROTOCOL"
        );
        assert_eq!(
            variable_of(&["--trusted-proxies", "10.0.0.0/33"]),
            "QUARK_TRUSTED_PROXIES"
        );
        assert_eq!(
            variable_of(&["--trusted-proxies", "proxy.example.com"]),
            "QUARK_TRUSTED_PROXIES"
        );
        for bad in [
            "31000",
            "31099-31000",
            "0-10",
            "x-y",
            "30000-31500",
            "8000-8100",
        ] {
            assert_eq!(
                variable_of(&["--gateway-ports", bad]),
                "QUARK_GATEWAY_PORTS",
                "{bad}"
            );
        }
    }

    #[test]
    fn gateway_ports_are_a_range() {
        let c = parse(&["--gateway-ports", " 31000-31099 "]).unwrap();
        let r = c.gateway.ports.unwrap();
        assert_eq!((r.first, r.last, r.len()), (31000, 31099, 100));
        assert!(r.contains(31000) && r.contains(31099) && !r.contains(31100));
        assert_eq!(r.to_string(), "31000-31099");
        assert_eq!(parse(&[]).unwrap().gateway.ports, None);
        // A range may not take the server's own ports.
        let e = parse(&["--gateway-ports", "8080-8090"]).unwrap_err();
        assert!(e.to_string().contains("QUARK_LISTEN"), "{e}");
    }

    #[test]
    fn trusted_proxies_are_ranges() {
        let c = parse(&["--trusted-proxies", "10.0.0.0/8, 192.0.2.7,fd00::/8"]).unwrap();
        let t = &c.gateway.trusted_proxies;
        assert_eq!(t.len(), 3);
        let has = |ip: &str| t.iter().any(|r| r.contains(ip.parse().unwrap()));
        assert!(has("10.42.0.9"));
        assert!(has("::ffff:10.1.2.3"), "IPv4 written as IPv6");
        assert!(has("192.0.2.7"));
        assert!(!has("192.0.2.8"));
        assert!(has("fd12::1"));
        assert!(!has("11.0.0.1"));
        assert_eq!(c.gateway.cloudflared_protocol, "auto");
        assert!(parse(&[]).unwrap().gateway.trusted_proxies.is_empty());
        let all: Cidr = "0.0.0.0/0".parse().unwrap();
        assert!(all.contains("203.0.113.1".parse().unwrap()));
    }

    #[test]
    fn secrets_come_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        std::fs::write(&key, format!("{KEY}\n")).unwrap();
        let token = dir.path().join("token");
        std::fs::write(&token, "a-setup-token-of-some-length\n").unwrap();
        let c = Config::from_args(
            Args::try_parse_from([
                "quark-server",
                "--master-key-file",
                key.to_str().unwrap(),
                "--setup-token-file",
                token.to_str().unwrap(),
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(c.master_key.0, [42u8; 32]);
        assert_eq!(
            c.setup_token.as_ref().map(Secret::expose),
            Some("a-setup-token-of-some-length")
        );

        let e = Config::from_args(
            Args::try_parse_from([
                "quark-server",
                "--master-key",
                KEY,
                "--master-key-file",
                key.to_str().unwrap(),
            ])
            .unwrap(),
        )
        .unwrap_err();
        assert_eq!(e.variable, "QUARK_MASTER_KEY");
        assert!(e.message.contains("only one"));

        let e = Config::from_args(
            Args::try_parse_from(["quark-server", "--master-key-file", "/nonexistent/key"])
                .unwrap(),
        )
        .unwrap_err();
        assert!(e.message.contains("QUARK_MASTER_KEY_FILE"), "{e}");
    }

    #[test]
    fn email_is_off_unless_configured() {
        assert!(parse(&[]).unwrap().mail.is_none());
    }

    #[test]
    fn email_through_ses_smtp_or_files() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("ses");
        std::fs::write(&secret, "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n").unwrap();
        let c = parse(&[
            "--base-url",
            "https://quark.example.com/",
            "--mail-from",
            "Quark <noreply@example.com>",
            "--mail-ses-region",
            "eu-west-1",
            "--mail-ses-access-key-id",
            "AKIAIOSFODNN7EXAMPLE",
            "--mail-ses-secret-access-key-file",
            secret.to_str().unwrap(),
        ])
        .unwrap();
        let mail = c.mail.as_ref().unwrap();
        assert_eq!(mail.from, "Quark <noreply@example.com>");
        assert_eq!(mail.helo.as_deref(), Some("quark.example.com"));
        match &mail.provider {
            quark_mail::Provider::Ses {
                region,
                port,
                secret_access_key,
                ..
            } => {
                assert_eq!((region.as_str(), *port), ("eu-west-1", 465));
                assert_eq!(
                    secret_access_key.expose(),
                    "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(
            !format!("{c:?}").contains("EXAMPLEKEY"),
            "debug output hides the secret"
        );

        let c = parse(&[
            "--mail-from",
            "noreply@example.com",
            "--mail-smtp-url",
            "smtps://quark:pa%40ss@smtp.example.com",
            "--mail-helo",
            "mail.example.com",
        ])
        .unwrap();
        assert_eq!(
            c.mail.as_ref().unwrap().helo.as_deref(),
            Some("mail.example.com")
        );
        assert!(!format!("{c:?}").contains("pa%40ss"));

        let c = parse(&[
            "--mail-from",
            "noreply@example.com",
            "--mail-dir",
            dir.path().to_str().unwrap(),
        ])
        .unwrap();
        assert!(matches!(
            c.mail.unwrap().provider,
            quark_mail::Provider::File(_)
        ));
    }

    #[test]
    fn half_configured_email_names_the_variable() {
        const FROM: [&str; 2] = ["--mail-from", "Quark <noreply@example.com>"];
        let ses = |extra: &[&'static str]| {
            let mut a = vec![
                "--mail-from",
                "noreply@example.com",
                "--mail-ses-region",
                "eu-west-1",
                "--mail-ses-access-key-id",
                "AKIAIOSFODNN7EXAMPLE",
                "--mail-ses-secret-access-key",
                "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            ];
            a.extend_from_slice(extra);
            a
        };
        assert!(parse(&ses(&[])).is_ok());
        assert!(parse(&ses(&["--mail-ses-port", "587"])).is_ok());
        assert_eq!(variable_of(&FROM), "QUARK_MAIL_FROM");
        assert_eq!(
            variable_of(&["--mail-helo", "mail.example.com"]),
            "QUARK_MAIL_HELO"
        );
        assert_eq!(variable_of(&["--mail-dir", "/tmp/mail"]), "QUARK_MAIL_FROM");
        assert_eq!(
            variable_of(&["--mail-from", "nobody", "--mail-dir", "/tmp/mail"]),
            "QUARK_MAIL_FROM"
        );
        assert_eq!(
            variable_of(&["--mail-ses-region", "eu-west-1"]),
            "QUARK_MAIL_FROM"
        );
        assert_eq!(
            variable_of(&[
                FROM[0],
                FROM[1],
                "--mail-ses-access-key-id",
                "AKIAIOSFODNN7EXAMPLE"
            ]),
            "QUARK_MAIL_SES_REGION"
        );
        assert_eq!(
            variable_of(&[FROM[0], FROM[1], "--mail-ses-region", "mars-1"]),
            "QUARK_MAIL_SES_REGION"
        );
        assert_eq!(
            variable_of(&[FROM[0], FROM[1], "--mail-ses-region", "eu-west-1"]),
            "QUARK_MAIL_SES_ACCESS_KEY_ID"
        );
        assert_eq!(
            variable_of(&[
                FROM[0],
                FROM[1],
                "--mail-ses-region",
                "eu-west-1",
                "--mail-ses-access-key-id",
                "short"
            ]),
            "QUARK_MAIL_SES_ACCESS_KEY_ID"
        );
        assert_eq!(
            variable_of(&[
                FROM[0],
                FROM[1],
                "--mail-ses-region",
                "eu-west-1",
                "--mail-ses-access-key-id",
                "AKIAIOSFODNN7EXAMPLE"
            ]),
            "QUARK_MAIL_SES_SECRET_ACCESS_KEY"
        );
        assert_eq!(
            variable_of(&ses(&["--mail-ses-port", "25"])),
            "QUARK_MAIL_SES_PORT"
        );
        assert_eq!(
            variable_of(&ses(&["--mail-dir", "/tmp/mail"])),
            "QUARK_MAIL_DIR"
        );
        assert_eq!(
            variable_of(&[
                FROM[0],
                FROM[1],
                "--mail-smtp-url",
                "http://smtp.example.com"
            ]),
            "QUARK_MAIL_SMTP_URL"
        );
        let e = parse(&[
            FROM[0],
            FROM[1],
            "--mail-smtp-url",
            "smtp://quark:hunter22@/",
        ])
        .unwrap_err();
        assert_eq!(e.variable, "QUARK_MAIL_SMTP_URL");
        assert!(!e.to_string().contains("hunter22"), "{e}");
    }
}
