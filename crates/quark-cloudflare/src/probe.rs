//! Asking a domain whether it leads to this Quark.
//!
//! The probe makes up a name under the domain (`<random label>.<domain>`), so it exercises the
//! wildcard and no cached answer for a real name, and asks it for
//! `/_quark/probe?nonce=<fresh nonce>`. Only Quark's public gateway can answer with the keyed
//! digest of that nonce, so the answer proves which gateway the domain leads to.
//!
//! The probe goes to the internet on behalf of whoever set up the integration, so it is careful
//! where it sends a request: it resolves the name itself and refuses private, loopback,
//! link-local and other internal addresses, connects only to the address it checked, follows no
//! redirect and gives up after a short timeout.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use rand::Rng;
use rand::distr::Alphanumeric;

/// The path the gateway answers probes on.
pub const PROBE_PATH: &str = "/_quark/probe";

/// How the probe reaches names. The defaults are for production; tests point it at a local
/// stand-in.
#[derive(Clone, Debug)]
pub struct ProbeSettings {
    /// `https`, or `http` for a local stand-in.
    pub scheme: String,
    /// The port to ask on. The scheme's own when `None`.
    pub port: Option<u16>,
    /// Use these addresses instead of resolving the name.
    pub resolve: Option<Vec<IpAddr>>,
    /// Allow internal addresses. Only for tests against a local stand-in.
    pub allow_internal: bool,
    /// How long to wait for the whole answer.
    pub timeout: Duration,
}

impl Default for ProbeSettings {
    fn default() -> Self {
        ProbeSettings {
            scheme: "https".into(),
            port: None,
            resolve: None,
            allow_internal: false,
            timeout: Duration::from_secs(8),
        }
    }
}

/// What the probe found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// This Quark's public gateway answered.
    Ours { hostname: String },
    /// Something answered, but not this Quark: another server, or the edge with an error. The
    /// message says what answered and what to check.
    Wrong { hostname: String, message: String },
    /// The probe could not ask at all: no DNS answer, a timeout, a TLS failure, or an address it
    /// will not send to. Nothing is known about the route. The message says what happened.
    Unknown { hostname: String, message: String },
}

impl ProbeOutcome {
    /// The name the probe asked.
    pub fn hostname(&self) -> &str {
        match self {
            ProbeOutcome::Ours { hostname }
            | ProbeOutcome::Wrong { hostname, .. }
            | ProbeOutcome::Unknown { hostname, .. } => hostname,
        }
    }
}

/// Whether `ip` is an address the probe never sends to: unspecified, loopback, private,
/// link-local, shared (carrier-grade NAT), multicast, broadcast, documentation, benchmarking and
/// protocol-assignment ranges, a unique or site-local IPv6 address, or an IPv6 address that only
/// wraps an IPv4 one (NAT64, 6to4, Teredo, IPv4-compatible), which could lead back inside. An
/// IPv4 address written as IPv6 counts as the IPv4 address.
pub fn is_internal(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
                // 100.64.0.0/10, shared address space.
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                // 192.0.0.0/24, protocol assignments.
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                // 198.18.0.0/15, benchmarking between networks.
                || (o[0] == 198 && (o[1] & 0xfe) == 18)
                // 0.0.0.0/8 and 240.0.0.0/4.
                || o[0] == 0
                || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                // ::/96, IPv4-compatible addresses, long deprecated.
                || s[..6].iter().all(|x| *x == 0)
                // fc00::/7, unique local.
                || (s[0] & 0xfe00) == 0xfc00
                // fe80::/10, link-local, and fec0::/10, site-local.
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xffc0) == 0xfec0
                // 64:ff9b::/96 and 64:ff9b:1::/48, NAT64: an IPv4 address behind a translator.
                || (s[0] == 0x0064 && s[1] == 0xff9b)
                // 100::/64, discard only.
                || (s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0)
                // 2001::/32, Teredo, and 2002::/16, 6to4: both wrap an IPv4 address.
                || (s[0] == 0x2001 && s[1] == 0)
                || s[0] == 0x2002
                // 2001:db8::/32, documentation.
                || (s[0] == 0x2001 && s[1] == 0x0db8)
        }
    }
}

/// The most of an answer the probe reads. The digest it looks for is far shorter; whatever
/// answers with more is not this Quark, and is not read to its end.
const MAX_ANSWER: usize = 4096;

fn random(n: usize) -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(n)
        .map(char::from)
        .collect()
}

