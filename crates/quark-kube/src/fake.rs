//! The fake uses the same validation and Kubernetes builders as the real adapter.
//! No code here launches a shell or executes a workload command.
use super::*;
use crate::watch::Snapshot;
use k8s_openapi::api::core::v1::{Secret, Service};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    sync::broadcast,
    time::{Instant, sleep_until},
};
use uuid::Uuid;

macro_rules! operations {
    ($($name:ident),*)=>{
        /// Cluster method to fail on its next invocation.
        #[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
        pub enum Operation {
            $(#[doc=concat!("Fail the ",stringify!($name)," operation.")] $name),*
        }
    }
}
operations!(
    Health,
    Nodes,
    RuntimeClasses,
    EnsureNamespace,
    DeleteNamespace,
    CreatePod,
    DeletePod,
    GetPod,
    ListPods,
    Logs,
    ApplyService,
    DeleteService,
    ApplySecret,
    ApplyPullSecret,
    DeleteSecret,
    EnsureVolume,
    Volume,
    DeleteVolume,
    Metrics
);

type Key = (String, String);
fn key(ns: &str, name: &str) -> Key {
    (ns.into(), name.into())
}
fn missing(k: &Key) -> ClusterError {
    ClusterError::NotFound(format!("{}/{} does not exist.", k.0, k.1))
}
fn exists(k: &Key) -> ClusterError {
    ClusterError::AlreadyExists(format!("{}/{} has different settings.", k.0, k.1))
}

#[derive(Clone)]
struct Line(DateTime<Utc>, Bytes);
impl Line {
    fn bytes(&self, timestamps: bool) -> Bytes {
        if !timestamps {
            return self.1.clone();
        }
        let mut out = format!(
            "{} ",
            self.0.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
        )
        .into_bytes();
        out.extend_from_slice(&self.1);
        Bytes::from(out)
    }
}

struct Pod {
    plan: PodPlan,
    observation: PodObservation,
    lines: VecDeque<Line>,
    previous: VecDeque<Line>,
    /// Open log streams. `None` on it tells them the connection broke.
    output: Option<broadcast::Sender<Option<Line>>>,
}

impl Pod {
    fn append(&mut self, now: DateTime<Utc>, bytes: Bytes) {
        let line = Line(now, bytes);
        if self.lines.len() >= 4096 {
            self.lines.pop_front();
        }
        self.lines.push_back(line.clone());
        if let Some(out) = &self.output {
            let _ = out.send(Some(line));
        }
    }

    fn running(&mut self, now: DateTime<Utc>) {
        let o = &mut self.observation;
        if self.output.is_none() {
            self.previous = std::mem::take(&mut self.lines);
            self.output = Some(broadcast::channel(256).0);
            o.restart_count += 1;
            o.last_state = Some(o.state.clone());
        }
        o.started_at.get_or_insert(now);
        o.phase = "Running".into();
        o.reason = None;
        o.unschedulable = None;
        o.ready = true;
        o.state = ContainerState::Running { since: Some(now) };
    }

    fn finish(&mut self, now: DateTime<Utc>, code: i32, reason: &str) {
        let o = &mut self.observation;
        let started_at = match o.state {
            ContainerState::Running { since } => since,
            _ => None,
        };
        o.state = ContainerState::Terminated {
            exit_code: code,
            reason: reason.into(),
            started_at,
            finished_at: Some(now),
        };
        o.ready = false;
        o.phase = if self.plan.restart_policy == RestartPolicy::Always {
            "Running"
        } else if code == 0 {
            "Succeeded"
        } else {
            "Failed"
        }
        .into();
        self.output = None;
    }

    fn waiting(&mut self, reason: &str) {
        self.observation.ready = false;
        self.observation.state = ContainerState::Waiting {
            reason: reason.into(),
            message: String::new(),
        };
    }
}

struct Claim {
    size: Memory,
    class: Option<String>,
    observation: VolumeObservation,
}

struct State {
    nodes: BTreeMap<String, NodeObservation>,
    namespaces: BTreeMap<String, Labels>,
    pods: BTreeMap<Key, Pod>,
    secrets: BTreeMap<Key, Secret>,
    services: BTreeMap<Key, Service>,
    volumes: BTreeMap<Key, Claim>,
    metrics: Option<Metrics>,
    errors: BTreeMap<Operation, VecDeque<ClusterError>>,
    events: broadcast::Sender<ClusterEvent>,
    epoch: Instant,
    start: DateTime<Utc>,
}

impl State {
    fn time(&self, t: Instant) -> DateTime<Utc> {
        self.start + (t - self.epoch)
    }
    fn now(&self) -> DateTime<Utc> {
        self.time(Instant::now())
    }
    fn require(&self, ns: &str) -> Result<()> {
        if !self.namespaces.contains_key(ns) {
            return Err(ClusterError::NotFound(format!(
                "Namespace {ns} does not exist."
            )));
        }
        Ok(())
    }
    fn emit(&self, event: ClusterEvent) {
        let _ = self.events.send(event);
    }
    fn remove(&mut self, k: &Key, graceful: bool) {
        if let Some(mut p) = self.pods.remove(k) {
            if p.plan.role == PodRole::Connector {
                self.connector_moved(p.observation.node.as_ref());
                return;
            }
            p.observation.deletion_timestamp = Some(self.now());
            if graceful {
                self.emit(ClusterEvent::PodObserved(p.observation.clone()))
            }
            self.emit(ClusterEvent::PodGone(p.observation));
        }
    }
    fn snapshot(&self) -> (Snapshot, broadcast::Receiver<ClusterEvent>) {
        let mut view = Snapshot::default();
        view.nodes = self.node_views();
        for p in self
            .pods
            .values()
            .filter(|p| p.plan.role == PodRole::Workload)
        {
            view.pods
                .insert(p.observation.uid.clone(), p.observation.clone());
        }
        (view, self.events.subscribe())
    }
    /// The nodes as the real adapter reports them: running connectors count among the requests
    /// of pods Quark's scheduler does not track, like another tenant's.
    fn node_views(&self) -> BTreeMap<String, NodeObservation> {
        let mut nodes = self.nodes.clone();
        for p in self.pods.values() {
            if p.plan.role != PodRole::Connector
                || !matches!(p.observation.state, ContainerState::Running { .. })
            {
                continue;
            }
            if let Some(n) = p.observation.node.as_ref().and_then(|n| nodes.get_mut(n)) {
                n.other = n.other.saturating_add(&p.plan.resources);
            }
        }
        nodes
    }
    /// Tells watchers a node's `other` changed because a connector on it started or stopped.
    fn connector_moved(&self, node: Option<&String>) {
        if let Some(n) = node.and_then(|n| self.node_views().remove(n)) {
            self.emit(ClusterEvent::NodeObserved(n));
        }
    }
}

fn matches_node(plan: &PodPlan, n: &NodeObservation) -> bool {
    n.ready
        && !n.cordoned
        && plan
            .node
            .as_ref()
            .is_none_or(|node| node == n.labels.get(build::HOST).unwrap_or(&n.name))
}

/// In-memory cluster for controllers and local development. Clones share state.
/// Use Tokio's paused clock and advance() for deterministic simulation.
#[derive(Clone)]
pub struct FakeCluster {
    state: Arc<Mutex<State>>,
    config: ClusterConfig,
    simulated: bool,
}

impl Default for FakeCluster {
    fn default() -> Self {
        Self::scripted()
    }
}

impl FakeCluster {
    /// Empty cluster with lifecycle transitions controlled by the test.
    pub fn scripted() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                nodes: Default::default(),
                namespaces: Default::default(),
                pods: Default::default(),
                secrets: Default::default(),
                services: Default::default(),
                volumes: Default::default(),
                metrics: None,
                errors: Default::default(),
                events: broadcast::channel(512).0,
                epoch: Instant::now(),
                start: Utc::now(),
            })),
            config: Default::default(),
            simulated: false,
        }
    }

    /// Start with a ready development node and automatic pod lifecycles.
    pub fn simulated() -> Self {
        let fake = Self {
            simulated: true,
            ..Self::scripted()
        };
        let capacity = Resources::new(8000, 16384, 0);
        fake.add_node(NodeObservation {
            name: "worker".into(),
            ready: true,
            capacity,
            allocatable: capacity,
            labels: Labels::from([(build::HOST.into(), "worker".into())]),
            ..Default::default()
        });
        fake
    }

    /// Configure runtime and GPU settings before creating pods.
    pub fn with_config(mut self, config: ClusterConfig) -> Self {
        self.config = config;
        self
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn call(&self, op: Operation) -> Result<MutexGuard<'_, State>> {
        let mut s = self.lock();
        if let Some(error) = s.errors.get_mut(&op).and_then(VecDeque::pop_front) {
            return Err(error);
        }
        Ok(s)
    }

    /// Queue a one-shot failure before any mutation.
    pub fn fail_next(&self, op: Operation, error: ClusterError) {
        self.lock().errors.entry(op).or_default().push_back(error)
    }

    /// Close active event feeds. Each subscriber relists and resumes automatically.
    pub fn disconnect(&self) {
        self.lock().events = broadcast::channel(512).0;
    }

    /// Set the optional live metrics response.
    pub fn set_metrics(&self, metrics: Option<Metrics>) {
        self.lock().metrics = metrics;
    }

    /// A namespace somebody else made: it exists, and it is not Quark's to manage. The one Quark
    /// is installed in is such a namespace on every real cluster.
    pub fn add_namespace(&self, name: &str) {
        self.lock().namespaces.entry(name.into()).or_default();
    }

    /// Insert or update a node and publish the observation.
    pub fn add_node(&self, node: NodeObservation) {
        let mut s = self.lock();
        s.nodes.insert(node.name.clone(), node.clone());
        s.emit(ClusterEvent::NodeObserved(node.clone()));
        let State { pods, events, .. } = &mut *s;
        for p in pods.values_mut() {
            if p.observation.node.is_none() && matches_node(&p.plan, &node) {
                p.observation.node = Some(node.name.clone());
                p.observation.unschedulable = None;
                let _ = events.send(ClusterEvent::PodObserved(p.observation.clone()));
            }
        }
    }

    /// Remove a node and then lose the pods assigned to it.
    pub fn kill_node(&self, node: &str) {
        let mut s = self.lock();
        if s.nodes.remove(node).is_some() {
            s.emit(ClusterEvent::NodeGone(node.into()));
        }
        let lost: Vec<_> = s
            .pods
            .iter()
            .filter(|(_, p)| p.observation.node.as_deref() == Some(node))
            .map(|(k, _)| k.clone())
            .collect();
        for k in lost {
            s.remove(&k, false)
        }
    }

    /// The plan a pod was created from, as submitted.
    pub fn plan_of(&self, ns: &str, name: &str) -> Option<PodPlan> {
        self.lock().pods.get(&key(ns, name)).map(|p| p.plan.clone())
    }

    /// The data of an opaque secret.
    pub fn secret_data(&self, ns: &str, name: &str) -> Option<BTreeMap<String, Vec<u8>>> {
        let s = self.lock();
        let data = s.secrets.get(&key(ns, name))?.data.clone()?;
        Some(data.into_iter().map(|(k, v)| (k, v.0)).collect())
    }

    /// Simulate a disappearance outside Quark.
    pub fn lose_pod(&self, ns: &str, name: &str) {
        self.lock().remove(&key(ns, name), false)
    }

    fn update(&self, ns: &str, name: &str, f: impl FnOnce(&mut Pod, DateTime<Utc>)) -> Result<()> {
        let mut s = self.lock();
        let now = s.now();
        let k = key(ns, name);
        let p = s.pods.get_mut(&k).ok_or_else(|| missing(&k))?;
        let was = matches!(p.observation.state, ContainerState::Running { .. });
        f(p, now);
        let is = matches!(p.observation.state, ContainerState::Running { .. });
        let (role, node) = (p.plan.role, p.observation.node.clone());
        let event = ClusterEvent::PodObserved(p.observation.clone());
        if role == PodRole::Connector {
            if was != is {
                s.connector_moved(node.as_ref());
            }
        } else {
            s.emit(event);
        }
        Ok(())
    }

    /// Mark the main container running and ready.
    pub fn set_running(&self, ns: &str, name: &str) -> Result<()> {
        self.update(ns, name, Pod::running)
    }

    /// Set addresses for a scripted pod.
    pub fn set_addresses(
        &self,
        ns: &str,
        name: &str,
        pod_ip: String,
        host_ip: String,
    ) -> Result<()> {
        self.update(ns, name, |p, _| {
            p.observation.pod_ip = Some(pod_ip);
            p.observation.host_ip = Some(host_ip)
        })
    }

    /// End the current container instance.
    pub fn finish(&self, ns: &str, name: &str, code: i32) -> Result<()> {
        self.update(ns, name, |p, t| {
            p.finish(t, code, if code == 0 { "Completed" } else { "Error" })
        })
    }

    /// Confirm a memory kill, distinct from a generic exit 137.
    pub fn oom_kill(&self, ns: &str, name: &str) -> Result<()> {
        self.update(ns, name, |p, t| p.finish(t, 137, "OOMKilled"))
    }

    /// Keep the pod waiting for an image.
    pub fn fail_pull(&self, ns: &str, name: &str) -> Result<()> {
        self.update(ns, name, |p, _| p.waiting("ImagePullBackOff"))
    }

    /// End the open log streams of a pod that goes on running, as a node that restarts does:
    /// at a clean end, or `broken` off with an error.
    pub fn cut_logs(&self, ns: &str, name: &str, broken: bool) -> Result<()> {
        let mut s = self.lock();
        let k = key(ns, name);
        let p = s.pods.get_mut(&k).ok_or_else(|| missing(&k))?;
        // A container that is not running has no stream to cut.
        if let Some(out) = p.output.as_mut() {
            let cut = std::mem::replace(out, broadcast::channel(256).0);
            if broken {
                let _ = cut.send(None);
            }
        }
        Ok(())
    }

    /// Append a line, including any desired newline, to this pod's log.
    pub fn log(&self, ns: &str, name: &str, line: impl Into<Bytes>) -> Result<()> {
        let mut s = self.lock();
        let now = s.now();
        let k = key(ns, name);
        s.pods
            .get_mut(&k)
            .ok_or_else(|| missing(&k))?
            .append(now, line.into());
        Ok(())
    }

    /// Return ready pod names selected by a service for assertions.
    pub fn endpoints(&self, ns: &str, name: &str) -> Result<Vec<String>> {
        let s = self.lock();
        let k = key(ns, name);
        let spec = s
            .services
            .get(&k)
            .and_then(|v| v.spec.as_ref())
            .ok_or_else(|| missing(&k))?;
        Ok(s.pods
            .values()
            .map(|p| &p.observation)
            .filter(|p| {
                p.namespace == ns
                    && (p.ready || spec.publish_not_ready_addresses == Some(true))
                    && spec
                        .selector
                        .as_ref()
                        .is_some_and(|m| m.iter().all(|(k, v)| p.labels.get(k) == Some(v)))
            })
            .map(|p| p.name.clone())
            .collect())
    }

    fn write_secret(&self, op: Operation, value: Secret, ns: &str, name: &str) -> Result<()> {
        let mut s = self.call(op)?;
        s.require(ns)?;
        let k = key(ns, name);
        if s.secrets.get(&k).is_some_and(|v| v.type_ != value.type_) {
            return Err(ClusterError::Invalid("Secret types are immutable.".into()));
        }
        s.secrets.insert(k, value);
        Ok(())
    }
}

