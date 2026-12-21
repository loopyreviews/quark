//! Tunnel connectors: one `cloudflared` pod per integration that has a tunnel token, built
//! through the cluster adapter like every other pod.
//!
//! The connector of a platform integration runs in Quark's own namespace. The connector of a
//! user's own integration runs in that user's namespace, next to their workloads: whoever owns a
//! tunnel decides where it sends traffic, so the pod is its owner's and is kept where anything
//! that fences tenants in fences it in too.
//!
//! The token reaches the pod through a Kubernetes secret (`quark-tunnel-<integration id>`, key
//! `token`) as `TUNNEL_TOKEN`, never as an argument, so it is not visible in the pod's spec or
//! its process list. The pod runs as an unprivileged user with a read-only root filesystem and no
//! capabilities (see `quark-kube`), and sends everything to `QUARK_GATEWAY_TUNNEL_TARGET`, the
//! public gateway, through the tunnel's remotely managed routes.
//!
//! The pod's name carries a number derived from the token and the settings, so a new token or a
//! new image replaces the pod rather than leaving the old one running. A loop puts back a pod
//! that disappeared, removes pods nobody wants, and tells the gateway the connectors' addresses
//! and what each may speak for: the platform's for every hostname, a user's own for the names
//! under its domain only (see [`Vouches`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::time::Duration;

use quark_kube::{ContainerState, PodPlan, PodRole, ReadinessProbe, RestartPolicy, SecretEnv};
use quark_model::labels;
use quark_model::{IntegrationScope, Resources, UserStatus, ids};
use quark_store::IntegrationRow;
use sha2::{Digest, Sha256};

use super::Exposure;
use super::health::ConnectorState;
use super::integrations::tokens;
use super::serve::Vouches;
use crate::cluster::ClusterError;
use crate::state::AppState;

/// The data key of the token in a connector's secret.
pub const SECRET_KEY: &str = "token";
/// The port of `cloudflared`'s metrics and readiness endpoint.
pub const METRICS_PORT: u16 = 2000;
/// How often connectors are checked even when nothing changed.
const EVERY: Duration = Duration::from_secs(10);
/// What a connector asks of its node: small, and counted by the scheduler as `other`.
const CPU_MILLIS: u32 = 100;
const MEMORY_MIB: u64 = 128;

/// The secret holding an integration's tunnel token.
pub fn secret_name(integration_id: &str) -> String {
    format!("quark-tunnel-{integration_id}")
}

/// A number that changes whenever the token or the connector's settings change.
fn generation(token: &str, image: &str, protocol: &str, target: &str) -> u32 {
    let mut h = Sha256::new();
    for part in [token, image, protocol, target] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    let d = h.finalize();
    u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % 1_000_000
}

/// Where an integration's connector runs, and what the gateway believes it for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    pub namespace: String,
    /// The labels the namespace gets when Quark has to make it. `None` for Quark's own
    /// namespace: the server runs in it, so it exists, and whoever installed Quark made it. It
    /// does not carry Quark's mark, and asking the cluster to make or adopt it is refused.
    pub labels: Option<BTreeMap<String, String>>,
    pub vouches: Vouches,
}

/// Why an integration that wants a connector has none.
const OWNER_DISABLED: &str =
    "The account this integration belongs to is disabled, so its tunnel's connector is stopped.";

/// The home of `row`'s connector: Quark's own namespace for the platform's, the owner's
/// namespace for a user's own. `Err` says why it may not run now.
async fn home(state: &AppState, row: &IntegrationRow) -> anyhow::Result<Result<Home, String>> {
    if row.scope == IntegrationScope::Platform {
        return Ok(Ok(Home {
            namespace: state.config.namespace.clone(),
            labels: None,
            vouches: Vouches::Everything,
        }));
    }
    let owner = match row.user_id.as_deref() {
        Some(id) => state.store.user_by_id(id).await?,
        None => None,
    };
    Ok(match owner {
        Some(u) if u.status == UserStatus::Active => Ok(Home {
            namespace: ids::user_namespace(&u.username),
            labels: Some(BTreeMap::from([(labels::OWNER.to_string(), u.username)])),
            vouches: Vouches::Under(row.config.domain.clone()),
        }),
        _ => Err(OWNER_DISABLED.to_string()),
    })
}

