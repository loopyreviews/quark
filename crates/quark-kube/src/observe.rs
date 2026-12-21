use super::*;
use crate::build::{HOST, MAIN};
use k8s_openapi::{api::core::v1 as k, apimachinery::pkg::api::resource::Quantity};
use kube::ResourceExt;
use quark_model::{Cpu, labels};
use serde::Deserialize;

fn state(s: &k::ContainerState) -> ContainerState {
    if let Some(t) = &s.terminated {
        ContainerState::Terminated {
            exit_code: t.exit_code,
            reason: t.reason.clone().unwrap_or_default(),
            started_at: t.started_at.as_ref().map(|t| t.0),
            finished_at: t.finished_at.as_ref().map(|t| t.0),
        }
    } else if let Some(r) = &s.running {
        ContainerState::Running {
            since: r.started_at.as_ref().map(|t| t.0),
        }
    } else if let Some(w) = &s.waiting {
        ContainerState::Waiting {
            reason: w.reason.clone().unwrap_or_default(),
            message: w.message.clone().unwrap_or_default(),
        }
    } else {
        ContainerState::Unknown
    }
}

pub(crate) fn pod(p: k::Pod) -> PodObservation {
    let status = p.status.as_ref();
    let conditions = status
        .and_then(|s| s.conditions.as_deref())
        .unwrap_or_default();
    let c = status
        .and_then(|s| s.container_statuses.as_ref())
        .and_then(|v| v.iter().find(|c| c.name == MAIN));
    let unschedulable = conditions
        .iter()
        .find(|c| {
            c.type_ == "PodScheduled"
                && c.status == "False"
                && c.reason.as_deref() == Some("Unschedulable")
        })
        .map(|c| c.message.clone().unwrap_or_else(|| "Unschedulable".into()));
    PodObservation {
        name: p.name_any(),
        namespace: p.namespace().unwrap_or_default(),
        uid: p.uid().unwrap_or_default(),
        labels: p.metadata.labels.unwrap_or_default(),
        node: p.spec.and_then(|s| s.node_name),
        pod_ip: status.and_then(|s| s.pod_ip.clone()),
        host_ip: status.and_then(|s| s.host_ip.clone()),
        phase: status
            .and_then(|s| s.phase.clone())
            .unwrap_or_else(|| "Pending".into()),
        reason: status.and_then(|s| s.reason.clone()),
        state: c
            .and_then(|c| c.state.as_ref())
            .map(state)
            .unwrap_or(ContainerState::Unknown),
        last_state: c
            .and_then(|c| c.last_state.as_ref())
            .map(state)
            .filter(|s| s != &ContainerState::Unknown),
        restart_count: c.map_or(0, |c| c.restart_count.max(0) as u32),
        ready: conditions
            .iter()
            .any(|c| c.type_ == "Ready" && c.status == "True"),
        unschedulable,
        started_at: status.and_then(|s| s.start_time.as_ref()).map(|t| t.0),
        deletion_timestamp: p.metadata.deletion_timestamp.map(|t| t.0),
    }
}

type Quantities = BTreeMap<String, Quantity>;

// Kubernetes also uses nano/micro quantities for metrics and bare bytes for memory.
// Keep fractional units until converting to the model's millicores and MiB.
fn quantity(q: &Quantity) -> Result<f64> {
    let s = &q.0;
    let end = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let (n, suffix) = s.split_at(end);
    let invalid = || {
        ClusterError::Invalid(format!(
            "The cluster returned an invalid resource quantity {s:?}."
        ))
    };
    let scale = match suffix {
        "" => 1.,
        "n" => 1e-9,
        "u" => 1e-6,
        "m" => 1e-3,
        "k" | "K" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "E" => 1e18,
        "Ki" => 1024.,
        "Mi" => 1024_f64.powi(2),
        "Gi" => 1024_f64.powi(3),
        "Ti" => 1024_f64.powi(4),
        "Pi" => 1024_f64.powi(5),
        "Ei" => 1024_f64.powi(6),
        _ if suffix.starts_with(['e', 'E']) => {
            10_f64.powi(suffix[1..].parse().map_err(|_| invalid())?)
        }
        _ => return Err(invalid()),
    };
    let value = n.parse::<f64>().map_err(|_| invalid())? * scale;
    if !value.is_finite() {
        return Err(invalid());
    }
    Ok(value)
}

fn resources(map: Option<&Quantities>, gpu: &str, capacity: bool) -> Result<Resources> {
    let get = |key: &str| map.and_then(|m| m.get(key)).map_or(Ok(0.), quantity);
    // Round requests up and capacity down to avoid promising unavailable resources.
    let round = |n: f64| {
        if (n.round() - n).abs() < 1e-9 {
            n.round()
        } else if capacity {
            n.floor()
        } else {
            n.ceil()
        }
    };
    Ok(Resources {
        cpu: Cpu(round(get("cpu")? * 1000.) as u32),
        memory: Memory(round(get("memory")? / 1048576.) as u64),
        gpu: round(get(gpu)?) as u32,
    })
}