#[async_trait]
impl Cluster for FakeCluster {
    async fn health(&self) -> Result<String> {
        drop(self.call(Operation::Health)?);
        Ok("fake".into())
    }

    async fn nodes(&self) -> Result<Vec<NodeObservation>> {
        Ok(self
            .call(Operation::Nodes)?
            .node_views()
            .into_values()
            .collect())
    }

    async fn runtime_classes(&self) -> Result<Vec<String>> {
        drop(self.call(Operation::RuntimeClasses)?);
        Ok(self
            .config
            .native_runtime_class
            .clone()
            .into_iter()
            .collect())
    }

    async fn ensure_namespace(&self, ns: &str, labels: &Labels) -> Result<()> {
        let mut s = self.call(Operation::EnsureNamespace)?;
        build::dns(ns)?;
        // As the real adapter: a namespace that exists without Quark's mark is not adopted.
        if s.namespaces.get(ns).is_some_and(|current| {
            current
                .get(labels::MANAGED_BY)
                .is_none_or(|v| v != labels::MANAGED_BY_VALUE)
        }) {
            return Err(ClusterError::AlreadyExists(format!(
                "{ns} is outside Quark's management."
            )));
        }
        s.namespaces
            .entry(ns.into())
            .or_default()
            .extend(build::managed(labels.clone()));
        Ok(())
    }

