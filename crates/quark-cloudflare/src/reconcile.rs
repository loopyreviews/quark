//! Making Cloudflare match what Quark publishes.
//!
//! One proxied wildcard CNAME `*.<domain>` and one wildcard ingress rule send every hostname
//! under the domain to the public gateway, which then routes by `Host`. Publishing a service
//! named under the domain therefore needs no Cloudflare call at all. Hostnames outside the
//! wildcard (a custom hostname elsewhere in the zone, the domain itself, or a name two labels
//! deep) get their own record and rule. The ingress always ends with a catch-all: the one the
//! tunnel already had, or a 404.
//!
//! Quark marks every DNS record it creates with a comment naming the tunnel, and only ever
//! changes or deletes records that carry exactly that comment. Records anyone else made are
//! reported, never touched. On the tunnel, a rule is Quark's when it sends its hostname to the
//! public gateway; rules that send theirs anywhere else were put there by someone else (the
//! tunnel may have been adopted) and stay where they still decide what they decided before.

use std::collections::BTreeSet;
use std::fmt;

use crate::client::Client;
use crate::error::{CloudflareError, Result};
use crate::types::{DnsRecord, IngressRule, TunnelConfig, cname_target};

/// What should be published through one tunnel.
#[derive(Clone, Debug)]
pub struct Publication<'a> {
    pub account_id: &'a str,
    /// The zone's name, like `example.com`.
    pub zone: &'a str,
    /// The domain services are published under: the zone or a subdomain of it.
    pub domain: &'a str,
    pub tunnel_id: &'a str,
    /// Where the tunnel sends traffic: the public gateway as seen from inside the cluster, like
    /// `http://quark.quark.svc.cluster.local:8082`.
    pub target: &'a str,
    /// Every hostname that should be reachable. Names under the domain one label deep are
    /// covered by the wildcard; the rest get records and rules of their own.
    pub hostnames: &'a BTreeSet<String>,
}

/// One change the reconciler made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    CreatedRecord {
        name: String,
    },
    /// A record Quark made earlier pointed somewhere else, so it was replaced.
    ReplacedRecord {
        name: String,
    },
    DeletedRecord {
        name: String,
    },
    /// The tunnel's ingress was replaced. The lists name the hostnames of rules that came and went.
    UpdatedIngress {
        added: Vec<String>,
        removed: Vec<String>,
    },
    DeletedTunnel {
        id: String,
    },
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Change::CreatedRecord { name } => write!(f, "Added the DNS record {name}."),
            Change::ReplacedRecord { name } => {
                write!(f, "Pointed the DNS record {name} at the tunnel again.")
            }
            Change::DeletedRecord { name } => write!(f, "Removed the DNS record {name}."),
            Change::UpdatedIngress { added, removed } => {
                write!(f, "Updated the tunnel's routes")?;
                if !added.is_empty() {
                    write!(f, ", adding {}", added.join(", "))?;
                }
                if !removed.is_empty() {
                    write!(f, ", removing {}", removed.join(", "))?;
                }
                write!(f, ".")
            }
            Change::DeletedTunnel { id } => write!(f, "Deleted the tunnel {id}."),
        }
    }
}

/// Something the caller should show, though nothing failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub hostname: Option<String>,
    pub message: String,
}

/// One part of the reconcile that did not work. The rest went ahead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub hostname: Option<String>,
    pub error: FailureKind,
}

/// Why a part failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// A DNS record that Quark did not create is in the way.
    Occupied { message: String },
    /// The hostname cannot be published through this zone.
    OutsideZone { message: String },
    /// Cloudflare refused or did not answer.
    Api(CloudflareError),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.error {
            FailureKind::Occupied { message } | FailureKind::OutsideZone { message } => {
                f.write_str(message)
            }
            FailureKind::Api(e) => match &self.hostname {
                Some(h) => write!(f, "{h}: {e}"),
                None => write!(f, "{e}"),
            },
        }
    }
}

/// What a reconcile did and what it could not do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    pub changes: Vec<Change>,
    pub warnings: Vec<Warning>,
    pub failures: Vec<Failure>,
}