pub(crate) fn node(n: k::Node, gpu: &str) -> Result<NodeObservation> {
    let name = n.name_any();
    let s = n.status.unwrap_or_default();
    let system = s.node_info.unwrap_or_default();
    let address = s
        .addresses
        .unwrap_or_default()
        .into_iter()
        .find(|a| a.type_ == "InternalIP")
        .map(|a| a.address)
        .unwrap_or_default();
    Ok(NodeObservation {
        name,
        ready: s
            .conditions
            .unwrap_or_default()
            .iter()
            .any(|c| c.type_ == "Ready" && c.status == "True"),
        cordoned: n.spec.and_then(|s| s.unschedulable).unwrap_or(false),
        capacity: resources(s.capacity.as_ref(), gpu, true)?,
        allocatable: resources(s.allocatable.as_ref(), gpu, true)?,
        other: Resources::ZERO,
        labels: n.metadata.labels.unwrap_or_default(),
        info: NodeInfo {
            arch: system.architecture,
            os: system.operating_system,
            kubelet: system.kubelet_version,
            address,
        },
        runtime_version: system.container_runtime_version,
    })
}

pub(crate) fn managed(p: &k::Pod) -> bool {
    p.labels()
        .get(labels::MANAGED_BY)
        .is_some_and(|v| v == labels::MANAGED_BY_VALUE)
}

/// A connector pod: managed by Quark, but not a workload.
pub(crate) fn connector(p: &k::Pod) -> bool {
    managed(p)
        && p.labels()
            .get(labels::KIND)
            .is_some_and(|v| v == crate::CONNECTOR_KIND)
}

/// A job's or a service's pod, which the controllers track.
pub(crate) fn workload(p: &k::Pod) -> bool {
    managed(p) && !connector(p)
}

/// The node and requests of a running pod Quark's scheduler does not track itself: another
/// tenant's, or a connector's.
pub(crate) fn other(p: &k::Pod, gpu: &str) -> Result<Option<(String, Resources)>> {
    if workload(p) || p.status.as_ref().and_then(|s| s.phase.as_deref()) != Some("Running") {
        return Ok(None);
    }
    let Some(spec) = &p.spec else { return Ok(None) };
    let Some(name) = &spec.node_name else {
        return Ok(None);
    };
    let request = |c: &k::Container| {
        resources(
            c.resources.as_ref().and_then(|r| r.requests.as_ref()),
            gpu,
            false,
        )
    };
    // Restartable init containers continue alongside later init and app containers.
    let mut sidecars = Resources::ZERO;
    let mut peak = Resources::ZERO;
    let max = |a: Resources, b: Resources| Resources {
        cpu: a.cpu.max(b.cpu),
        memory: a.memory.max(b.memory),
        gpu: a.gpu.max(b.gpu),
    };
    for c in spec.init_containers.iter().flatten() {
        let r = request(c)?;
        peak = max(peak, sidecars.saturating_add(&r));
        if c.restart_policy.as_deref() == Some("Always") {
            sidecars = sidecars.saturating_add(&r)
        }
    }
    let mut total = sidecars;
    for c in &spec.containers {
        total = total.saturating_add(&request(c)?);
    }
    total = max(total, peak);
    if let Some(r) = spec.resources.as_ref().and_then(|r| r.requests.as_ref()) {
        let pod = resources(Some(r), gpu, false)?;
        if r.contains_key("cpu") {
            total.cpu = pod.cpu
        }
        if r.contains_key("memory") {
            total.memory = pod.memory
        }
    }
    Ok(Some((
        name.clone(),
        total.saturating_add(&resources(spec.overhead.as_ref(), gpu, false)?),
    )))
}

pub(crate) fn affinity(pv: k::PersistentVolume) -> Option<String> {
    let terms = pv.spec?.node_affinity?.required?.node_selector_terms;
    let mut unique = None;
    // Terms are ORed. A single constrained branch cannot pin the whole volume.
    for t in terms {
        let find = |items: Option<Vec<k::NodeSelectorRequirement>>, key: &str| {
            items?
                .into_iter()
                .find(|r| {
                    r.key == key
                        && r.operator == "In"
                        && r.values.as_ref().is_some_and(|v| v.len() == 1)
                })?
                .values?
                .pop()
        };
        let name =
            find(t.match_expressions, HOST).or_else(|| find(t.match_fields, "metadata.name"))?;
        if unique.as_ref().is_some_and(|n| n != &name) {
            return None;
        }
        unique = Some(name);
    }
    unique
}