    async fn delete_namespace(&self, ns: &str) -> Result<()> {
        let mut s = self.call(Operation::DeleteNamespace)?;
        s.namespaces.remove(ns);
        s.volumes.retain(|k, _| k.0 != ns);
        s.secrets.retain(|k, _| k.0 != ns);
        s.services.retain(|k, _| k.0 != ns);
        let keys: Vec<_> = s.pods.keys().filter(|k| k.0 == ns).cloned().collect();
        for k in keys {
            s.remove(&k, true)
        }
        Ok(())
    }

    async fn create_pod(&self, plan: &PodPlan) -> Result<PodObservation> {
        let mut s = self.call(Operation::CreatePod)?;
        let mut obs = observe::pod(build_pod(plan, &self.config)?);
        let k = key(&plan.namespace, &plan.name);
        s.require(&k.0)?;
        if let Some(p) = s.pods.get(&k) {
            if p.plan == *plan {
                return Ok(p.observation.clone());
            }
            return Err(exists(&k));
        }
        obs.uid = Uuid::new_v4().to_string();
        obs.node = s
            .nodes
            .values()
            .find(|n| matches_node(plan, n))
            .map(|n| n.name.clone());
        if obs.node.is_none() {
            obs.unschedulable = Some("No matching ready node.".into());
        }
        s.pods.insert(
            k.clone(),
            Pod {
                plan: plan.clone(),
                observation: obs.clone(),
                lines: Default::default(),
                previous: Default::default(),
                output: Some(broadcast::channel(256).0),
            },
        );
        if plan.role == PodRole::Workload {
            s.emit(ClusterEvent::PodObserved(obs.clone()));
        }
        if self.simulated {
            let weak = Arc::downgrade(&self.state);
            let uid = obs.uid.clone();
            let mut tick = Instant::now() + Duration::from_millis(200);
            tokio::spawn(async move {
                loop {
                    sleep_until(tick).await;
                    let Some(shared) = weak.upgrade() else { break };
                    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
                    let at = s.time(tick);
                    if !s.tick(&k, &uid, at) {
                        break;
                    }
                    tick += Duration::from_secs(1);
                }
            });
        }
        Ok(obs)
    }