impl ReconcileReport {
    /// Cloudflare now matches what was asked.
    pub fn is_complete(&self) -> bool {
        self.failures.is_empty()
    }

    /// The first failure that is worth retrying later on its own, with how long to wait.
    pub fn retry_after(&self) -> Option<std::time::Duration> {
        self.failures.iter().find_map(|f| match &f.error {
            FailureKind::Api(e) => e.retry_after(),
            _ => None,
        })
    }
}

/// The comment on every DNS record Quark creates for this tunnel. Records with any other
/// comment are never changed.
pub fn record_comment(tunnel_id: &str) -> String {
    format!("Managed by Quark for tunnel {tunnel_id}. Do not edit.")
}

fn normalize(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn in_zone(host: &str, zone: &str) -> bool {
    host == zone || host.ends_with(&format!(".{zone}"))
}

fn depth_below(host: &str, zone: &str) -> usize {
    let host_labels = host.split('.').count();
    let zone_labels = zone.split('.').count();
    host_labels.saturating_sub(zone_labels)
}

/// Covered by the wildcard `*.<domain>`: exactly one label under the domain.
fn under_wildcard(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .and_then(|rest| rest.strip_suffix('.'))
        .is_some_and(|label| !label.is_empty() && !label.contains('.'))
}

/// A warning when hostnames under `domain` are not covered by Cloudflare's universal
/// certificate, which covers the zone's apex and one level of subdomain only.
pub fn certificate_warning(zone: &str, domain: &str) -> Option<Warning> {
    let zone = normalize(zone);
    let domain = normalize(domain);
    if domain == zone || !in_zone(&domain, &zone) {
        return None;
    }
    Some(Warning {
        hostname: Some(format!("*.{domain}")),
        message: format!(
            "Hostnames under {domain} are two or more levels below the zone {zone}, and Cloudflare's universal certificate only covers {zone} and names one level below it. Browsers will refuse these hostnames until the zone has an advanced certificate for *.{domain}, or the integration publishes under {zone} instead."
        ),
    })
}

/// Makes Cloudflare match the publication: the wildcard and explicit DNS records, and the tunnel's
/// ingress. Safe to run again at any time; a run with nothing to do makes no changes.
///
/// It fails as a whole only when nothing can be done: the zone or the tunnel's configuration
/// cannot be read. Everything after that is attempted, and what did not work is listed in the
/// report's failures. A refused token or a rate limit stops the remaining DNS calls early, since
/// they would fail the same way.
pub async fn reconcile(client: &Client, p: &Publication<'_>) -> Result<ReconcileReport> {
    let zone_name = normalize(p.zone);
    let domain = normalize(p.domain);
    if !in_zone(&domain, &zone_name) {
        return Err(CloudflareError::Invalid {
            message: format!(
                "The domain {domain} is not in the zone {zone_name}. Choose the zone itself or a subdomain of it."
            ),
        });
    }
    let mut report = ReconcileReport::default();
    if let Some(w) = certificate_warning(&zone_name, &domain) {
        report.warnings.push(w);
    }

    let zone = client.find_zone(p.account_id, &zone_name).await?;
    let wildcard = format!("*.{domain}");
    let comment = record_comment(p.tunnel_id);

    // Which hostnames need their own record and rule.
    let mut explicit = BTreeSet::new();
    for h in p.hostnames {
        let h = normalize(h);
        if h.is_empty() || under_wildcard(&h, &domain) {
            continue;
        }
        if !in_zone(&h, &zone_name) {
            report.failures.push(Failure {
                hostname: Some(h.clone()),
                error: FailureKind::OutsideZone {
                    message: format!(
                        "{h} is not in the zone {zone_name}, so it cannot be published through this integration. Use a hostname under {zone_name}."
                    ),
                },
            });
            continue;
        }
        if depth_below(&h, &zone_name) > 1 && !h.starts_with("*.") {
            report.warnings.push(Warning {
                hostname: Some(h.clone()),
                message: format!(
                    "{h} is more than one level below the zone {zone_name}, so Cloudflare's universal certificate does not cover it. Browsers will refuse it until the zone has an advanced certificate that does."
                ),
            });
        }
        explicit.insert(h);
    }

    let mut wanted_records: Vec<String> = vec![wildcard.clone()];
    wanted_records.extend(explicit.iter().cloned());
    let wanted_set: BTreeSet<String> = wanted_records.iter().cloned().collect();

    // 1. DNS records that should exist. Created before the ingress changes, so that a new name
    //    never resolves to a tunnel that does not know it for longer than it must.
    let mut stopped = false;
    for name in &wanted_records {
        if stopped {
            break;
        }
        if let Err(e) =
            ensure_record(client, &zone.id, name, p.tunnel_id, &comment, &mut report).await
        {
            stopped = e.stops_everything();
            report.failures.push(Failure {
                hostname: Some(name.clone()),
                error: FailureKind::Api(e),
            });
        }
    }

    // 2. The tunnel's ingress.
    if !stopped {
        match ensure_ingress(client, p, &domain, &explicit).await {
            Ok(Some(change)) => report.changes.push(change),
            Ok(None) => {}
            Err(e) => {
                stopped = e.stops_everything();
                report.failures.push(Failure {
                    hostname: None,
                    error: FailureKind::Api(e),
                });
            }
        }
    }

    // 3. Records Quark made for this tunnel that nothing needs any more.
    if !stopped {
        match client.dns_records_with_comment(&zone.id, &comment).await {
            Ok(records) => {
                for r in records {
                    let name = normalize(&r.name);
                    if wanted_set.contains(&name) {
                        continue;
                    }
                    match client.delete_dns_record(&zone.id, &r.id).await {
                        Ok(()) => report.changes.push(Change::DeletedRecord { name }),
                        Err(e) => {
                            let stop = e.stops_everything();
                            report.failures.push(Failure {
                                hostname: Some(name),
                                error: FailureKind::Api(e),
                            });
                            if stop {
                                break;
                            }
                        }
                    }
                }
            }
            Err(e) => report.failures.push(Failure {
                hostname: None,
                error: FailureKind::Api(e),
            }),
        }
    }

    Ok(report)
}

async fn ensure_record(
    client: &Client,
    zone_id: &str,
    name: &str,
    tunnel_id: &str,
    comment: &str,
    report: &mut ReconcileReport,
) -> Result<()> {
    let target = cname_target(tunnel_id);
    let records = client.dns_records_named(zone_id, name).await?;
    let (ours, others): (Vec<DnsRecord>, Vec<DnsRecord>) = records
        .into_iter()
        .partition(|r| r.comment.as_deref() == Some(comment));
    if !others.is_empty() {
        let kinds: BTreeSet<&str> = others.iter().map(|r| r.record_type.as_str()).collect();
        let kinds = kinds.into_iter().collect::<Vec<_>>().join(", ");
        let other_quark = others.iter().any(|r| {
            r.comment
                .as_deref()
                .is_some_and(|c| c.starts_with("Managed by Quark for tunnel "))
        });
        let message = if other_quark {
            format!(
                "{name} is already published through another Quark integration, so Quark left it alone. Remove one of the two integrations, or publish under a different domain."
            )
        } else {
            format!(
                "{name} already has a DNS record ({kinds}) that Quark did not create, so Quark left it alone. Remove that record in Cloudflare to publish this hostname, or choose another one."
            )
        };
        report.failures.push(Failure {
            hostname: Some(name.to_string()),
            error: FailureKind::Occupied { message },
        });
        return Ok(());
    }
    let good = |r: &DnsRecord| {
        r.record_type.eq_ignore_ascii_case("CNAME")
            && r.content
                .trim_end_matches('.')
                .eq_ignore_ascii_case(&target)
            && r.proxied
    };
    if let Some(keep) = ours.iter().position(good) {
        // Duplicates of our own record are harmless but untidy; drop them.
        for (i, r) in ours.iter().enumerate() {
            if i != keep {
                client.delete_dns_record(zone_id, &r.id).await?;
            }
        }
        return Ok(());
    }
    let replacing = !ours.is_empty();
    for r in &ours {
        client.delete_dns_record(zone_id, &r.id).await?;
    }
    client
        .create_tunnel_cname(zone_id, name, tunnel_id, comment)
        .await?;
    report.changes.push(if replacing {
        Change::ReplacedRecord {
            name: name.to_string(),
        }
    } else {
        Change::CreatedRecord {
            name: name.to_string(),
        }
    });
    Ok(())
}

fn rule_name(r: &IngressRule) -> String {
    r.hostname
        .clone()
        .unwrap_or_else(|| "everything else".into())
}

/// Whether the wildcard rule `rule_host` (`*`, or `*.x`) may also match every name the wildcard
/// of `domain` matches: `x` is the domain or a domain above it. A connector may match a wildcard
/// by its ending, at any depth, so such a rule has to come after Quark's own.
fn covers_wildcard(rule_host: &str, domain: &str) -> bool {
    if rule_host == "*" {
        return true;
    }
    let Some(suffix) = rule_host.strip_prefix("*.") else {
        return false;
    };
    let suffix = normalize(suffix);
    suffix == domain || domain.ends_with(&format!(".{suffix}"))
}

/// The ingress the tunnel should have: Quark's own rules for `explicit` and the wildcard, with
/// every rule someone else put on the tunnel kept and still deciding what it decided before.
///
/// A rule is Quark's when it sends its hostname to `target`; those are written anew each time,
/// which is how a name that is no longer published goes. Any other rule with a hostname is
/// someone else's and stays, unless Quark now publishes that very hostname. Rules are matched
/// from the top, so the order is: Quark's exact names, the others' rules as they were, Quark's
/// wildcard, then any wildcard of theirs wide enough to swallow Quark's, then the catch-all the
/// tunnel had, or a 404.
fn desired_ingress(
    current: &[IngressRule],
    target: &str,
    domain: &str,
    explicit: &BTreeSet<String>,
) -> Vec<IngressRule> {
    let wildcard = format!("*.{domain}");
    let ours = |host: &str| explicit.contains(host) || host == wildcard;
    let mut kept_before = Vec::new();
    let mut kept_after = Vec::new();
    for rule in current {
        let Some(host) = rule.hostname.as_deref().map(normalize) else {
            continue;
        };
        if rule.service == target || ours(&host) {
            continue;
        }
        if covers_wildcard(&host, domain) {
            kept_after.push(rule.clone());
        } else {
            kept_before.push(rule.clone());
        }
    }
    let mut ingress: Vec<IngressRule> = explicit
        .iter()
        .map(|h| IngressRule::to(h.clone(), target))
        .collect();
    let mut own_wildcard = IngressRule::to(wildcard, target);
    // Settings someone made by hand on a rule Quark would write the same way are kept.
    for rule in ingress.iter_mut().chain(std::iter::once(&mut own_wildcard)) {
        if let Some(existing) = current
            .iter()
            .find(|c| c.hostname == rule.hostname && c.service == rule.service && c.path.is_none())
        {
            rule.other = existing.other.clone();
        }
    }
    ingress.extend(kept_before);
    ingress.push(own_wildcard);
    ingress.extend(kept_after);
    ingress.push(
        current
            .iter()
            .find(|r| r.hostname.is_none())
            .cloned()
            .unwrap_or_else(IngressRule::not_found),
    );
    ingress
}

async fn ensure_ingress(
    client: &Client,
    p: &Publication<'_>,
    domain: &str,
    explicit: &BTreeSet<String>,
) -> Result<Option<Change>> {
    let current = client
        .tunnel_configuration(p.account_id, p.tunnel_id)
        .await?
        .config
        .unwrap_or_default();
    let ingress = desired_ingress(&current.ingress, p.target, domain, explicit);
    if ingress == current.ingress {
        return Ok(None);
    }
    let before: BTreeSet<String> = current.ingress.iter().map(rule_name).collect();
    let after: BTreeSet<String> = ingress.iter().map(rule_name).collect();
    let desired = TunnelConfig {
        ingress,
        other: current.other.clone(),
    };
    client
        .put_tunnel_configuration(p.account_id, p.tunnel_id, &desired)
        .await?;
    Ok(Some(Change::UpdatedIngress {
        added: after.difference(&before).cloned().collect(),
        removed: before.difference(&after).cloned().collect(),
    }))
}

/// Removes everything Quark published through a tunnel: its DNS records in the zone, then the
/// tunnel itself. Stop the tunnel's connector first. Safe to run again after a partial failure.
pub async fn teardown(
    client: &Client,
    account_id: &str,
    zone: &str,
    tunnel_id: &str,
) -> Result<ReconcileReport> {
    let mut report = ReconcileReport::default();
    let zone = client.find_zone(account_id, &normalize(zone)).await?;
    let comment = record_comment(tunnel_id);
    for r in client.dns_records_with_comment(&zone.id, &comment).await? {
        let name = normalize(&r.name);
        match client.delete_dns_record(&zone.id, &r.id).await {
            Ok(()) => report.changes.push(Change::DeletedRecord { name }),
            Err(e) => {
                let stop = e.stops_everything();
                report.failures.push(Failure {
                    hostname: Some(name),
                    error: FailureKind::Api(e),
                });
                if stop {
                    return Ok(report);
                }
            }
        }
    }
    if report.failures.is_empty() {
        client.delete_tunnel(account_id, tunnel_id).await?;
        report.changes.push(Change::DeletedTunnel {
            id: tunnel_id.to_string(),
        });
    }
    Ok(report)
}

/// Takes back what Quark published through a tunnel it adopted rather than made: its DNS
/// records in the zone and its ingress rules, leaving the tunnel and anything else on it. The
/// ingress keeps only the rules Quark did not write (any whose service is not `target`) and the
/// catch-all. Stop the tunnel's connector first. Safe to run again after a partial failure.
pub async fn release(
    client: &Client,
    account_id: &str,
    zone: &str,
    tunnel_id: &str,
    target: &str,
) -> Result<ReconcileReport> {
    let mut report = ReconcileReport::default();
    let zone = client.find_zone(account_id, &normalize(zone)).await?;
    let comment = record_comment(tunnel_id);
    for r in client.dns_records_with_comment(&zone.id, &comment).await? {
        let name = normalize(&r.name);
        match client.delete_dns_record(&zone.id, &r.id).await {
            Ok(()) => report.changes.push(Change::DeletedRecord { name }),
            Err(e) => {
                let stop = e.stops_everything();
                report.failures.push(Failure {
                    hostname: Some(name),
                    error: FailureKind::Api(e),
                });
                if stop {
                    return Ok(report);
                }
            }
        }
    }
    let current = client
        .tunnel_configuration(account_id, tunnel_id)
        .await?
        .config
        .unwrap_or_default();
    let mut ingress: Vec<IngressRule> = current
        .ingress
        .iter()
        .filter(|r| r.hostname.is_some() && r.service != target)
        .cloned()
        .collect();
    ingress.push(
        current
            .ingress
            .iter()
            .find(|r| r.hostname.is_none())
            .cloned()
            .unwrap_or_else(IngressRule::not_found),
    );
    if ingress != current.ingress {
        let before: BTreeSet<String> = current.ingress.iter().map(rule_name).collect();
        let after: BTreeSet<String> = ingress.iter().map(rule_name).collect();
        client
            .put_tunnel_configuration(
                account_id,
                tunnel_id,
                &TunnelConfig {
                    ingress,
                    other: current.other.clone(),
                },
            )
            .await?;
        report.changes.push(Change::UpdatedIngress {
            added: after.difference(&before).cloned().collect(),
            removed: before.difference(&after).cloned().collect(),
        });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: &str = "http://quark.quark.svc.cluster.local:8082";

    fn rule(host: &str, service: &str) -> IngressRule {
        IngressRule::to(host, service)
    }

    fn names(rules: &[IngressRule]) -> Vec<String> {
        rules
            .iter()
            .map(|r| format!("{} -> {}", rule_name(r), r.service))
            .collect()
    }

    #[test]
    fn a_new_tunnel_gets_the_wildcard_and_a_404() {
        let got = desired_ingress(&[], TARGET, "example.com", &BTreeSet::new());
        assert_eq!(
            names(&got),
            [
                format!("*.example.com -> {TARGET}"),
                "everything else -> http_status:404".to_string(),
            ]
        );
    }

    #[test]
    fn rules_someone_else_made_stay_and_still_decide() {
        let current = vec![
            rule("wiki.example.com", "http://wiki:80"),
            // Quark's own from an earlier run: one still published, one not.
            rule("example.com", TARGET),
            rule("gone.example.com", TARGET),
            rule("*.example.com", TARGET),
            rule("*.com", "http://everything-dot-com:80"),
            IngressRule {
                service: "http://fallback:80".into(),
                ..IngressRule::not_found()
            },
        ];
        let explicit = BTreeSet::from(["example.com".to_string()]);
        let got = desired_ingress(&current, TARGET, "example.com", &explicit);
        assert_eq!(
            names(&got),
            [
                format!("example.com -> {TARGET}"),
                // Before the wildcard, or the wildcard would answer for it.
                "wiki.example.com -> http://wiki:80".to_string(),
                format!("*.example.com -> {TARGET}"),
                // After it, or it would answer for everything Quark publishes.
                "*.com -> http://everything-dot-com:80".to_string(),
                // Their catch-all, not a 404 of Quark's.
                "everything else -> http://fallback:80".to_string(),
            ]
        );
        // Doing it again changes nothing.
        assert_eq!(desired_ingress(&got, TARGET, "example.com", &explicit), got);
    }

    #[test]
    fn a_rule_for_a_name_quark_now_publishes_is_replaced() {
        let current = vec![
            rule("demo.example.org", "http://old-demo:80"),
            rule("*.example.com", "http://old-ingress:80"),
            IngressRule::not_found(),
        ];
        let explicit = BTreeSet::from(["demo.example.org".to_string()]);
        let got = desired_ingress(&current, TARGET, "example.com", &explicit);
        assert_eq!(
            names(&got),
            [
                format!("demo.example.org -> {TARGET}"),
                format!("*.example.com -> {TARGET}"),
                "everything else -> http_status:404".to_string(),
            ]
        );
    }

    #[test]
    fn wide_wildcards_are_told_from_narrow_ones() {
        assert!(covers_wildcard("*", "example.com"));
        assert!(covers_wildcard("*.example.com", "example.com"));
        assert!(covers_wildcard("*.example.com", "apps.example.com"));
        assert!(covers_wildcard("*.Example.COM", "apps.example.com"));
        assert!(!covers_wildcard("*.apps.example.com", "example.com"));
        assert!(!covers_wildcard("*.badexample.com", "example.com"));
        assert!(!covers_wildcard("wiki.example.com", "example.com"));
    }

    #[test]
    fn wildcard_covers_one_label_only() {
        assert!(under_wildcard("demo-ada.example.com", "example.com"));
        assert!(!under_wildcard("example.com", "example.com"));
        assert!(!under_wildcard("a.b.example.com", "example.com"));
        assert!(!under_wildcard("demo.otherexample.com", "example.com"));
        assert!(under_wildcard(
            "demo-ada.apps.example.com",
            "apps.example.com"
        ));
    }

    #[test]
    fn certificate_warning_only_for_deeper_domains() {
        assert!(certificate_warning("example.com", "example.com").is_none());
        let w = certificate_warning("example.com", "apps.example.com").unwrap();
        assert!(w.message.contains("universal certificate"), "{}", w.message);
        assert!(w.message.contains("*.apps.example.com"));
        assert!(certificate_warning("example.com", "other.org").is_none());
    }

    #[test]
    fn comment_fits_the_smallest_plan_limit() {
        let c = record_comment("c1744f8b-faa1-48a4-9e5c-02ac921467fa");
        assert!(c.len() <= 100, "{} characters", c.len());
    }

    #[test]
    fn changes_read_as_sentences() {
        let c = Change::UpdatedIngress {
            added: vec!["*.example.com".into()],
            removed: vec![],
        };
        assert_eq!(
            c.to_string(),
            "Updated the tunnel's routes, adding *.example.com."
        );
    }
}