/// Asks a made-up name under `domain` for the probe and checks the answer with `expected`,
/// which gives the digest this Quark's gateway would answer for a nonce.
pub async fn probe(
    settings: &ProbeSettings,
    domain: &str,
    expected: &(dyn Fn(&str) -> String + Send + Sync),
) -> ProbeOutcome {
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    let hostname = format!("quark-probe-{}.{domain}", random(10).to_ascii_lowercase());
    let unknown = |message: String| ProbeOutcome::Unknown {
        hostname: hostname.clone(),
        message,
    };
    let port = settings
        .port
        .unwrap_or(if settings.scheme == "http" { 80 } else { 443 });

    let addrs: Vec<IpAddr> = match &settings.resolve {
        Some(a) => a.clone(),
        None => {
            let lookup = tokio::net::lookup_host((hostname.as_str(), port));
            match tokio::time::timeout(settings.timeout, lookup).await {
                Ok(Ok(found)) => found.map(|a| a.ip()).collect(),
                Ok(Err(e)) => {
                    return unknown(format!(
                        "The name {hostname} has no address ({e}), so the probe could not ask it. Check that a wildcard record for *.{domain} exists."
                    ));
                }
                Err(_) => {
                    return unknown(format!(
                        "Looking up {hostname} took too long, so the probe could not ask it."
                    ));
                }
            }
        }
    };
    if addrs.is_empty() {
        return unknown(format!(
            "The name {hostname} has no address, so the probe could not ask it. Check that a wildcard record for *.{domain} exists."
        ));
    }
    if !settings.allow_internal
        && let Some(ip) = addrs.iter().find(|ip| is_internal(**ip))
    {
        return unknown(format!(
            "The name {hostname} resolves to {ip}, an internal address the probe does not send to, so whether the domain leads to this Quark from the internet is not known."
        ));
    }

    // reqwest is built without a bundled provider and panics without one; say so instead.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        return unknown(
            "The probe could not start: no TLS crypto provider is installed.".to_string(),
        );
    }
    let pinned: Vec<SocketAddr> = addrs.iter().map(|ip| SocketAddr::new(*ip, port)).collect();
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(settings.timeout)
        .connect_timeout(settings.timeout)
        .no_proxy()
        .resolve_to_addrs(&hostname, &pinned)
        .build()
    {
        Ok(c) => c,
        Err(e) => return unknown(format!("The probe could not start: {e}.")),
    };
    let nonce = random(32);
    let url = format!(
        "{}://{hostname}:{port}{PROBE_PATH}?nonce={nonce}",
        settings.scheme
    );
    let response = match client.get(&url).send().await {
        Ok(r) => r,
        Err(e) => {
            let what = if e.is_timeout() {
                "did not answer in time".to_string()
            } else if e.is_connect() {
                format!("could not be reached ({})", root_cause(&e))
            } else {
                format!("failed ({})", root_cause(&e))
            };
            return unknown(format!("Asking {hostname} {what}."));
        }
    };
    let status = response.status();
    if status.is_redirection() {
        let to = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("somewhere else")
            .to_string();
        return ProbeOutcome::Wrong {
            hostname,
            message: format!(
                "{} sent the probe to {to} instead of answering, so the domain does not lead to this Quark's public gateway.",
                url_host(&url)
            ),
        };
    }
    if !status.is_success() {
        return ProbeOutcome::Wrong {
            hostname: hostname.clone(),
            message: format!(
                "Asking {hostname} returned HTTP {status}, not this Quark's answer. Check that every name under {domain} leads to the public gateway."
            ),
        };
    }
    let mut response = response;
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_ANSWER {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => return unknown(format!("Reading the answer from {hostname} failed: {e}.")),
        }
    }
    let ours = body.len() <= MAX_ANSWER
        && std::str::from_utf8(&body).is_ok_and(|b| b.trim() == expected(&nonce));
    if ours {
        ProbeOutcome::Ours { hostname }
    } else {
        ProbeOutcome::Wrong {
            hostname: hostname.clone(),
            message: format!(
                "Something other than this Quark answered {hostname}. Check that every name under {domain} leads to this Quark's public gateway and not to another server."
            ),
        }
    }
}

fn url_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

fn root_cause(e: &(dyn std::error::Error + 'static)) -> String {
    let mut cur = e;
    while let Some(next) = cur.source() {
        cur = next;
    }
    cur.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_addresses_are_refused() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "224.0.0.1",
            "192.0.0.8",
            "198.18.0.1",
            "198.19.255.254",
            "::10.0.0.1",
            "fec0::1",
            "64:ff9b::a00:1",
            "64:ff9b:1::1",
            "100::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2002:a00:1::1",
        ] {
            assert!(is_internal(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "104.16.0.1",
            "198.17.0.1",
            "198.20.0.1",
            "192.0.1.1",
            "2606:4700::1",
            "2001:4860:4860::8888",
        ] {
            assert!(!is_internal(ip.parse().unwrap()), "{ip}");
        }
    }
}