#[derive(Deserialize, Debug)]
pub(crate) struct MetricList {
    items: Vec<Metric>,
}
#[derive(Deserialize, Debug)]
struct Metric {
    metadata: kube::api::ObjectMeta,
    usage: Option<Quantities>,
    #[serde(default)]
    containers: Vec<ContainerUsage>,
}
#[derive(Deserialize, Debug)]
struct ContainerUsage {
    usage: Quantities,
}

pub(crate) fn metrics(nodes: MetricList, pods: MetricList) -> Result<Metrics> {
    let mut result = Metrics::default();
    // Sum before rounding. Rounding each sidecar separately can inflate pod usage.
    fn usage<'a>(all: impl IntoIterator<Item = &'a Quantities>) -> Result<LiveUsage> {
        let (mut cpu, mut memory) = (0., 0.);
        for q in all {
            if let Some(v) = q.get("cpu") {
                cpu += quantity(v)?;
            }
            if let Some(v) = q.get("memory") {
                memory += quantity(v)?;
            }
        }
        Ok(LiveUsage {
            cpu: Cpu((cpu * 1000.).round() as u32),
            memory: Memory::from_bytes(memory.ceil() as u64),
        })
    }
    for n in nodes.items {
        if let (Some(name), Some(q)) = (n.metadata.name, n.usage) {
            result.nodes.insert(name, usage([&q])?);
        }
    }
    for p in pods.items {
        if let (Some(ns), Some(name)) = (p.metadata.namespace, p.metadata.name) {
            let total = usage(p.containers.iter().map(|c| &c.usage))?;
            result.pods.insert((ns, name), total);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_include_sidecars_init_peak_and_overhead() {
        let mut p:k::Pod=serde_json::from_value(json!({"spec":{"nodeName":"worker",
            "initContainers":[{"name":"proxy","restartPolicy":"Always","resources":{"requests":{"cpu":"100m"}}},{"name":"init","resources":{"requests":{"cpu":"1"}}}],
            "containers":[{"name":"task","resources":{"requests":{"cpu":"200m","memory":"1Gi","example.com/chip":"1"}}}],
            "overhead":{"memory":"1Ki"}},"status":{"phase":"Running"}})).unwrap();
        assert_eq!(
            other(&p, "example.com/chip").unwrap().unwrap().1,
            Resources::new(1100, 1025, 1)
        );
        p.metadata.labels = Some(build::managed(Labels::new()));
        assert!(other(&p, "example.com/chip").unwrap().is_none());
    }

    #[test]
    fn distinguish_container_and_pod_failure() {
        let p=pod(serde_json::from_value(json!({"status":{"phase":"Failed","reason":"DeadlineExceeded",
            "containerStatuses":[{"name":"main","image":"task","imageID":"id","ready":false,"restartCount":2,
            "state":{"terminated":{"exitCode":137,"reason":"Error"}},"lastState":{"terminated":{"exitCode":137,"reason":"OOMKilled"}}}],
            "conditions":[{"type":"PodScheduled","status":"False","reason":"Unschedulable","message":"No room."}]}})).unwrap());
        assert_eq!(p.reason.as_deref(), Some("DeadlineExceeded"));
        assert_eq!(p.restart_count, 2);
        assert_eq!(p.unschedulable.as_deref(), Some("No room."));
        assert!(matches!(p.state,ContainerState::Terminated{reason,..} if reason=="Error"));
        assert!(
            matches!(p.last_state,Some(ContainerState::Terminated{reason,..}) if reason=="OOMKilled")
        );
    }

    #[test]
    fn metrics_units() {
        let nodes=serde_json::from_value(json!({"items":[{"metadata":{"name":"worker"},"usage":{"cpu":"250000000n","memory":"1025Ki"}}]})).unwrap();
        let pods=serde_json::from_value(json!({"items":[{"metadata":{"namespace":"quark-ada","name":"job"},"containers":[{"usage":{"cpu":"500u","memory":"1048576"}},{"usage":{"cpu":"2m","memory":"1Mi"}}]}]})).unwrap();
        let m = metrics(nodes, pods).unwrap();
        assert_eq!(
            m.nodes["worker"],
            LiveUsage {
                cpu: Cpu(250),
                memory: Memory(2)
            }
        );
        assert_eq!(
            m.pods.values().next().unwrap(),
            &LiveUsage {
                cpu: Cpu(3),
                memory: Memory(2)
            }
        );
    }

    #[test]
    fn only_report_unambiguous_affinity() {
        let term =
            |name: &str| json!({"matchExpressions":[{"key":HOST,"operator":"In","values":[name]}]});
        let node = |terms: serde_json::Value| {
            affinity(
                serde_json::from_value(
                    json!({"spec":{"nodeAffinity":{"required":{"nodeSelectorTerms":terms}}}}),
                )
                .unwrap(),
            )
        };
        assert_eq!(node(json!([term("worker")])), Some("worker".into()));
        assert_eq!(node(json!([term("worker"), term("another")])), None);
        assert_eq!(node(json!([term("worker"), {}])), None);
    }
}
