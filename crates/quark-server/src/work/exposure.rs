//! The hostnames services answer on. Quark owns the `routes` table; the gateway reads it through
//! [`crate::seams::routes`].
//!
//! Every service gets a private hostname on the gateway when `QUARK_GATEWAY_PRIVATE_URL` is set:
//! the pattern with `{label}` replaced by `<service>-<owner>`. With `expose.public`, it also gets a
//! public hostname, `<label>.<domain>` or `expose.hostname`, under a domain of a ready integration
//! the owner may use. Hostnames are unique across the platform.

use std::collections::BTreeSet;

use quark_model::{ApiError, Expose, ServiceSpec, ServiceUrl, Violation, ids};
use quark_store::{RouteRow, StoreError, Tx, UserRow};

use crate::error::AppError;
use crate::seams::{self, Route};
use crate::state::AppState;

/// The route kind of a service.
pub const SERVICE: &str = "service";

/// The private URL of `label`, if the platform has a private gateway address.
pub fn private_url(state: &AppState, label: &str) -> Option<String> {
    let pattern = state.config.gateway.private_url.as_deref()?;
    pattern
        .contains("{label}")
        .then(|| pattern.replace("{label}", label))
}

pub fn private_hostname(state: &AppState, label: &str) -> Option<String> {
    // In port mode without a private address pattern the hostname only names the route; people
    // reach it through its port.
    private_url(state, label)
        .and_then(|url| host_of(&url))
        .or_else(|| {
            let base = state.config.base_url.host_str()?;
            state
                .config
                .gateway
                .ports
                .map(|_| format!("{label}.{base}"))
        })
}

fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?.host_str().map(str::to_string)
}

/// The address people open for a route.
pub fn url_of(state: &AppState, route: &RouteRow) -> String {
    if route.public {
        return format!("https://{}", route.hostname);
    }
    // The private pattern decides the scheme and port; the hostname is the route's.
    if let Some(pattern) = state.config.gateway.private_url.as_deref()
        && let Ok(mut u) = url::Url::parse(&pattern.replace("{label}", "x"))
        && u.set_host(Some(&route.hostname)).is_ok()
    {
        return u.as_str().trim_end_matches('/').to_string();
    }
    format!("http://{}", route.hostname)
}

/// The hostnames Quark itself answers on: the dashboard's and the registry's. No service or
/// control may take one of them, whatever its owner may publish on.
pub fn own_hostnames(state: &AppState) -> Vec<String> {
    own_hostnames_of(&state.config)
}