/// The connector pod of an integration, in `namespace`.
pub fn plan(state: &AppState, namespace: &str, integration_id: &str, token: &str) -> PodPlan {
    let g = &state.config.gateway;
    let target = g.tunnel_target.as_str().trim_end_matches('/').to_string();
    let generation = generation(
        token,
        &g.cloudflared_image,
        &g.cloudflared_protocol,
        &target,
    );
    let mut args: Vec<String> = ["tunnel", "--no-autoupdate", "--metrics"]
        .map(String::from)
        .into();
    args.push(format!("0.0.0.0:{METRICS_PORT}"));
    args.extend(["--protocol".to_string(), g.cloudflared_protocol.clone()]);
    args.push("run".into());
    PodPlan {
        namespace: namespace.to_string(),
        image: g.cloudflared_image.clone(),
        command: vec!["cloudflared".into()],
        args,
        secrets: vec![SecretEnv {
            env: "TUNNEL_TOKEN".into(),
            secret: secret_name(integration_id),
            key: SECRET_KEY.into(),
        }],
        resources: Resources::new(CPU_MILLIS, MEMORY_MIB, 0),
        readiness: Some(ReadinessProbe {
            path: "/ready".into(),
            port: METRICS_PORT,
        }),
        ports: vec![METRICS_PORT],
        role: PodRole::Connector,
        ..PodPlan::new(integration_id, generation, 0, RestartPolicy::Always)
    }
}

fn trouble(obs: &quark_kube::PodObservation) -> Option<String> {
    if let Some(u) = &obs.unschedulable {
        return Some(format!(
            "The tunnel's connector cannot be placed on a node: {u}"
        ));
    }
    match &obs.state {
        ContainerState::Waiting { reason, message }
            if matches!(
                reason.as_str(),
                "ImagePullBackOff"
                    | "ErrImagePull"
                    | "InvalidImageName"
                    | "CrashLoopBackOff"
                    | "CreateContainerConfigError"
                    | "CreateContainerError"
            ) =>
        {
            let detail = if message.is_empty() {
                String::new()
            } else {
                format!(" ({message})")
            };
            Some(format!(
                "The tunnel's connector cannot start: {reason}{detail}. Check QUARK_CLOUDFLARED_IMAGE and the tunnel token, then run check."
            ))
        }
        _ => None,
    }
}

/// A connector an integration should have.
struct Wanted {
    plan: PodPlan,
    token: String,
    home: Home,
}

