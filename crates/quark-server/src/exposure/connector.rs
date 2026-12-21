//! Tunnel connectors: one `cloudflared` pod per integration that has a tunnel token, in Quark's
//! own namespace, built through the cluster adapter like every other pod.
//!
//! The token reaches the pod through a Kubernetes secret (`quark-tunnel-<integration id>`, key
//! `token`) as `TUNNEL_TOKEN`, never as an argument, so it is not visible in the pod's spec or
//! its process list. The pod runs as an unprivileged user with a read-only root filesystem and no
//! capabilities (see `quark-kube`), and sends everything to `QUARK_GATEWAY_TUNNEL_TARGET`, the
//! public gateway, through the tunnel's remotely managed routes.
//!
//! The pod's name carries a number derived from the token and the settings, so a new token or a
//! new image replaces the pod rather than leaving the old one running. A loop puts back a pod
//! that disappeared, removes pods nobody wants, and tells the gateway the connectors' addresses,
//! whose forwarding headers the public gateway believes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::time::Duration;

use quark_kube::{ContainerState, PodPlan, PodRole, ReadinessProbe, RestartPolicy, SecretEnv};
use quark_model::Resources;
use quark_model::labels;
use sha2::{Digest, Sha256};

use super::Exposure;
use super::health::ConnectorState;
use super::integrations::tokens;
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

/// The connector pod of an integration.
pub fn plan(state: &AppState, integration_id: &str, token: &str) -> PodPlan {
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
        namespace: state.config.namespace.clone(),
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

/// Makes the cluster's connectors match the integrations: creates missing pods and their
/// secrets, replaces pods whose token or settings changed, removes unwanted ones, and records
/// how each is doing.
pub async fn sync(state: &AppState) -> anyhow::Result<()> {
    let Some(ex) = Exposure::of(state) else {
        return Ok(());
    };
    let ns = state.config.namespace.clone();
    // Integrations that want a connector, with their pod.
    let mut wanted: HashMap<String, (PodPlan, String)> = HashMap::new();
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
        if let Some(token) = token {
            wanted.insert(row.id.clone(), (plan(state, &row.id, &token), token));
        }
    }

    let existing = state.cluster.connectors().await?;
    let mut ips: HashSet<IpAddr> = HashSet::new();
    let mut seen: HashMap<String, quark_kube::PodObservation> = HashMap::new();
    for pod in existing {
        let id = pod.labels.get(labels::ID).cloned().unwrap_or_default();
        let keep = wanted
            .get(&id)
            .is_some_and(|(p, _)| p.name == pod.name && p.namespace == pod.namespace);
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
            continue;
        }
        if pod.ready
            && let Some(ip) = pod.pod_ip.as_deref().and_then(|s| s.parse::<IpAddr>().ok())
        {
            ips.insert(ip.to_canonical());
        }
        seen.insert(id, pod);
    }

    if !wanted.is_empty()
        && let Err(e) = state.cluster.ensure_namespace(&ns, &BTreeMap::new()).await
    {
        tracing::warn!(namespace = %ns, error = %e, "cannot make sure Quark's namespace exists");
    }
    let mut touched = Vec::new();
    for (id, (plan, token)) in &wanted {
        let before = ex.health.get(id).connector;
        let now = match seen.get(id) {
            Some(pod) => match trouble(pod) {
                Some(m) => ConnectorState::Trouble(m),
                None if pod.ready => ConnectorState::Running,
                None => ConnectorState::Starting,
            },
            None => {
                let data = BTreeMap::from([(SECRET_KEY.to_string(), token.as_bytes().to_vec())]);
                let made = async {
                    state
                        .cluster
                        .apply_secret(&ns, &secret_name(id), &data)
                        .await?;
                    state.cluster.create_pod(plan).await
                }
                .await;
                match made {
                    Ok(pod) => match trouble(&pod) {
                        Some(m) => ConnectorState::Trouble(m),
                        None if pod.ready => ConnectorState::Running,
                        None => ConnectorState::Starting,
                    },
                    Err(e) => ConnectorState::Trouble(format!(
                        "The tunnel's connector cannot be created: {e}. Quark tries again on its own."
                    )),
                }
            }
        };
        if before != now {
            ex.health.update(id, |f| f.connector = now);
            touched.push(id.clone());
        }
    }
    ex.peers.set_connectors(ips);
    for id in touched {
        super::health::settle(state, &id).await?;
    }
    Ok(())
}

/// Removes the connector of integration `id` and its secret.
pub async fn remove(state: &AppState, id: &str) -> anyhow::Result<()> {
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
        }
    }
    match state
        .cluster
        .delete_secret(&state.config.namespace, &secret_name(id))
        .await
    {
        Ok(()) | Err(ClusterError::NotFound(_)) => {}
        Err(e) => {
            return Err(anyhow::anyhow!(
                "cannot remove the tunnel token's secret: {e}"
            ));
        }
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