    async fn delete_pod(&self, ns: &str, name: &str, grace: u32, force: bool) -> Result<()> {
        self.call(Operation::DeletePod)?
            .remove(&key(ns, name), !force && grace > 0);
        Ok(())
    }

    async fn get_pod(&self, ns: &str, name: &str) -> Result<PodObservation> {
        let k = key(ns, name);
        self.call(Operation::GetPod)?
            .pods
            .get(&k)
            .map(|p| p.observation.clone())
            .ok_or_else(|| missing(&k))
    }

    async fn list_pods(&self, id: Option<&str>) -> Result<Vec<PodObservation>> {
        Ok(self
            .call(Operation::ListPods)?
            .pods
            .values()
            .map(|p| &p.observation)
            .filter(|p| id.is_none_or(|id| p.labels.get(labels::ID).is_some_and(|v| v == id)))
            .filter(|p| {
                p.labels
                    .get(labels::KIND)
                    .is_none_or(|k| k != CONNECTOR_KIND)
            })
            .cloned()
            .collect())
    }

    async fn connectors(&self) -> Result<Vec<PodObservation>> {
        Ok(self
            .call(Operation::ListPods)?
            .pods
            .values()
            .filter(|p| p.plan.role == PodRole::Connector)
            .map(|p| p.observation.clone())
            .collect())
    }

