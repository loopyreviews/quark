use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use k8s_openapi::{
    ByteString,
    api::core::v1 as k,
    apimachinery::pkg::{api::resource::Quantity, util::intstr::IntOrString},
};
use kube::api::ObjectMeta;
use quark_model::{IdKind, ids::is_id};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const MAIN: &str = "main";
pub(crate) const HOST: &str = "kubernetes.io/hostname";
pub(crate) const HASH: &str = "quark.dev/plan-sha256";

pub(crate) fn dns(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 63
        || name.starts_with('-')
        || name.ends_with('-')
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err(ClusterError::Invalid(format!(
            "Use a DNS label of at most 63 characters for {name:?}."
        )));
    }
    Ok(())
}

pub(crate) fn managed(mut labels: Labels) -> Labels {
    labels.insert(labels::MANAGED_BY.into(), labels::MANAGED_BY_VALUE.into());
    labels
}

fn metadata(ns: &str, name: &str) -> Result<ObjectMeta> {
    dns(ns)?;
    dns(name)?;
    Ok(ObjectMeta {
        name: Some(name.into()),
        namespace: Some(ns.into()),
        labels: Some(managed(Labels::new())),
        ..Default::default()
    })
}

fn workload_labels(plan: &PodPlan) -> Result<Labels> {
    // The id kind the id label must have, its name in messages, and the kind label.
    let (kind, key, kind_label) = match (plan.role, plan.restart_policy) {
        (PodRole::Workload, RestartPolicy::Never) => (IdKind::Job, "job", "job"),
        (PodRole::Workload, RestartPolicy::Always) => (IdKind::Service, "service", "service"),
        (PodRole::Connector, RestartPolicy::Always) => {
            (IdKind::Integration, "integration", CONNECTOR_KIND)
        }
        (PodRole::Connector, RestartPolicy::Never) => {
            return Err(ClusterError::Invalid(
                "A connector pod restarts always; use RestartPolicy::Always.".into(),
            ));
        }
    };
    let id = plan
        .labels
        .get(labels::ID)
        .filter(|id| is_id(kind, id))
        .ok_or_else(|| ClusterError::Invalid(format!("Provide a valid {key} id label.")))?;
    let suffix = plan
        .name
        .strip_prefix(id)
        .and_then(|s| s.strip_prefix('-'))
        .and_then(|s| s.split_once('-'));
    if !suffix.is_some_and(|(a, b)| {
        [a, b]
            .iter()
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u32>().is_ok())
    }) {
        return Err(ClusterError::Invalid(format!(
            "Use {id}-<attempt or generation>-<index> as the pod name."
        )));
    }
    let mut labels = managed(plan.labels.clone());
    labels.insert(labels::KIND.into(), kind_label.into());
    if labels.keys().any(|k| {
        !matches!(
            k.as_str(),
            labels::MANAGED_BY
                | labels::KIND
                | labels::ID
                | labels::OWNER
                | labels::ATTEMPT
                | labels::NAME
                | labels::PIPELINE
        )
    }) {
        return Err(ClusterError::Invalid(
            "Only controller workload labels are allowed on pods.".into(),
        ));
    }
    Ok(labels)
}

fn optional<T>(v: Vec<T>) -> Option<Vec<T>> {
    (!v.is_empty()).then_some(v)
}

/// The user a connector runs as: the `nonroot` user of distroless images, which the
/// `cloudflared` image uses.
pub(crate) const CONNECTOR_USER: i64 = 65532;

