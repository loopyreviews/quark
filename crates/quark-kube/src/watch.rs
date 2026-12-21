use super::*;
use futures::{StreamExt, TryStreamExt};
use k8s_openapi::api::core::v1::{Node, Pod};
use kube::{
    Api, Client, ResourceExt,
    api::{WatchEvent, WatchParams},
};
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// Keep only observations and per-UID counters. Never cache other pods' specs.
#[derive(Default)]
pub(crate) struct Snapshot {
    pub nodes: BTreeMap<String, NodeObservation>,
    pub pods: BTreeMap<String, PodObservation>,
    other: BTreeMap<String, (String, Resources)>,
    pod_version: String,
    node_version: String,
}

impl Snapshot {
    pub async fn read(client: &Client, gpu: &str) -> Result<Self> {
        let pods = Api::<Pod>::all(client.clone());
        let nodes = Api::<Node>::all(client.clone());
        let lp = Default::default();
        let (nodes, pods) = tokio::try_join!(nodes.list(&lp), pods.list(&lp))?;
        let mut view = Self {
            pod_version: pods.metadata.resource_version.unwrap_or_default(),
            node_version: nodes.metadata.resource_version.unwrap_or_default(),
            ..Default::default()
        };
        for n in nodes.items {
            let n = observe::node(n, gpu)?;
            view.nodes.insert(n.name.clone(), n);
        }
        for p in pods.items {
            if observe::workload(&p) {
                view.pods
                    .insert(p.uid().unwrap_or_default(), observe::pod(p));
            } else if let Some((node, r)) = observe::other(&p, gpu)? {
                if let Some(n) = view.nodes.get_mut(&node) {
                    n.other = n.other.saturating_add(&r);
                }
                view.other.insert(p.uid().unwrap_or_default(), (node, r));
            }
        }
        Ok(view)
    }

    pub fn replay(&self, old: &Self) -> Vec<ClusterEvent> {
        let mut events = Vec::new();
        for (uid, p) in &old.pods {
            if !self.pods.contains_key(uid) {
                events.push(ClusterEvent::PodGone(p.clone()))
            }
        }
        for name in old.nodes.keys() {
            if !self.nodes.contains_key(name) {
                events.push(ClusterEvent::NodeGone(name.clone()))
            }
        }
        events.extend(self.nodes.values().cloned().map(ClusterEvent::NodeObserved));
        events.extend(self.pods.values().cloned().map(ClusterEvent::PodObserved));
        events.push(ClusterEvent::Resynced);
        events
    }

    fn total(&self, name: &str) -> Resources {
        self.other
            .values()
            .filter(|(n, _)| n == name)
            .fold(Resources::ZERO, |total, (_, r)| total.saturating_add(r))
    }

    fn update_node(&mut self, n: Node, deleted: bool, gpu: &str) -> Result<ClusterEvent> {
        if deleted {
            self.nodes.remove(&n.name_any());
            return Ok(ClusterEvent::NodeGone(n.name_any()));
        }
        let mut n = observe::node(n, gpu)?;
        n.other = self.total(&n.name);
        self.nodes.insert(n.name.clone(), n.clone());
        Ok(ClusterEvent::NodeObserved(n))
    }

    fn update_pod(&mut self, p: Pod, deleted: bool, gpu: &str) -> Result<Vec<ClusterEvent>> {
        let uid = p.uid().unwrap_or_default();
        let mut events = Vec::new();
        let new = if deleted {
            None
        } else {
            observe::other(&p, gpu)?
        };
        let old = self.other.remove(&uid);
        if let Some(v) = &new {
            self.other.insert(uid.clone(), v.clone());
        }
        if old != new {
            for (name, _) in old.into_iter().chain(new) {
                let total = self.total(&name);
                if let Some(n) = self.nodes.get_mut(&name)
                    && n.other != total
                {
                    n.other = total;
                    events.push(ClusterEvent::NodeObserved(n.clone()));
                }
            }
        }
        if observe::workload(&p) {
            let obs = observe::pod(p);
            if deleted {
                self.pods.remove(&uid);
                events.push(ClusterEvent::PodGone(obs));
            } else {
                self.pods.insert(uid, obs.clone());
                events.push(ClusterEvent::PodObserved(obs));
            }
        } else if let Some(old) = self.pods.remove(&uid) {
            events.push(ClusterEvent::PodGone(old));
        }
        Ok(events)
    }
}

fn change<T>(event: Option<WatchEvent<T>>) -> Result<Option<(T, bool)>> {
    match event {
        Some(WatchEvent::Bookmark(_)) => Ok(None),
        Some(WatchEvent::Added(v) | WatchEvent::Modified(v)) => Ok(Some((v, false))),
        Some(WatchEvent::Deleted(v)) => Ok(Some((v, true))),
        Some(WatchEvent::Error(e)) => Err(kube::Error::Api(e).into()),
        None => Err(ClusterError::Unavailable("The watch closed.".into())),
    }
}

// Both watches start at their respective list versions, including after a 410.
// Restart them together so Resynced always denotes a complete pair of lists.
fn session<'a>(
    client: &'a Client,
    gpu: &'a str,
    view: &'a mut Snapshot,
) -> BoxStream<'a, Result<ClusterEvent>> {
    Box::pin(async_stream::try_stream! {
        let fresh = Snapshot::read(client, gpu).await?;
        let replay = fresh.replay(view);
        *view = fresh;
        for event in replay {
            yield event;
        }

        let pods = Api::<Pod>::all(client.clone());
        let nodes = Api::<Node>::all(client.clone());
        let params = WatchParams::default().timeout(240);
        let (pods, nodes) = tokio::try_join!(
            pods.watch(&params, &view.pod_version),
            nodes.watch(&params, &view.node_version)
        )?;
        futures::pin_mut!(pods, nodes);
        loop {
            use futures::future::Either::{Left, Right};
            let update = tokio::select! {
                event = pods.try_next() => event.map(Left),
                event = nodes.try_next() => event.map(Right),
            }?;
            match update {
                Left(event) => {
                    if let Some((pod, deleted)) = change(event)? {
                        for event in view.update_pod(pod, deleted, gpu)? {
                            yield event;
                        }
                    }
                }
                Right(event) => {
                    if let Some((node, deleted)) = change(event)? {
                        yield view.update_node(node, deleted, gpu)?;
                    }
                }
            }
        }
    })
}

pub(crate) fn watch(client: Client, gpu: String) -> EventStream {
    Box::pin(async_stream::stream! {
        let mut view = Snapshot::default();
        let base = Duration::from_millis(250);
        let mut delay = base;
        loop {
            let start = Instant::now();
            let mut events = session(&client, &gpu, &mut view);
            while let Some(event) = events.next().await {
                match event {
                    Ok(event) => yield event,
                    Err(error) => {
                        tracing::warn!(%error, "Cluster watch interrupted. Relisting after backoff.");
                        break;
                    }
                }
            }
            drop(events);
            if start.elapsed() > Duration::from_secs(30) {
                delay = base;
            }
            sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    })
}