    fn watch(&self) -> EventStream {
        let fake = self.clone();
        let (mut fresh, mut rx) = self.lock().snapshot();
        Box::pin(async_stream::stream! {
            let mut view = Snapshot::default();
            loop {
                let replay = fresh.replay(&view);
                view = fresh;
                for event in replay {
                    yield event;
                }
                while let Ok(event) = rx.recv().await {
                    match &event {
                        ClusterEvent::PodObserved(p) => { view.pods.insert(p.uid.clone(), p.clone()); }
                        ClusterEvent::PodGone(p) => { view.pods.remove(&p.uid); }
                        ClusterEvent::NodeObserved(n) => { view.nodes.insert(n.name.clone(), n.clone()); }
                        ClusterEvent::NodeGone(n) => { view.nodes.remove(n); }
                        ClusterEvent::Resynced => {}
                    }
                    yield event;
                }
                // Subscribe and take the replacement snapshot under the same lock.
                (fresh, rx) = fake.lock().snapshot();
            }
        })
    }

    async fn logs(&self, ns: &str, name: &str, opts: LogOptions) -> Result<LogStream> {
        let s = self.call(Operation::Logs)?;
        let k = key(ns, name);
        let p = s.pods.get(&k).ok_or_else(|| missing(&k))?;
        if opts.previous && p.observation.restart_count == 0 {
            return Err(ClusterError::Invalid(
                "No previous container exists.".into(),
            ));
        }
        // A node refuses to read the log of a container it has not started.
        if p.observation.restart_count == 0
            && matches!(
                p.observation.state,
                ContainerState::Unknown | ContainerState::Waiting { .. }
            )
        {
            return Err(ClusterError::Invalid(format!(
                "Container \"main\" in pod \"{name}\" is waiting to start."
            )));
        }
        let lines = if opts.previous { &p.previous } else { &p.lines };
        let skip = opts
            .tail_lines
            .map_or(0, |n| lines.len().saturating_sub(n as usize));
        let earliest = opts
            .since_seconds
            .map(|n| s.now() - chrono::Duration::seconds(n.into()));
        let history: Vec<_> = lines
            .iter()
            .skip(skip)
            .filter(|line| earliest.is_none_or(|t| line.0 >= t))
            .cloned()
            .collect();
        let follow = p
            .output
            .as_ref()
            .filter(|_| opts.follow && !opts.previous)
            .map(|channel| channel.subscribe());
        Ok(Box::pin(async_stream::try_stream! {
            for line in history {
                yield line.bytes(opts.timestamps);
            }
            if let Some(mut rx) = follow {
                loop {
                    match rx.recv().await {
                        Ok(Some(line)) => yield line.bytes(opts.timestamps),
                        Ok(None) => {
                            Err(ClusterError::Unavailable("The log stream broke off.".into()))?;
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            Err(ClusterError::Unavailable(
                                "Log reader fell behind. Reconnect to read history.".into()
                            ))?;
                        }
                    }
                }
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
        let mut s = self.call(Operation::ApplyService)?;
        s.require(ns)?;
        let svc = build::service(ns, name, selector, port, headless)?;
        let k = key(ns, name);
        if let Some(existing) = s.services.get(&k)
            && existing
                .spec
                .as_ref()
                .is_some_and(|spec| spec.cluster_ip.is_some() != headless)
        {
            return Err(ClusterError::Invalid(
                "A service's cluster IP is immutable.".into(),
            ));
        }
        s.services.insert(k, svc);
        Ok(())
    }

    async fn delete_service(&self, ns: &str, name: &str) -> Result<()> {
        self.call(Operation::DeleteService)?
            .services
            .remove(&key(ns, name));
        Ok(())
    }

    async fn apply_secret(
        &self,
        ns: &str,
        name: &str,
        data: &BTreeMap<String, Vec<u8>>,
    ) -> Result<()> {
        self.write_secret(
            Operation::ApplySecret,
            build::secret(ns, name, data)?,
            ns,
            name,
        )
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
            Operation::ApplyPullSecret,
            build::pull_secret(ns, name, host, user, password)?,
            ns,
            name,
        )
    }

    async fn delete_secret(&self, ns: &str, name: &str) -> Result<()> {
        self.call(Operation::DeleteSecret)?
            .secrets
            .remove(&key(ns, name));
        Ok(())
    }

    async fn ensure_volume(
        &self,
        ns: &str,
        name: &str,
        size: Memory,
        class: Option<&str>,
    ) -> Result<()> {
        let mut s = self.call(Operation::EnsureVolume)?;
        s.require(ns)?;
        build::claim(ns, name, size, class)?;
        let k = key(ns, name);
        let claim = s.volumes.entry(k.clone()).or_insert_with(|| Claim {
            size,
            class: class.map(String::from),
            observation: Default::default(),
        });
        if claim.size != size || class.is_some() && class != claim.class.as_deref() {
            return Err(exists(&k));
        }
        Ok(())
    }

    async fn volume(&self, ns: &str, name: &str) -> Result<VolumeObservation> {
        let k = key(ns, name);
        self.call(Operation::Volume)?
            .volumes
            .get(&k)
            .map(|v| v.observation.clone())
            .ok_or_else(|| missing(&k))
    }

    async fn delete_volume(&self, ns: &str, name: &str) -> Result<()> {
        self.call(Operation::DeleteVolume)?
            .volumes
            .remove(&key(ns, name));
        Ok(())
    }

    async fn metrics(&self) -> Result<Option<Metrics>> {
        Ok(self.call(Operation::Metrics)?.metrics.clone())
    }
}

impl State {
    // UID fencing keeps a stale sleeper from driving a replacement with the same name.
    fn tick(&mut self, k: &Key, uid: &str, now: DateTime<Utc>) -> bool {
        let Some(p) = self.pods.get_mut(k) else {
            return false;
        };
        if p.observation.uid != uid {
            return false;
        }
        let before = p.observation.clone();
        let Some(node) = p.observation.node.clone() else {
            return true;
        };
        let plan = &p.plan;
        let start = *p.observation.started_at.get_or_insert(now);
        let argv = plan
            .command
            .iter()
            .chain(&plan.args)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let cmd = argv
            .strip_prefix("sh -c ")
            .or_else(|| argv.strip_prefix("/bin/sh -c "))
            .unwrap_or(&argv);
        let mut again = true;
        if plan
            .deadline_seconds
            .is_some_and(|limit| (now - start).num_seconds() as u64 >= limit)
        {
            p.finish(now, 137, "Error");
            p.observation.reason = Some("DeadlineExceeded".into());
            again = false;
        } else if cmd == "fail-pull" || plan.image.contains("fail-pull") {
            p.waiting("ImagePullBackOff");
        } else if plan.volumes.iter().any(|v| {
            self.volumes
                .get(&key(&k.0, &v.name))
                .is_none_or(|claim| claim.observation.node.as_ref().is_some_and(|n| n != &node))
        }) {
            p.observation.unschedulable =
                Some("A required claim is unavailable on this node.".into());
        } else if plan.secrets.iter().any(|env| {
            self.secrets
                .get(&key(&k.0, &env.secret))
                .and_then(|s| s.data.as_ref())
                .is_none_or(|data| !data.contains_key(&env.key))
        }) {
            p.waiting("CreateContainerConfigError");
        } else if !matches!(p.observation.state, ContainerState::Running { .. }) {
            for v in &plan.volumes {
                if let Some(c) = self.volumes.get_mut(&key(&k.0, &v.name)) {
                    c.observation = VolumeObservation {
                        bound: true,
                        node: Some(node.clone()),
                    };
                }
            }
            p.running(now);
            p.append(now, Bytes::from(format!("{} started\n", k.1)));
        } else {
            let elapsed = match before.state {
                ContainerState::Running { since: Some(t) } => (now - t).num_seconds() as u64,
                _ => 0,
            };
            let args: Vec<_> = cmd.split_whitespace().collect();
            let exit = match args.as_slice() {
                ["sleep", n] => n
                    .parse::<u64>()
                    .ok()
                    .filter(|n| elapsed >= *n)
                    .map(|_| (0, "Completed")),
                ["exit", n] => n
                    .parse::<i32>()
                    .ok()
                    .map(|code| (code, if code == 0 { "Completed" } else { "Error" })),
                ["printenv", name] => {
                    let value = plan.env.get(*name).map(|v| v.as_bytes()).or_else(|| {
                        let env = plan.secrets.iter().find(|s| s.env == *name)?;
                        Some(
                            self.secrets
                                .get(&key(&k.0, &env.secret))?
                                .data
                                .as_ref()?
                                .get(&env.key)?
                                .0
                                .as_slice(),
                        )
                    });
                    if let Some(bytes) = value {
                        let mut line = bytes.to_vec();
                        line.push(b'\n');
                        p.append(now, Bytes::from(line));
                        Some((0, "Completed"))
                    } else {
                        Some((1, "Error"))
                    }
                }
                ["dd", ..]
                    if args.iter().any(|s| s.starts_with("of=/dev/shm/"))
                        && args.contains(&"bs=1M")
                        && args
                            .iter()
                            .find_map(|s| s.strip_prefix("count=")?.parse::<u64>().ok())
                            .is_some_and(|m| m > plan.resources.memory.mib()) =>
                {
                    Some((137, "OOMKilled"))
                }
                _ => None,
            };
            if let Some((code, reason)) = exit {
                p.finish(now, code, reason);
                again = p.plan.restart_policy == RestartPolicy::Always;
            } else {
                p.append(
                    now,
                    Bytes::from(format!("{} running for {elapsed}s\n", k.1)),
                )
            }
        }
        if before != p.observation {
            if p.plan.role == PodRole::Connector {
                let was = matches!(before.state, ContainerState::Running { .. });
                let is = matches!(p.observation.state, ContainerState::Running { .. });
                if was != is {
                    self.connector_moved(Some(&node));
                }
            } else {
                let _ = self
                    .events
                    .send(ClusterEvent::PodObserved(p.observation.clone()));
            }
        }
        again
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use tokio::time::{advance, timeout};

    const NS: &str = "quark-ada";
    async fn setup(fake: &FakeCluster) -> PodPlan {
        fake.ensure_namespace(NS, &Labels::new()).await.unwrap();
        fake.add_node(NodeObservation {
            name: "worker".into(),
            ready: true,
            ..Default::default()
        });
        PodPlan {
            namespace: NS.into(),
            node: Some("worker".into()),
            image: "demo:1".into(),
            resources: Resources::new(100, 128, 0),
            command: vec!["sleep".into(), "20".into()],
            ..PodPlan::new("j-0123456789", 1, 0, RestartPolicy::Never)
        }
    }

    #[tokio::test]
    async fn failure_then_concurrent_retry_and_node_loss() {
        let fake = FakeCluster::scripted();
        let p = setup(&fake).await;
        let mut events = fake.watch();
        assert!(matches!(
            events.next().await,
            Some(ClusterEvent::NodeObserved(_))
        ));
        assert_eq!(events.next().await, Some(ClusterEvent::Resynced));
        fake.fail_next(
            Operation::CreatePod,
            ClusterError::Unavailable("Offline.".into()),
        );
        assert!(matches!(
            fake.create_pod(&p).await,
            Err(ClusterError::Unavailable(_))
        ));
        assert!(fake.list_pods(None).await.unwrap().is_empty());
        let (a, b) = tokio::join!(fake.create_pod(&p), fake.create_pod(&p));
        let first = a.unwrap();
        assert_eq!(first, b.unwrap());
        assert_eq!(
            events.next().await,
            Some(ClusterEvent::PodObserved(first.clone()))
        );
        fake.fail_pull(NS, &p.name).unwrap();
        assert!(
            matches!(events.next().await,Some(ClusterEvent::PodObserved(o)) if matches!(o.state,ContainerState::Waiting{..}))
        );
        fake.kill_node("worker");
        assert_eq!(
            events.next().await,
            Some(ClusterEvent::NodeGone("worker".into()))
        );
        assert!(matches!(events.next().await,Some(ClusterEvent::PodGone(o)) if o.uid==first.uid));
        assert!(fake.nodes().await.unwrap().is_empty());
        assert!(fake.list_pods(None).await.unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn logs_follow_and_rotate_on_restart() {
        let fake = FakeCluster::scripted();
        let mut p = setup(&fake).await;
        p.name = "s-0123456789-1-0".into();
        p.labels = Labels::from([(labels::ID.into(), "s-0123456789".into())]);
        p.restart_policy = RestartPolicy::Always;
        fake.create_pod(&p).await.unwrap();
        fake.set_running(NS, &p.name).unwrap();
        fake.log(NS, &p.name, "old\n").unwrap();
        advance(Duration::from_secs(5)).await;
        fake.log(NS, &p.name, "new\n").unwrap();
        let mut output = fake
            .logs(
                NS,
                &p.name,
                LogOptions {
                    follow: true,
                    since_seconds: Some(2),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        fake.log(NS, &p.name, "next\n").unwrap();
        fake.finish(NS, &p.name, 3).unwrap();
        fake.set_running(NS, &p.name).unwrap();
        assert_eq!(output.next().await.unwrap().unwrap(), "new\n");
        assert_eq!(output.next().await.unwrap().unwrap(), "next\n");
        assert!(output.next().await.is_none());
        let history = fake
            .logs(
                NS,
                &p.name,
                LogOptions {
                    previous: true,
                    tail_lines: Some(1),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .collect::<Vec<_>>()
            .await;
        assert_eq!(history, [Ok(Bytes::from_static(b"next\n"))]);
        assert_eq!(fake.get_pod(NS, &p.name).await.unwrap().restart_count, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_log_is_refused_before_its_container_starts_and_can_be_cut_while_it_runs() {
        let fake = FakeCluster::scripted();
        let p = setup(&fake).await;
        fake.create_pod(&p).await.unwrap();
        let follow = LogOptions {
            follow: true,
            ..Default::default()
        };
        assert!(matches!(
            fake.logs(NS, &p.name, follow).await,
            Err(ClusterError::Invalid(_))
        ));
        fake.set_running(NS, &p.name).unwrap();
        fake.log(NS, &p.name, "one\n").unwrap();

        // A clean cut ends the stream, and a new one reads the same log on.
        let mut first = fake.logs(NS, &p.name, follow).await.unwrap();
        assert_eq!(first.next().await.unwrap().unwrap(), "one\n");
        fake.cut_logs(NS, &p.name, false).unwrap();
        assert!(first.next().await.is_none());
        let mut second = fake.logs(NS, &p.name, follow).await.unwrap();
        fake.log(NS, &p.name, "two\n").unwrap();
        assert_eq!(second.next().await.unwrap().unwrap(), "one\n");
        assert_eq!(second.next().await.unwrap().unwrap(), "two\n");

        // A broken one ends it with an error.
        fake.cut_logs(NS, &p.name, true).unwrap();
        assert!(matches!(
            second.next().await,
            Some(Err(ClusterError::Unavailable(_)))
        ));
        assert!(second.next().await.is_none());
        fake.finish(NS, &p.name, 0).unwrap();
        fake.cut_logs(NS, &p.name, true).unwrap();
        assert_eq!(fake.get_pod(NS, &p.name).await.unwrap().restart_count, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn sleep_and_replacement_use_virtual_time_and_distinct_uids() {
        let fake = FakeCluster::simulated();
        let p = setup(&fake).await;
        let old = fake.create_pod(&p).await.unwrap();
        fake.lose_pod(NS, &p.name);
        let new = fake.create_pod(&p).await.unwrap();
        assert_ne!(old.uid, new.uid);
        let mut events = fake.watch();
        let start = Instant::now();
        timeout(Duration::from_secs(22), async {
            while let Some(e) = events.next().await {
                if let ClusterEvent::PodObserved(o) = e {
                    assert_eq!(o.uid, new.uid);
                    if o.phase == "Succeeded" {
                        return;
                    }
                }
            }
            panic!("watch ended");
        })
        .await
        .unwrap();
        assert!(start.elapsed() >= Duration::from_secs(20));
        assert_eq!(
            fake.logs(NS, &p.name, Default::default())
                .await
                .unwrap()
                .count()
                .await,
            20
        );
    }

    #[tokio::test]
    async fn relist_reports_an_unseen_removal_before_a_replacement() {
        let fake = FakeCluster::scripted();
        let p = setup(&fake).await;
        let first = fake.create_pod(&p).await.unwrap();
        let mut events = fake.watch();
        assert!(matches!(
            events.next().await,
            Some(ClusterEvent::NodeObserved(_))
        ));
        assert_eq!(
            events.next().await,
            Some(ClusterEvent::PodObserved(first.clone()))
        );
        assert_eq!(events.next().await, Some(ClusterEvent::Resynced));
        fake.disconnect();
        fake.lose_pod(NS, &p.name);
        let second = fake.create_pod(&p).await.unwrap();
        assert_eq!(events.next().await, Some(ClusterEvent::PodGone(first)));
        assert!(matches!(
            events.next().await,
            Some(ClusterEvent::NodeObserved(_))
        ));
        assert_eq!(events.next().await, Some(ClusterEvent::PodObserved(second)));
        assert_eq!(events.next().await, Some(ClusterEvent::Resynced));
    }

    #[tokio::test]
    async fn a_namespace_somebody_else_made_is_used_and_never_adopted() {
        let fake = FakeCluster::scripted();
        fake.add_namespace("quark");
        // As the real adapter answers for a namespace without Quark's mark.
        let refused = fake.ensure_namespace("quark", &Labels::new()).await;
        assert!(
            matches!(&refused, Err(ClusterError::AlreadyExists(m)) if m.contains("outside Quark's management")),
            "{refused:?}"
        );
        // It is there all the same: things can be put in it.
        fake.apply_secret(
            "quark",
            "s",
            &BTreeMap::from([("k".to_string(), b"v".to_vec())]),
        )
        .await
        .unwrap();
        // A namespace Quark made is its own, however often it is asked for.
        fake.ensure_namespace("quark-ada", &Labels::new())
            .await
            .unwrap();
        fake.ensure_namespace("quark-ada", &Labels::new())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn connectors_are_not_workloads_and_count_on_their_node() {
        let fake = FakeCluster::scripted();
        fake.ensure_namespace("quark", &Labels::new())
            .await
            .unwrap();
        fake.add_node(NodeObservation {
            name: "worker".into(),
            ready: true,
            labels: Labels::from([(build::HOST.into(), "worker".into())]),
            ..Default::default()
        });
        let plan = PodPlan {
            namespace: "quark".into(),
            image: "cloudflare/cloudflared:2026.12.2".into(),
            resources: Resources::new(100, 128, 0),
            role: PodRole::Connector,
            ..PodPlan::new("int-0123456789", 1, 0, RestartPolicy::Always)
        };
        let mut events = fake.watch();
        // The initial replay: the node, then the end of the snapshot.
        while let Some(e) = events.next().await {
            if e == ClusterEvent::Resynced {
                break;
            }
        }
        let obs = fake.create_pod(&plan).await.unwrap();
        assert_eq!(obs.node.as_deref(), Some("worker"));
        assert!(fake.list_pods(None).await.unwrap().is_empty());
        assert_eq!(fake.connectors().await.unwrap().len(), 1);
        let other = |fake: &FakeCluster| {
            let s = fake.lock();
            s.node_views()["worker"].other
        };
        assert_eq!(other(&fake), Resources::ZERO, "not counted before it runs");

        fake.set_running("quark", &obs.name).unwrap();
        assert_eq!(other(&fake), Resources::new(100, 128, 0));
        assert_eq!(
            fake.nodes().await.unwrap()[0].other,
            Resources::new(100, 128, 0)
        );
        // Watchers hear about the node, never about the connector as a pod.
        let e = timeout(Duration::from_secs(1), events.next())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(e, ClusterEvent::NodeObserved(n) if n.other == Resources::new(100, 128, 0))
        );

        fake.delete_pod("quark", &obs.name, 0, true).await.unwrap();
        assert_eq!(other(&fake), Resources::ZERO);
        let e = timeout(Duration::from_secs(1), events.next())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(e, ClusterEvent::NodeObserved(n) if n.other == Resources::ZERO));
        assert!(fake.connectors().await.unwrap().is_empty());
    }
}