fn security_context(role: PodRole) -> k::SecurityContext {
    let base = k::SecurityContext {
        allow_privilege_escalation: Some(false),
        seccomp_profile: Some(k::SeccompProfile {
            type_: "RuntimeDefault".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    match role {
        PodRole::Workload => base,
        // A connector is Quark's own software with a known image: it gets nothing it does not
        // need, so a compromised connector cannot write to its filesystem or gain privileges.
        PodRole::Connector => k::SecurityContext {
            run_as_non_root: Some(true),
            run_as_user: Some(CONNECTOR_USER),
            run_as_group: Some(CONNECTOR_USER),
            read_only_root_filesystem: Some(true),
            capabilities: Some(k::Capabilities {
                drop: Some(vec!["ALL".into()]),
                ..Default::default()
            }),
            ..base
        },
    }
}

/// Build a bare, pinned, single-container pod using operator settings only for
/// extended resources and native execution. No Kubernetes fragments are accepted.
pub fn build_pod(plan: &PodPlan, config: &ClusterConfig) -> Result<k::Pod> {
    use ClusterError::Invalid;
    let mut metadata = metadata(&plan.namespace, &plan.name)?;
    metadata.labels = Some(workload_labels(plan)?);
    if let Some(node) = &plan.node {
        dns(node)?;
    }
    for name in [&plan.hostname, &plan.subdomain, &plan.image_pull_secret]
        .into_iter()
        .flatten()
    {
        dns(name)?;
    }
    let (image, runtime_class_name) = match plan.runtime {
        Runtime::Native => {
            let class = config.native_runtime_class.as_deref().ok_or_else(|| {
                Invalid("Configure a native runtime class before starting a native job.".into())
            })?;
            dns(class)?;
            if plan.command.first().is_none_or(|s| s.trim().is_empty())
                || !plan.volumes.is_empty()
                || plan.restart_policy != RestartPolicy::Never
            {
                return Err(Invalid(
                    "Native execution requires a job with a command and no volumes.".into(),
                ));
            }
            (&config.native_image, Some(class.into()))
        }
        Runtime::Container => (&plan.image, None),
    };
    if image.trim().is_empty() || plan.resources.cpu.is_zero() || plan.resources.memory.is_zero() {
        return Err(Invalid(
            "Provide an image and positive CPU and memory limits.".into(),
        ));
    }
    let (policy, deadline) = match (plan.restart_policy, plan.deadline_seconds) {
        (RestartPolicy::Always, None) => ("Always", None),
        (RestartPolicy::Never, None) => ("Never", None),
        (RestartPolicy::Never, Some(n)) if n > 0 && n <= i64::MAX as u64 => {
            ("Never", Some(n as i64))
        }
        _ => {
            return Err(Invalid(
                "Only jobs may specify a deadline in positive whole seconds.".into(),
            ));
        }
    };
    let requests = BTreeMap::from([
        ("cpu".into(), Quantity(plan.resources.cpu.to_string())),
        ("memory".into(), Quantity(plan.resources.memory.to_string())),
    ]);
    let mut limits = requests.clone();
    if plan.resources.gpu > 0 {
        if !config.gpu_resource.contains('/') {
            return Err(Invalid("Configure a qualified GPU resource name.".into()));
        }
        limits.insert(
            config.gpu_resource.clone(),
            Quantity(plan.resources.gpu.to_string()),
        );
    }
    let mut env: Vec<_> = plan
        .env
        .iter()
        .map(|(name, value)| k::EnvVar {
            name: name.clone(),
            value: Some(value.clone()),
            ..Default::default()
        })
        .collect();
    for s in &plan.secrets {
        dns(&s.secret)?;
        if s.key.is_empty() || env.iter().any(|e| e.name == s.env) {
            return Err(Invalid(
                "Provide a secret key and a unique environment variable.".into(),
            ));
        }
        env.push(k::EnvVar {
            name: s.env.clone(),
            value_from: Some(k::EnvVarSource {
                secret_key_ref: Some(k::SecretKeySelector {
                    name: s.secret.clone(),
                    key: s.key.clone(),
                    optional: Some(false),
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    let mut volumes = Vec::new();
    let mut mounts = Vec::new();
    let mut paths = BTreeSet::new();
    let mut names = BTreeSet::new();
    for v in &plan.volumes {
        dns(&v.name)?;
        let path = std::path::Path::new(&v.path);
        if !path.is_absolute()
            || path.parent().is_none()
            || v.path.split('/').any(|p| p == "..")
            || !paths.insert(path)
            || !names.insert(&v.name)
        {
            return Err(Invalid(
                "Use unique claims and absolute non-root mount paths without '..'.".into(),
            ));
        }
        volumes.push(k::Volume {
            name: v.name.clone(),
            persistent_volume_claim: Some(k::PersistentVolumeClaimVolumeSource {
                claim_name: v.name.clone(),
                read_only: Some(v.read_only),
            }),
            ..Default::default()
        });
        mounts.push(k::VolumeMount {
            name: v.name.clone(),
            mount_path: v.path.clone(),
            read_only: Some(v.read_only),
            ..Default::default()
        });
    }
    if plan.ports.contains(&0)
        || plan
            .readiness
            .as_ref()
            .is_some_and(|p| p.port == 0 || !p.path.starts_with('/'))
    {
        return Err(Invalid(
            "Use nonzero ports and an absolute HTTP probe path.".into(),
        ));
    }
    let container = k::Container {
        name: MAIN.into(),
        image: Some(image.clone()),
        command: optional(plan.command.clone()),
        args: optional(plan.args.clone()),
        working_dir: plan.working_dir.clone(),
        env: optional(env),
        volume_mounts: optional(mounts),
        resources: Some(k::ResourceRequirements {
            requests: Some(requests),
            limits: Some(limits),
            ..Default::default()
        }),
        ports: optional(
            plan.ports
                .iter()
                .map(|&port| k::ContainerPort {
                    container_port: port.into(),
                    ..Default::default()
                })
                .collect(),
        ),
        readiness_probe: plan.readiness.as_ref().map(|p| k::Probe {
            http_get: Some(k::HTTPGetAction {
                path: Some(p.path.clone()),
                port: IntOrString::Int(p.port.into()),
                ..Default::default()
            }),
            ..Default::default()
        }),
        security_context: Some(security_context(plan.role)),
        ..Default::default()
    };
    let spec = k::PodSpec {
        containers: vec![container],
        node_selector: plan
            .node
            .as_ref()
            .map(|node| BTreeMap::from([(HOST.into(), node.clone())])),
        restart_policy: Some(policy.into()),
        active_deadline_seconds: deadline,
        termination_grace_period_seconds: Some(30),
        runtime_class_name,
        automount_service_account_token: Some(false),
        enable_service_links: Some(false),
        hostname: plan.hostname.clone(),
        subdomain: plan.subdomain.clone(),
        volumes: optional(volumes),
        image_pull_secrets: plan
            .image_pull_secret
            .as_ref()
            .map(|name| vec![k::LocalObjectReference { name: name.clone() }]),
        ..Default::default()
    };
    // Admission defaults and scheduling mutate the stored spec. Compare the original
    // intent on replay without storing a second copy of the environment.
    let bytes = serde_json::to_vec(&(&metadata, &spec)).map_err(|e| Invalid(e.to_string()))?;
    metadata.annotations = Some(BTreeMap::from([(
        HASH.into(),
        format!("{:x}", Sha256::digest(bytes)),
    )]));
    Ok(k::Pod {
        metadata,
        spec: Some(spec),
        ..Default::default()
    })
}

pub(crate) fn service(
    ns: &str,
    name: &str,
    selector: &Labels,
    port: u16,
    headless: bool,
) -> Result<k::Service> {
    if port == 0 || selector.is_empty() {
        return Err(ClusterError::Invalid(
            "Provide a non-empty selector and a nonzero service port.".into(),
        ));
    }
    Ok(k::Service {
        metadata: metadata(ns, name)?,
        spec: Some(k::ServiceSpec {
            type_: Some("ClusterIP".into()),
            cluster_ip: headless.then(|| "None".into()),
            publish_not_ready_addresses: Some(headless),
            selector: Some(selector.clone()),
            ports: Some(vec![k::ServicePort {
                port: port.into(),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        ..Default::default()
    })
}

pub(crate) fn secret(ns: &str, name: &str, data: &BTreeMap<String, Vec<u8>>) -> Result<k::Secret> {
    Ok(k::Secret {
        metadata: metadata(ns, name)?,
        type_: Some("Opaque".into()),
        data: Some(
            data.iter()
                .map(|(k, v)| (k.clone(), ByteString(v.clone())))
                .collect(),
        ),
        ..Default::default()
    })
}

pub(crate) fn pull_secret(
    ns: &str,
    name: &str,
    host: &str,
    user: &str,
    password: &str,
) -> Result<k::Secret> {
    let auth = STANDARD.encode(format!("{user}:{password}"));
    let json = serde_json::json!({"auths":{(host):{"auth":auth}}});
    let mut s = secret(
        ns,
        name,
        &BTreeMap::from([(".dockerconfigjson".into(), json.to_string().into_bytes())]),
    )?;
    s.type_ = Some("kubernetes.io/dockerconfigjson".into());
    Ok(s)
}

pub(crate) fn claim(
    ns: &str,
    name: &str,
    size: Memory,
    class: Option<&str>,
) -> Result<k::PersistentVolumeClaim> {
    if size.is_zero() {
        return Err(ClusterError::Invalid(
            "Provide a positive claim size.".into(),
        ));
    }
    Ok(k::PersistentVolumeClaim {
        metadata: metadata(ns, name)?,
        spec: Some(k::PersistentVolumeClaimSpec {
            access_modes: Some(vec!["ReadWriteOnce".into()]),
            storage_class_name: class.map(String::from),
            resources: Some(k::VolumeResourceRequirements {
                requests: Some(BTreeMap::from([(
                    "storage".into(),
                    Quantity(size.to_string()),
                )])),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn plan() -> PodPlan {
        PodPlan {
            namespace: "quark-ada".into(),
            node: Some("worker".into()),
            image: "example.com/ada/train:1".into(),
            resources: Resources::new(250, 128, 2),
            deadline_seconds: Some(60),
            command: vec!["train".into()],
            args: vec!["fast".into()],
            working_dir: Some("/work".into()),
            env: Labels::from([("A".into(), "b".into())]),
            secrets: vec![SecretEnv {
                env: "KEY".into(),
                secret: "data".into(),
                key: "value".into(),
            }],
            volumes: vec![VolumeMount {
                name: "models".into(),
                path: "/models".into(),
                read_only: true,
                size: None,
            }],
            ports: vec![8080],
            readiness: Some(ReadinessProbe {
                port: 8080,
                path: "/health".into(),
            }),
            image_pull_secret: Some("pull".into()),
            hostname: Some("worker".into()),
            subdomain: Some("train".into()),
            ..PodPlan::new("j-4kz7n2qf8m", 1, 0, RestartPolicy::Never)
        }
    }

    #[test]
    fn pinned_and_isolated() {
        let pod = build_pod(
            &plan(),
            &ClusterConfig {
                gpu_resource: "example.com/chip".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(pod.metadata.name.unwrap(), "j-4kz7n2qf8m-1-0");
        assert_eq!(pod.metadata.labels.unwrap()[labels::MANAGED_BY], "quark");
        let s = pod.spec.unwrap();
        assert_eq!(s.restart_policy.as_deref(), Some("Never"));
        assert_eq!(s.active_deadline_seconds, Some(60));
        assert_eq!(s.termination_grace_period_seconds, Some(30));
        assert_eq!(
            s.node_selector.unwrap(),
            Labels::from([(HOST.into(), "worker".into())])
        );
        assert!(s.tolerations.is_none() && s.node_name.is_none() && s.runtime_class_name.is_none());
        assert!(
            s.host_network.is_none()
                && s.host_pid.is_none()
                && s.host_ipc.is_none()
                && s.share_process_namespace.is_none()
        );
        assert_eq!(s.automount_service_account_token, Some(false));
        assert_eq!(s.enable_service_links, Some(false));
        let c = &s.containers[0];
        let sc = c.security_context.as_ref().unwrap();
        assert!(sc.privileged.is_none() && sc.capabilities.is_none());
        assert_eq!(sc.allow_privilege_escalation, Some(false));
        assert_eq!(sc.seccomp_profile.as_ref().unwrap().type_, "RuntimeDefault");
        let r = c.resources.as_ref().unwrap();
        let limits = r.limits.as_ref().unwrap();
        for (key, value) in [("cpu", "250m"), ("memory", "128Mi")] {
            assert_eq!(limits[key].0, value);
            assert_eq!(r.requests.as_ref().unwrap()[key], limits[key]);
        }
        assert_eq!(limits["example.com/chip"].0, "2");
        let v = &s.volumes.unwrap()[0];
        assert!(v.host_path.is_none());
        assert_eq!(
            v.persistent_volume_claim.as_ref().unwrap().claim_name,
            "models"
        );
        assert_eq!(c.volume_mounts.as_ref().unwrap()[0].read_only, Some(true));
        assert_eq!(
            c.env.as_ref().unwrap()[1]
                .value_from
                .as_ref()
                .unwrap()
                .secret_key_ref
                .as_ref()
                .unwrap()
                .key,
            "value"
        );
    }

    #[test]
    fn native_requires_operator_configuration_and_command() {
        let mut p = plan();
        p.runtime = Runtime::Native;
        p.volumes.clear();
        assert!(build_pod(&p, &Default::default()).is_err());
        let cfg = ClusterConfig {
            native_runtime_class: Some("trusted".into()),
            native_image: "placeholder:1".into(),
            ..Default::default()
        };
        let spec = build_pod(&p, &cfg).unwrap().spec.unwrap();
        assert_eq!(spec.runtime_class_name.as_deref(), Some("trusted"));
        assert_eq!(spec.containers[0].image.as_deref(), Some("placeholder:1"));
        p.command.clear();
        assert!(build_pod(&p, &cfg).is_err());
    }

    #[test]
    fn identity_and_names_are_checked() {
        let mut p = plan();
        p.node = None;
        assert!(
            build_pod(&p, &Default::default())
                .unwrap()
                .spec
                .unwrap()
                .node_selector
                .is_none()
        );
        for bad in ["", "Ada", "a.b", "a/../b", "-ada", "ada-", &"a".repeat(64)] {
            assert!(dns(bad).is_err())
        }
        p.name = "j-0123456789-1-0".into();
        assert!(build_pod(&p, &Default::default()).is_err());
        p = plan();
        p.volumes[0].path = "/data/../etc".into();
        assert!(build_pod(&p, &Default::default()).is_err());
        p = plan();
        p.labels.insert("other".into(), "value".into());
        assert!(build_pod(&p, &Default::default()).is_err());
        let service = PodPlan {
            namespace: "quark-ada".into(),
            node: Some("worker".into()),
            image: "web:1".into(),
            resources: Resources::new(100, 128, 0),
            ..PodPlan::new("s-8d2k5v9x1c", 3, 0, RestartPolicy::Always)
        };
        let s = build_pod(&service, &Default::default())
            .unwrap()
            .spec
            .unwrap();
        assert_eq!(s.restart_policy.as_deref(), Some("Always"));
        assert!(s.active_deadline_seconds.is_none());
    }

    #[test]
    fn only_reviewed_paths_in_serialized_spec() {
        fn walk(value: &Value, path: &str) {
            match value {
                Value::Array(a) => {
                    for v in a {
                        walk(v, path)
                    }
                }
                Value::Object(o) => {
                    let allowed = match path {
                        "" => {
                            "containers nodeSelector restartPolicy activeDeadlineSeconds terminationGracePeriodSeconds automountServiceAccountToken enableServiceLinks hostname subdomain volumes imagePullSecrets runtimeClassName"
                        }
                        ".nodeSelector" => HOST,
                        ".containers" => {
                            "name image command args workingDir env volumeMounts resources ports readinessProbe securityContext"
                        }
                        ".containers.env" => "name value valueFrom",
                        ".containers.env.valueFrom" => "secretKeyRef",
                        ".containers.env.valueFrom.secretKeyRef" => "name key optional",
                        ".containers.volumeMounts" => "name mountPath readOnly",
                        ".containers.resources" => "requests limits",
                        ".containers.resources.requests" => "cpu memory",
                        ".containers.resources.limits" => "cpu memory nvidia.com/gpu",
                        ".containers.ports" => "containerPort",
                        ".containers.readinessProbe" => "httpGet",
                        ".containers.readinessProbe.httpGet" => "path port",
                        ".containers.securityContext" => "allowPrivilegeEscalation seccompProfile",
                        ".containers.securityContext.seccompProfile" => "type",
                        ".volumes" => "name persistentVolumeClaim",
                        ".volumes.persistentVolumeClaim" => "claimName readOnly",
                        ".imagePullSecrets" => "name",
                        _ => panic!("Unexpected object at {path}"),
                    };
                    for (k, v) in o {
                        assert!(allowed.split_whitespace().any(|s| s == k), "{path}.{k}");
                        walk(v, &format!("{path}.{k}"))
                    }
                }
                _ => {}
            }
        }
        let mut p = plan();
        let config = ClusterConfig {
            native_runtime_class: Some("trusted".into()),
            ..Default::default()
        };
        for runtime in [Runtime::Container, Runtime::Native] {
            p.runtime = runtime;
            walk(
                &serde_json::to_value(build_pod(&p, &config).unwrap().spec).unwrap(),
                "",
            );
            p.volumes.clear();
        }
    }

    fn connector() -> PodPlan {
        PodPlan {
            namespace: "quark".into(),
            image: "cloudflare/cloudflared:2026.12.2".into(),
            resources: Resources::new(100, 128, 0),
            command: vec!["cloudflared".into()],
            args: vec!["tunnel".into(), "run".into()],
            secrets: vec![SecretEnv {
                env: "TUNNEL_TOKEN".into(),
                secret: "quark-tunnel-int-4kz7n2qf8m".into(),
                key: "token".into(),
            }],
            readiness: Some(ReadinessProbe {
                port: 2000,
                path: "/ready".into(),
            }),
            ports: vec![2000],
            role: PodRole::Connector,
            ..PodPlan::new("int-4kz7n2qf8m", 7, 0, RestartPolicy::Always)
        }
    }

    #[test]
    fn connectors_are_labelled_and_locked_down() {
        let pod = build_pod(&connector(), &ClusterConfig::default()).unwrap();
        let labels = pod.metadata.labels.clone().unwrap();
        assert_eq!(labels[labels::KIND], CONNECTOR_KIND);
        assert_eq!(labels[labels::ID], "int-4kz7n2qf8m");
        assert_eq!(pod.metadata.name.as_deref(), Some("int-4kz7n2qf8m-7-0"));
        let spec = pod.spec.unwrap();
        assert!(spec.node_selector.is_none(), "Kubernetes places connectors");
        assert_eq!(spec.automount_service_account_token, Some(false));
        let c = &spec.containers[0];
        let sc = c.security_context.as_ref().unwrap();
        assert_eq!(sc.run_as_non_root, Some(true));
        assert_eq!(sc.run_as_user, Some(CONNECTOR_USER));
        assert_eq!(sc.read_only_root_filesystem, Some(true));
        assert_eq!(sc.allow_privilege_escalation, Some(false));
        assert_eq!(
            sc.capabilities.as_ref().unwrap().drop.as_deref(),
            Some(&["ALL".to_string()][..])
        );
        let env = c.env.as_ref().unwrap();
        assert!(env[0].value.is_none(), "the token comes from a secret");
        assert_eq!(
            env[0]
                .value_from
                .as_ref()
                .unwrap()
                .secret_key_ref
                .as_ref()
                .unwrap()
                .name,
            "quark-tunnel-int-4kz7n2qf8m"
        );

        // A workload's pod keeps the image's own user.
        let pod = build_pod(&plan(), &ClusterConfig::default()).unwrap();
        let sc = pod.spec.unwrap().containers[0]
            .security_context
            .clone()
            .unwrap();
        assert!(sc.run_as_user.is_none() && sc.read_only_root_filesystem.is_none());
    }

    #[test]
    fn connectors_need_an_integration_id_and_restart_always() {
        let mut p = connector();
        p.labels.insert(labels::ID.into(), "s-4kz7n2qf8m".into());
        p.name = "s-4kz7n2qf8m-7-0".into();
        assert!(matches!(
            build_pod(&p, &ClusterConfig::default()),
            Err(ClusterError::Invalid(m)) if m.contains("integration")
        ));
        let mut p = connector();
        p.restart_policy = RestartPolicy::Never;
        assert!(build_pod(&p, &ClusterConfig::default()).is_err());
        // An integration id cannot pass as a service's pod.
        let mut p = connector();
        p.role = PodRole::Workload;
        assert!(build_pod(&p, &ClusterConfig::default()).is_err());
    }
}
