use super::*;
use crate::build::{self, dns};
use futures::AsyncReadExt;
use k8s_openapi::api::{core::v1::*, node::v1::RuntimeClass};
use kube::{
    Api, Client, Config, ResourceExt,
    api::{DeleteParams, ListParams, LogParams, ObjectMeta, Patch, PatchParams, Preconditions},
    config::{KubeConfigOptions, Kubeconfig},
};
use serde::de::DeserializeOwned;
use std::{fmt::Debug, path::Path};

impl From<kube::Error> for ClusterError {
    fn from(error: kube::Error) -> Self {
        match error {
            kube::Error::Api(e) => match e.code {
                401 | 403 => Self::Forbidden(e.message),
                404 => Self::NotFound(e.message),
                409 if e.reason == "AlreadyExists" => Self::AlreadyExists(e.message),
                409 => Self::Conflict(e.message),
                408 | 429 | 500..=599 => Self::Unavailable(e.message),
                _ => Self::Invalid(e.message),
            },
            kube::Error::BuildRequest(e) => Self::Invalid(e.to_string()),
            e => Self::Unavailable(e.to_string()),
        }
    }
}

/// A kube-rs client with explicit configuration. Never infers a local context.
#[derive(Clone)]
pub struct KubeCluster {
    client: Client,
    config: ClusterConfig,
}

fn config_error(e: impl std::fmt::Display) -> ClusterError {
    ClusterError::Invalid(format!("Check the Kubernetes configuration. {e}"))
}

impl KubeCluster {
    /// Use an explicitly constructed client.
    pub fn new(client: Client, config: ClusterConfig) -> Self {
        Self { client, config }
    }

    /// Use only the pod's mounted service account and in-cluster endpoint.
    pub fn in_cluster(config: ClusterConfig) -> Result<Self> {
        let cfg = Config::incluster().map_err(config_error)?;
        Ok(Self::new(Client::try_from(cfg)?, config))
    }

    /// Use a specific file and named context. Neither is optional.
    pub async fn from_kubeconfig(
        path: impl AsRef<Path>,
        context: &str,
        config: ClusterConfig,
    ) -> Result<Self> {
        if context.trim().is_empty() {
            return Err(ClusterError::Invalid(
                "Specify a kubeconfig context.".into(),
            ));
        }
        let file = Kubeconfig::read_from(path).map_err(config_error)?;
        let options = KubeConfigOptions {
            context: Some(context.into()),
            ..Default::default()
        };
        let cfg = Config::from_custom_kubeconfig(file, &options)
            .await
            .map_err(config_error)?;
        Ok(Self::new(Client::try_from(cfg)?, config))
    }

    async fn write_secret(&self, ns: &str, name: &str, secret: Secret) -> Result<()> {
        let api = Api::<Secret>::namespaced(self.client.clone(), ns);
        api.patch(name, &PatchParams::apply("quark"), &Patch::Apply(secret))
            .await?;
        Ok(())
    }

    async fn read_metrics(&self, kind: &str) -> Result<observe::MetricList> {
        let request = http::Request::get(format!("/apis/metrics.k8s.io/v1beta1/{kind}"))
            .body(Vec::new())
            .map_err(config_error)?;
        Ok(self.client.request(request).await?)
    }
}

fn check(ns: &str, name: &str) -> Result<()> {
    dns(ns)?;
    dns(name)
}

fn ownership<K: ResourceExt>(object: &K) -> Result<()> {
    if object
        .labels()
        .get(labels::MANAGED_BY)
        .is_none_or(|v| v != labels::MANAGED_BY_VALUE)
    {
        return Err(ClusterError::AlreadyExists(format!(
            "{} is outside Quark's management.",
            object.name_any()
        )));
    }
    Ok(())
}

async fn remove<K: Clone + Debug + DeserializeOwned>(
    api: Api<K>,
    name: &str,
    params: DeleteParams,
) -> Result<()> {
    dns(name)?;
    match api.delete(name, &params).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(e)) if e.code == 404 => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[async_trait]
impl Cluster for KubeCluster {
    async fn health(&self) -> Result<String> {
        Ok(self.client.apiserver_version().await?.git_version)
    }

    async fn nodes(&self) -> Result<Vec<NodeObservation>> {
        Ok(
            watch::Snapshot::read(&self.client, &self.config.gpu_resource)
                .await?
                .nodes
                .into_values()
                .collect(),
        )
    }

    async fn runtime_classes(&self) -> Result<Vec<String>> {
        Ok(Api::<RuntimeClass>::all(self.client.clone())
            .list(&Default::default())
            .await?
            .into_iter()
            .map(|c| c.name_any())
            .collect())
    }

