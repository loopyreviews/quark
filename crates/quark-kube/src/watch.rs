use super::*;
use futures::{StreamExt, TryStreamExt};
use k8s_openapi::api::core::v1::{Node, Pod};
use kube::{
    Api, Client, ResourceExt,
    api::{WatchEvent, WatchParams},
};
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// How long the server is asked to keep a watch open. It ends the watch then: that is how a
/// healthy one closes, several hundred times a day.
const WATCH_SECS: u32 = 240;
/// A close this much short of the limit still counts as that one.
const WATCH_SLACK: Duration = Duration::from_secs(10);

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

fn change<T>(event: WatchEvent<T>) -> Result<Option<(T, bool)>> {
    match event {
        WatchEvent::Bookmark(_) => Ok(None),
        WatchEvent::Added(v) | WatchEvent::Modified(v) => Ok(Some((v, false))),
        WatchEvent::Deleted(v) => Ok(Some((v, true))),
        WatchEvent::Error(e) => Err(kube::Error::Api(e).into()),
    }
}

// Both watches start at their respective list versions, including after a 410.
// Restart them together so Resynced always denotes a complete pair of lists.
// The stream ends, without an error, when the server closes either watch.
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
        let params = WatchParams::default().timeout(WATCH_SECS);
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
                Left(None) | Right(None) => break,
                Left(Some(event)) => {
                    if let Some((pod, deleted)) = change(event)? {
                        for event in view.update_pod(pod, deleted, gpu)? {
                            yield event;
                        }
                    }
                }
                Right(Some(event)) => {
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
            let mut failed = false;
            while let Some(event) = events.next().await {
                match event {
                    Ok(event) => yield event,
                    Err(error) => {
                        tracing::warn!(%error, "Cluster watch interrupted. Relisting after backoff.");
                        failed = true;
                        break;
                    }
                }
            }
            drop(events);
            let ran = start.elapsed();
            if !failed {
                if routine(ran) {
                    tracing::debug!("Cluster watch reached its time limit. Relisting.");
                } else {
                    tracing::warn!(
                        after_secs = ran.as_secs(),
                        "Cluster watch closed early. Relisting after backoff."
                    );
                }
            }
            if ran > Duration::from_secs(30) {
                delay = base;
            }
            sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    })
}

/// Whether watches that closed without an error ran to the limit they asked for. Only a close
/// that comes sooner says that something between here and the cluster went away.
fn routine(ran: Duration) -> bool {
    ran + WATCH_SLACK >= Duration::from_secs(WATCH_SECS.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kube::client::Body;
    use std::convert::Infallible;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// An API server with no pods and no nodes, whose watches stay open for `open` and then
    /// close the way the real one closes them: the response simply ends.
    fn server(open: Duration, lists: Arc<AtomicUsize>) -> Client {
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let lists = lists.clone();
            async move {
                let body = if req.uri().query().is_some_and(|q| q.contains("watch=true")) {
                    sleep(open).await;
                    Body::empty()
                } else {
                    lists.fetch_add(1, Ordering::SeqCst);
                    let kind = if req.uri().path().ends_with("/pods") {
                        "PodList"
                    } else {
                        "NodeList"
                    };
                    Body::from(
                        serde_json::json!({
                            "apiVersion": "v1",
                            "kind": kind,
                            "metadata": {"resourceVersion": "7"},
                            "items": [],
                        })
                        .to_string()
                        .into_bytes(),
                    )
                };
                Ok::<_, Infallible>(http::Response::new(body))
            }
        });
        Client::new(service, "default")
    }

    async fn resyncs(events: &mut EventStream, n: usize) {
        for _ in 0..n {
            while !matches!(
                events.next().await.expect("the watch never ends"),
                ClusterEvent::Resynced
            ) {}
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_that_reaches_its_limit_is_followed_by_a_fresh_listing() {
        let lists = Arc::new(AtomicUsize::new(0));
        let limit = Duration::from_secs(WATCH_SECS.into());
        let mut events = watch(server(limit, lists.clone()), "example.com/gpu".into());
        let start = Instant::now();
        resyncs(&mut events, 3).await;
        // Pods and nodes, once for each of the three sessions.
        assert_eq!(lists.load(Ordering::SeqCst), 6);
        // The pause between sessions stays at its shortest: a routine close is not a failure.
        assert_eq!(start.elapsed(), limit * 2 + Duration::from_millis(500));
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_that_closes_early_is_listed_again_more_and_more_slowly() {
        let lists = Arc::new(AtomicUsize::new(0));
        let mut events = watch(
            server(Duration::ZERO, lists.clone()),
            "example.com/gpu".into(),
        );
        let start = Instant::now();
        resyncs(&mut events, 5).await;
        assert_eq!(lists.load(Ordering::SeqCst), 10);
        // 250 ms, then twice that each time: 250 + 500 + 1000 + 2000.
        assert_eq!(start.elapsed(), Duration::from_millis(3750));
    }

    #[test]
    fn only_a_close_at_the_time_limit_is_routine() {
        let limit = Duration::from_secs(WATCH_SECS.into());
        assert!(routine(limit));
        assert!(routine(limit + Duration::from_secs(2)));
        assert!(routine(limit - WATCH_SLACK));
        assert!(!routine(limit - WATCH_SLACK - Duration::from_secs(1)));
        assert!(!routine(Duration::ZERO));
    }
}