async fn drop_secret(state: &AppState, namespace: &str, id: &str) -> Result<(), ClusterError> {
    match state
        .cluster
        .delete_secret(namespace, &secret_name(id))
        .await
    {
        Ok(()) | Err(ClusterError::NotFound(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Makes the cluster's connectors match the integrations: creates missing pods and their
/// secrets, replaces pods whose token, settings or home changed, removes unwanted ones with
/// their secrets, records how each is doing and tells the gateway whom to believe for what.
pub async fn sync(state: &AppState) -> anyhow::Result<()> {
    let Some(ex) = Exposure::of(state) else {
        return Ok(());
    };
    // Integrations that want a connector, with their pod; and those that may not have one now.
    let mut wanted: HashMap<String, Wanted> = HashMap::new();
    let mut refused: HashMap<String, String> = HashMap::new();
    for row in state.store.integrations().await? {
        if !row.config.connector {
            continue;
        }
        let token = match tokens(state, &row) {
            Ok(t) => t.tunnel_token,
            Err(e) => {
                tracing::warn!(integration = %row.id, error = %e, "cannot open a tunnel token");
                None
            }
        };
        let Some(token) = token else { continue };
        match home(state, &row).await? {
            Ok(home) => {
                let plan = plan(state, &home.namespace, &row.id, &token);
                wanted.insert(row.id.clone(), Wanted { plan, token, home });
            }
            Err(why) => {
                refused.insert(row.id.clone(), why);
            }
        }
    }

    let existing = state.cluster.connectors().await?;
    let mut believed: HashMap<IpAddr, Vouches> = HashMap::new();
    let mut seen: HashMap<String, quark_kube::PodObservation> = HashMap::new();
    for pod in existing {
        let id = pod.labels.get(labels::ID).cloned().unwrap_or_default();
        let want = wanted.get(&id);
        let keep =
            want.is_some_and(|w| w.plan.name == pod.name && w.plan.namespace == pod.namespace);
        let finished = matches!(pod.phase.as_str(), "Succeeded" | "Failed");
        if !keep || finished {
            match state
                .cluster
                .delete_pod(&pod.namespace, &pod.name, 30, false)
                .await
            {
                Ok(()) | Err(ClusterError::NotFound(_)) => {}
                Err(e) => {
                    tracing::warn!(pod = %pod.name, error = %e, "cannot remove a tunnel connector")
                }
            }
            // A connector that no longer belongs in this namespace leaves no token behind.
            if !id.is_empty()
                && want.is_none_or(|w| w.plan.namespace != pod.namespace)
                && let Err(e) = drop_secret(state, &pod.namespace, &id).await
            {
                tracing::warn!(namespace = %pod.namespace, error = %e, "cannot remove a tunnel token's secret");
            }
            continue;
        }
        if pod.ready
            && let Some(w) = want
            && let Some(ip) = pod.pod_ip.as_deref().and_then(|s| s.parse::<IpAddr>().ok())
        {
            believed.insert(ip.to_canonical(), w.home.vouches.clone());
        }
        seen.insert(id, pod);
    }

    let mut touched = Vec::new();
    let mut came_up = false;
    for (id, w) in &wanted {
        let before = ex.health.get(id).connector;
        let now = match seen.get(id) {
            Some(pod) => match trouble(pod) {
                Some(m) => ConnectorState::Trouble(m),
                None if pod.ready => ConnectorState::Running,
                None => ConnectorState::Starting,
            },
            None => {
                let ns = &w.home.namespace;
                let data = BTreeMap::from([(SECRET_KEY.to_string(), w.token.as_bytes().to_vec())]);
                let made = async {
                    if let Some(labels) = &w.home.labels {
                        state.cluster.ensure_namespace(ns, labels).await?;
                    }
                    state
                        .cluster
                        .apply_secret(ns, &secret_name(id), &data)
                        .await?;
                    state.cluster.create_pod(&w.plan).await
                }
                .await;
                match made {
                    Ok(pod) => match trouble(&pod) {
                        Some(m) => ConnectorState::Trouble(m),
                        None if pod.ready => ConnectorState::Running,
                        None => ConnectorState::Starting,
                    },
                    Err(e) => ConnectorState::Trouble(format!(
                        "The tunnel's connector cannot be created: {}. Quark tries again on its own.",
                        e.to_string().trim_end_matches('.')
                    )),
                }
            }
        };
        if before != now {
            // Now something can answer through the tunnel: what a probe found before says
            // nothing any more, so it is asked again.
            if now == ConnectorState::Running {
                came_up = true;
            }
            ex.health.update(id, |f| f.connector = now);
            touched.push(id.clone());
        }
    }
    if came_up {
        ex.probe_now.notify_one();
    }
    for (id, why) in refused {
        let now = ConnectorState::Trouble(why);
        if ex.health.get(&id).connector != now {
            ex.health.update(&id, |f| f.connector = now);
            touched.push(id);
        }
    }
    ex.peers.set_connectors(believed);
    for id in touched {
        super::health::settle(state, &id).await?;
    }
    Ok(())
}

/// Removes the connector of integration `row` and its secret, wherever they are.
pub async fn remove(state: &AppState, row: &IntegrationRow) -> anyhow::Result<()> {
    let id = row.id.as_str();
    // Where the token's secret may be: with every pod, and where the connector would run now.
    let mut namespaces = BTreeSet::from([state.config.namespace.clone()]);
    if let Ok(home) = home(state, row).await? {
        namespaces.insert(home.namespace);
    }
    for pod in state.cluster.connectors().await? {
        if pod.labels.get(labels::ID).map(String::as_str) == Some(id) {
            match state
                .cluster
                .delete_pod(&pod.namespace, &pod.name, 0, true)
                .await
            {
                Ok(()) | Err(ClusterError::NotFound(_)) => {}
                Err(e) => {
                    return Err(anyhow::anyhow!(
                        "cannot remove the tunnel connector {}: {e}",
                        pod.name
                    ));
                }
            }
            namespaces.insert(pod.namespace);
        }
    }
    for ns in namespaces {
        drop_secret(state, &ns, id)
            .await
            .map_err(|e| anyhow::anyhow!("cannot remove the tunnel token's secret: {e}"))?;
    }
    if let Some(ex) = Exposure::of(state) {
        ex.health.update(id, |f| f.connector = ConnectorState::None);
    }
    Ok(())
}

/// Keeps connectors matching the integrations until the server stops.
pub async fn run(state: AppState) {
    let Some(ex) = Exposure::of(&state) else {
        return;
    };
    let mut stop = state.shutdown_signal();
    let mut tick = tokio::time::interval(EVERY);
    loop {
        tokio::select! {
            _ = AppState::stopping(&mut stop) => return,
            _ = tick.tick() => {}
            _ = ex.connectors_now.notified() => {}
        }
        if let Err(e) = sync(&state).await {
            tracing::warn!(error = %e, "cannot check the tunnel connectors");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_token_or_image_is_a_new_generation() {
        let a = generation("t1", "img:1", "auto", "http://gw");
        assert_eq!(a, generation("t1", "img:1", "auto", "http://gw"));
        assert_ne!(a, generation("t2", "img:1", "auto", "http://gw"));
        assert_ne!(a, generation("t1", "img:2", "auto", "http://gw"));
        assert_ne!(a, generation("t1", "img:1", "quic", "http://gw"));
    }
}