    async fn ensure_namespace(&self, ns: &str, labels: &Labels) -> Result<()> {
        dns(ns)?;
        let api = Api::<Namespace>::all(self.client.clone());
        let labels = build::managed(labels.clone());
        let obj = Namespace {
            metadata: ObjectMeta {
                name: Some(ns.into()),
                labels: Some(labels.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        match api
            .create(&Default::default(), &obj)
            .await
            .map_err(ClusterError::from)
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::AlreadyExists(_)) => {}
            Err(e) => return Err(e),
        }
        let current = api.get(ns).await?;
        ownership(&current)?;
        if current.metadata.deletion_timestamp.is_some() {
            return Err(ClusterError::Conflict(format!(
                "Namespace {ns} is terminating."
            )));
        }
        if !labels
            .iter()
            .all(|(k, v)| current.labels().get(k) == Some(v))
        {
            let patch = serde_json::json!({"metadata":{"resourceVersion":current.resource_version(),"labels":labels}});
            api.patch(ns, &Default::default(), &Patch::Merge(patch))
                .await?;
        }
        Ok(())
    }

    async fn delete_namespace(&self, ns: &str) -> Result<()> {
        dns(ns)?;
        let api = Api::<Namespace>::all(self.client.clone());
        let Some(obj) = api.get_opt(ns).await? else {
            return Ok(());
        };
        ownership(&obj)?;
        remove(
            api,
            ns,
            DeleteParams {
                preconditions: Some(Preconditions {
                    uid: obj.uid(),
                    resource_version: None,
                }),
                ..Default::default()
            },
        )
        .await
    }

    async fn create_pod(&self, plan: &PodPlan) -> Result<PodObservation> {
        let pod = build_pod(plan, &self.config)?;
        let api = Api::<Pod>::namespaced(self.client.clone(), &plan.namespace);
        match api
            .create(&Default::default(), &pod)
            .await
            .map_err(ClusterError::from)
        {
            Ok(obj) => Ok(observe::pod(obj)),
            Err(e @ ClusterError::AlreadyExists(_)) => {
                let current = api.get(&plan.name).await?;
                ownership(&current)?;
                if current.annotations().get(build::HASH) != pod.annotations().get(build::HASH) {
                    return Err(e);
                }
                if current.metadata.deletion_timestamp.is_some() {
                    return Err(ClusterError::Conflict(format!(
                        "Pod {} is terminating.",
                        plan.name
                    )));
                }
                Ok(observe::pod(current))
            }
            Err(e) => Err(e),
        }
    }

    async fn delete_pod(&self, ns: &str, name: &str, grace: u32, force: bool) -> Result<()> {
        check(ns, name)?;
        let api = Api::<Pod>::namespaced(self.client.clone(), ns);
        let Some(p) = api.get_opt(name).await? else {
            return Ok(());
        };
        ownership(&p)?;
        remove(
            api,
            name,
            DeleteParams {
                grace_period_seconds: Some(if force { 0 } else { grace }),
                preconditions: Some(Preconditions {
                    uid: p.uid(),
                    resource_version: None,
                }),
                ..Default::default()
            },
        )
        .await
    }

    async fn get_pod(&self, ns: &str, name: &str) -> Result<PodObservation> {
        check(ns, name)?;
        let obj = Api::<Pod>::namespaced(self.client.clone(), ns)
            .get(name)
            .await?;
        ownership(&obj)?;
        Ok(observe::pod(obj))
    }

    async fn list_pods(&self, id: Option<&str>) -> Result<Vec<PodObservation>> {
        let mut selector = format!(
            "{}={},{}!={}",
            labels::MANAGED_BY,
            labels::MANAGED_BY_VALUE,
            labels::KIND,
            crate::CONNECTOR_KIND
        );
        if let Some(id) = id {
            dns(id)?;
            selector.push_str(&format!(",{}={id}", labels::ID));
        }
        Ok(Api::<Pod>::all(self.client.clone())
            .list(&ListParams::default().labels(&selector))
            .await?
            .into_iter()
            .map(observe::pod)
            .collect())
    }

    async fn connectors(&self) -> Result<Vec<PodObservation>> {
        let selector = format!(
            "{}={},{}={}",
            labels::MANAGED_BY,
            labels::MANAGED_BY_VALUE,
            labels::KIND,
            crate::CONNECTOR_KIND
        );
        Ok(Api::<Pod>::all(self.client.clone())
            .list(&ListParams::default().labels(&selector))
            .await?
            .into_iter()
            .map(observe::pod)
            .collect())
    }

    fn watch(&self) -> EventStream {
        watch::watch(self.client.clone(), self.config.gpu_resource.clone())
    }

    async fn logs(&self, ns: &str, name: &str, options: LogOptions) -> Result<LogStream> {
        check(ns, name)?;
        let api = Api::<Pod>::namespaced(self.client.clone(), ns);
        let params = LogParams {
            container: Some(build::MAIN.into()),
            follow: options.follow,
            previous: options.previous,
            timestamps: options.timestamps,
            tail_lines: options.tail_lines.map(i64::from),
            since_seconds: options.since_seconds.map(i64::from),
            ..Default::default()
        };
        let mut reader = api.log_stream(name, &params).await?;
        Ok(Box::pin(async_stream::try_stream! {
            let mut buffer = [0u8; 8192];
            loop {
                let count = reader.read(&mut buffer).await
                    .map_err(|e| ClusterError::Unavailable(e.to_string()))?;
                if count == 0 {
                    break;
                }
                yield Bytes::copy_from_slice(&buffer[..count]);
            }
        }))
    }

    async fn apply_service(
        &self,
        ns: &str,
        name: &str,
        selector: &Labels,
        port: u16,
        headless: bool,
    ) -> Result<()> {
        let svc = build::service(ns, name, selector, port, headless)?;
        Api::<Service>::namespaced(self.client.clone(), ns)
            .patch(name, &PatchParams::apply("quark"), &Patch::Apply(svc))
            .await?;
        Ok(())
    }

    async fn delete_service(&self, ns: &str, name: &str) -> Result<()> {
        dns(ns)?;
        remove(
            Api::<Service>::namespaced(self.client.clone(), ns),
            name,
            Default::default(),
        )
        .await
    }

    async fn apply_secret(
        &self,
        ns: &str,
        name: &str,
        data: &BTreeMap<String, Vec<u8>>,
    ) -> Result<()> {
        self.write_secret(ns, name, build::secret(ns, name, data)?)
            .await
    }

    async fn apply_pull_secret(
        &self,
        ns: &str,
        name: &str,
        host: &str,
        user: &str,
        password: &str,
    ) -> Result<()> {
        self.write_secret(
            ns,
            name,
            build::pull_secret(ns, name, host, user, password)?,
        )
        .await
    }

    async fn delete_secret(&self, ns: &str, name: &str) -> Result<()> {
        dns(ns)?;
        remove(
            Api::<Secret>::namespaced(self.client.clone(), ns),
            name,
            Default::default(),
        )
        .await
    }

    async fn ensure_volume(
        &self,
        ns: &str,
        name: &str,
        size: Memory,
        class: Option<&str>,
    ) -> Result<()> {
        let claim = build::claim(ns, name, size, class)?;
        let api = Api::<PersistentVolumeClaim>::namespaced(self.client.clone(), ns);
        match api
            .create(&Default::default(), &claim)
            .await
            .map_err(ClusterError::from)
        {
            Ok(_) => Ok(()),
            Err(e @ ClusterError::AlreadyExists(_)) => {
                let existing = api.get(name).await?;
                ownership(&existing)?;
                if existing.metadata.deletion_timestamp.is_some() {
                    return Err(ClusterError::Conflict(format!(
                        "Claim {name} is terminating."
                    )));
                }
                let spec = existing.spec.ok_or_else(|| e.clone())?;
                let storage = spec
                    .resources
                    .and_then(|r| r.requests)
                    .and_then(|mut m| m.remove("storage"));
                if class.is_some() && spec.storage_class_name.as_deref() != class
                    || storage.and_then(|q| q.0.parse::<Memory>().ok()) != Some(size)
                {
                    return Err(e);
                }
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    async fn volume(&self, ns: &str, name: &str) -> Result<VolumeObservation> {
        check(ns, name)?;
        let claim = Api::<PersistentVolumeClaim>::namespaced(self.client.clone(), ns)
            .get(name)
            .await?;
        let bound = claim.status.and_then(|s| s.phase).as_deref() == Some("Bound");
        let node = if let Some(volume) = claim
            .spec
            .and_then(|s| s.volume_name)
            .filter(|v| !v.is_empty())
        {
            observe::affinity(
                Api::<PersistentVolume>::all(self.client.clone())
                    .get(&volume)
                    .await?,
            )
        } else {
            None
        };
        Ok(VolumeObservation { bound, node })
    }

    async fn delete_volume(&self, ns: &str, name: &str) -> Result<()> {
        check(ns, name)?;
        let api = Api::<PersistentVolumeClaim>::namespaced(self.client.clone(), ns);
        let Some(claim) = api.get_opt(name).await? else {
            return Ok(());
        };
        ownership(&claim)?;
        remove(
            api,
            name,
            DeleteParams {
                preconditions: Some(Preconditions {
                    uid: claim.uid(),
                    resource_version: None,
                }),
                ..Default::default()
            },
        )
        .await
    }

    async fn metrics(&self) -> Result<Option<Metrics>> {
        match tokio::try_join!(self.read_metrics("nodes"), self.read_metrics("pods")) {
            Ok((nodes, pods)) => Ok(Some(observe::metrics(nodes, pods)?)),
            Err(ClusterError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kube::error::ErrorResponse;

    #[test]
    fn classify_api_failures() {
        use ClusterError::*;
        let error = |code, reason: &str| {
            ClusterError::from(kube::Error::Api(ErrorResponse {
                status: "Failure".into(),
                message: "Details.".into(),
                reason: reason.into(),
                code,
            }))
        };
        assert!(matches!(error(404, "NotFound"), NotFound(_)));
        assert!(matches!(error(409, "AlreadyExists"), AlreadyExists(_)));
        assert!(matches!(error(409, "Conflict"), Conflict(_)));
        assert!(matches!(error(403, "Forbidden"), Forbidden(_)));
        assert_eq!(error(422, "Invalid"), Invalid("Details.".into()));
        for code in [408, 429, 500, 503, 504] {
            assert!(matches!(error(code, ""), Unavailable(_)))
        }
    }
}