/// [`own_hostnames`] from the settings alone.
pub fn own_hostnames_of(c: &crate::config::Config) -> Vec<String> {
    let mut out = Vec::new();
    for url in c
        .addresses()
        .chain([&c.api_internal_url, c.grafana_datasource_url()])
    {
        if let Some(h) = url.host_str() {
            out.push(h.to_ascii_lowercase());
        }
    }
    for host in [&c.registry.push_host, &c.registry.pull_host] {
        if let Some(h) = host_of(&format!("http://{host}")) {
            out.push(h.to_ascii_lowercase());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The routes a service with `spec` owned by `owner` should have. Refuses a public service when
/// no integration is ready, a hostname under a domain the owner cannot use, and a hostname that
/// is taken by something else. `going` are the ids of what the same request removes, such as
/// the services an apply replaces: a hostname one of them holds is free to take.
pub async fn plan_routes(
    state: &AppState,
    owner: &UserRow,
    spec: &ServiceSpec,
    service_id: &str,
    going: &BTreeSet<String>,
) -> Result<Vec<RouteRow>, AppError> {
    plan_routes_for(
        state,
        owner,
        SERVICE,
        &spec.name,
        &spec.expose,
        service_id,
        going,
    )
    .await
}

/// [`plan_routes`] for anything that gets hostnames the way a service does, like a control:
/// `kind` is the route kind, `name` the thing's name.
pub async fn plan_routes_for(
    state: &AppState,
    owner: &UserRow,
    kind: &str,
    name: &str,
    expose: &Expose,
    target_id: &str,
    going: &BTreeSet<String>,
) -> Result<Vec<RouteRow>, AppError> {
    let now = state.now();
    let label = ids::service_host_label(name, &owner.username);
    let mut routes = Vec::new();
    let private_host = private_hostname(state, &label);
    if let Some(hostname) = private_host {
        routes.push(RouteRow {
            hostname,
            kind: kind.into(),
            target_id: target_id.into(),
            user_id: owner.id.clone(),
            public: false,
            integration_id: None,
            dns_record_id: None,
            created_at: now,
        });
    }
    if expose.public {
        let domains = state
            .seams
            .integrations()
            .domains_for(state, owner)
            .await
            .map_err(AppError::internal)?;
        if domains.is_empty() {
            return Err(ApiError::not_configured(
                "A public service needs a ready Cloudflare integration, and there is none this account can use.",
            )
            .hint("Connect Cloudflare under integrations, or ask an admin to connect one for the platform. Without expose.public a private address requires a gateway URL pattern or a free gateway port.")
            .into());
        }
        let (hostname, integration) = match &expose.hostname {
            Some(h) => {
                let h = h.to_ascii_lowercase();
                let Some(d) = domains
                    .iter()
                    .find(|d| h == d.domain || h.ends_with(&format!(".{}", d.domain)))
                else {
                    let list = domains
                        .iter()
                        .map(|d| d.domain.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(ApiError::validation(vec![Violation::new(
                        "expose.hostname",
                        "domain_not_available",
                        format!("The hostname {h} is not under a domain this account can publish on: {list}."),
                    )])
                    .into());
                };
                // The platform's domain is everyone's. A member takes a name one label under
                // it, which the domain's wildcard already covers, so publishing it touches
                // nothing in the zone. The domain itself and deeper names need records of
                // their own, beside whatever else the zone holds: those are an admin's.
                if d.platform
                    && owner.role != quark_model::Role::Admin
                    && !one_label_under(&h, &d.domain)
                {
                    return Err(ApiError::validation(vec![Violation::new(
                        "expose.hostname",
                        "hostname_for_admins",
                        format!(
                            "Under the platform's domain, choose a name one label deep, like demo.{}. Only an admin can publish {h}.",
                            d.domain
                        ),
                    )])
                    .into());
                }
                (h, d.integration_id.clone())
            }
            None => {
                let d = &domains[0];
                (format!("{label}.{}", d.domain), d.integration_id.clone())
            }
        };
        routes.push(RouteRow {
            hostname,
            kind: kind.into(),
            target_id: target_id.into(),
            user_id: owner.id.clone(),
            public: true,
            integration_id: Some(integration),
            dns_record_id: None,
            created_at: now,
        });
    }
    let own = own_hostnames(state);
    for r in &routes {
        if own.contains(&r.hostname) {
            return Err(ApiError::validation(vec![Violation::new(
                "expose.hostname",
                "hostname_reserved",
                format!(
                    "The hostname {} is Quark's own address, so nothing else can be published on it.",
                    r.hostname
                ),
            )])
            .into());
        }
        if let Some(existing) = state.store.route(&r.hostname).await?
            && existing.target_id != target_id
            && !going.contains(&existing.target_id)
        {
            return Err(taken(&r.hostname));
        }
    }
    Ok(routes)
}

/// Whether `host` is exactly one label below `domain`, where the domain's wildcard covers it.
fn one_label_under(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .and_then(|rest| rest.strip_suffix('.'))
        .is_some_and(|label| !label.is_empty() && !label.contains('.'))
}

fn taken(hostname: &str) -> AppError {
    ApiError::conflict(format!("The hostname {hostname} is already in use."))
        .hint("Choose another service name or expose.hostname.")
        .into()
}

/// Writes routes in a transaction. A hostname taken in the meantime is a conflict naming it.
pub async fn insert_routes(tx: &mut Tx, routes: &[RouteRow]) -> Result<(), AppError> {
    for r in routes {
        match tx.insert_route(r).await {
            Ok(()) => {}
            Err(StoreError::Conflict { .. }) => return Err(taken(&r.hostname)),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// The URLs of a service or control, private first. In port mode a private route also has its
/// port's address, and only that one without a private address pattern.
pub async fn urls_of(state: &AppState, service_id: &str) -> anyhow::Result<Vec<ServiceUrl>> {
    let mut routes = state.store.routes_of(service_id).await?;
    routes.sort_by_key(|r| (r.public, r.hostname.clone()));
    let private: Vec<String> = routes
        .iter()
        .filter(|r| !r.public)
        .map(|r| r.hostname.clone())
        .collect();
    let ports = crate::exposure::ports::ports_of(state, &private).await?;
    Ok(route_urls(state, &routes, &ports))
}

/// Render both the proposed and the stored routes with their respective port assignments.
pub fn route_urls(
    state: &AppState,
    routes: &[RouteRow],
    ports: &std::collections::HashMap<String, u16>,
) -> Vec<ServiceUrl> {
    let by_host = state.config.gateway.private_url.is_some();
    let mut urls = Vec::new();
    for r in routes {
        if r.public || by_host || state.config.gateway.ports.is_none() {
            urls.push(ServiceUrl {
                url: url_of(state, r),
                public: r.public,
            });
        }
        if let Some(port) = ports.get(&r.hostname) {
            urls.push(ServiceUrl {
                url: crate::exposure::ports::url(state, *port),
                public: false,
            });
        }
    }
    urls
}

/// Why a service has no address of its own in port mode, when every port is taken.
pub async fn no_port_message(state: &AppState, service_id: &str) -> anyhow::Result<Option<String>> {
    let Some(range) = state.config.gateway.ports else {
        return Ok(None);
    };
    let private: Vec<String> = state
        .store
        .routes_of(service_id)
        .await?
        .into_iter()
        .filter(|r| !r.public)
        .map(|r| r.hostname)
        .collect();
    let ports = crate::exposure::ports::ports_of(state, &private).await?;
    Ok(private
        .iter()
        .any(|h| !ports.contains_key(h))
        .then(|| crate::exposure::ports::no_port_message(range)))
}

/// Why a public hostname of a service or control is not reachable, when the last reconcile of
/// its integration could not publish it.
pub async fn publish_problem(state: &AppState, target_id: &str) -> anyhow::Result<Option<String>> {
    let Some(ex) = crate::exposure::Exposure::of(state) else {
        return Ok(None);
    };
    let problems: Vec<String> = state
        .store
        .routes_of(target_id)
        .await?
        .into_iter()
        .filter(|r| r.public)
        .filter_map(|r| {
            ex.health
                .name_problem(r.integration_id.as_deref()?, &r.hostname)
        })
        .collect();
    Ok((!problems.is_empty()).then(|| problems.join(" ")))
}

/// Every route with its owner's username, for seam (f).
pub async fn all_routes(state: &AppState) -> anyhow::Result<Vec<Route>> {
    let rows = state.store.routes().await?;
    let mut owners = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        if !owners.contains_key(&r.user_id) {
            let name = state
                .store
                .user_by_id(&r.user_id)
                .await?
                .map(|u| u.username)
                .unwrap_or_default();
            owners.insert(r.user_id.clone(), name);
        }
        out.push(Route {
            url: url_of(state, &r),
            owner: owners.get(&r.user_id).cloned().unwrap_or_default(),
            hostname: r.hostname,
            kind: r.kind,
            target_id: r.target_id,
            public: r.public,
            integration_id: r.integration_id,
            dns_record_id: r.dns_record_id,
        });
    }
    Ok(out)
}

/// Announces that routes changed.
pub fn changed(state: &AppState) {
    state.hub.changed(seams::ROUTES_TOPIC, None, None);
}
