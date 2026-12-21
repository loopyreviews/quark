//! Run against an isolated kind cluster with busybox:1.36 preloaded and the
//! two explicit QUARK_TEST_* settings. No implicit configuration is consulted.

use futures::StreamExt;
use http_body_util::{BodyStream, StreamBody};
use k8s_openapi::api::core::v1::Endpoints;
use kube::{
    Api, Client, Config,
    client::Body,
    config::{KubeConfigOptions, Kubeconfig},
};
use quark_kube::*;
use quark_model::{IdKind, Memory, Resources, VolumeMount, labels, new_id};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};

// Test-only access to the transport and endpoint controller. Neither belongs
// in the production trait or in Quark's ClusterRole.
enum Harness<'a> {
    Fake(&'a FakeCluster),
    Kind(Client, Arc<Notify>),
}
impl Harness<'_> {
    fn disconnect(&self) {
        match self {
            Self::Fake(fake) => fake.disconnect(),
            Self::Kind(_, signal) => signal.notify_one(),
        }
    }
    async fn endpoint(&self, ns: &str, name: &str, pod: &str) {
        timeout(Duration::from_secs(30), async {
            loop {
                let found = match self {
                    Self::Fake(fake) => fake.endpoints(ns, name).unwrap().iter().any(|n| n == pod),
                    Self::Kind(client, _) => Api::<Endpoints>::namespaced(client.clone(), ns)
                        .get_opt(name)
                        .await
                        .unwrap()
                        .and_then(|e| e.subsets)
                        .into_iter()
                        .flatten()
                        .flat_map(|s| s.addresses.unwrap_or_default())
                        .any(|a| a.target_ref.and_then(|r| r.name).as_deref() == Some(pod)),
                };
                if found {
                    break;
                }
                sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("service did not select its ready pod");
    }
}

async fn next(events: &mut EventStream, accept: impl Fn(&ClusterEvent) -> bool) -> ClusterEvent {
    timeout(Duration::from_secs(110), async {
        loop {
            let e = events.next().await.expect("the watch ended");
            if accept(&e) {
                return e;
            }
        }
    })
    .await
    .expect("watch timed out")
}

async fn observed(
    events: &mut EventStream,
    plan: &PodPlan,
    accept: impl Fn(&PodObservation) -> bool,
) -> PodObservation {
    let event = next(events, |e| {
        matches!(e, ClusterEvent::PodObserved(p)
            if p.name == plan.name && p.namespace == plan.namespace && accept(p))
    })
    .await;
    let ClusterEvent::PodObserved(p) = event else {
        unreachable!()
    };
    p
}

async fn delete(c: &dyn Cluster, events: &mut EventStream, p: &PodPlan) {
    c.delete_pod(&p.namespace, &p.name, 30, true).await.unwrap();
    next(
        events,
        |e| matches!(e,ClusterEvent::PodGone(o) if o.name==p.name && o.namespace==p.namespace),
    )
    .await;
    c.delete_pod(&p.namespace, &p.name, 0, true).await.unwrap();
}

async fn contract(c: &dyn Cluster, h: Harness<'_>) {
    let ns = format!("quark-{}", new_id(IdKind::Operation));
    let ns = ns.as_str();
    assert!(!c.health().await.unwrap().is_empty());
    c.runtime_classes().await.unwrap();
    c.metrics().await.unwrap();
    let node = c
        .nodes()
        .await
        .unwrap()
        .into_iter()
        .find(|n| n.ready && !n.cordoned)
        .expect("no ready node");
    let mut events = c.watch();
    next(
        &mut events,
        |e| matches!(e,ClusterEvent::NodeObserved(n) if n.name==node.name),
    )
    .await;
    next(&mut events, |e| matches!(e, ClusterEvent::Resynced)).await;
    for i in 0..2 {
        c.ensure_namespace(ns, &Labels::from([("stage".into(), i.to_string())]))
            .await
            .unwrap();
    }
    let job = |script: &str| PodPlan {
        namespace: ns.into(),
        image: "busybox:1.36".into(),
        node: Some(
            node.labels
                .get("kubernetes.io/hostname")
                .unwrap_or(&node.name)
                .clone(),
        ),
        resources: Resources::new(250, 32, 0),
        command: vec!["sh".into(), "-c".into(), script.into()],
        ..PodPlan::new(&new_id(IdKind::Job), 1, 0, RestartPolicy::Never)
    };
    for _ in 0..2 {
        c.apply_secret(
            ns,
            "greeting",
            &BTreeMap::from([("word".into(), b"hello".to_vec())]),
        )
        .await
        .unwrap();
        c.apply_pull_secret(ns, "pull", "example.com", "ada", "example")
            .await
            .unwrap();
        c.ensure_volume(ns, "models", Memory(64), None)
            .await
            .unwrap();
    }
    let mut p = job("printenv GREETING");
    p.secrets.push(SecretEnv {
        env: "GREETING".into(),
        secret: "greeting".into(),
        key: "word".into(),
    });
    p.volumes.push(VolumeMount {
        name: "models".into(),
        path: "/models".into(),
        size: None,
        read_only: false,
    });
    let first = c.create_pod(&p).await.unwrap();
    assert_eq!(first.uid, c.create_pod(&p).await.unwrap().uid);
    let mut other = p.clone();
    other.command.push("changed".into());
    assert!(matches!(
        c.create_pod(&other).await,
        Err(ClusterError::AlreadyExists(_))
    ));
    let end = observed(&mut events, &p, |o| o.phase == "Succeeded").await;
    assert!(matches!(
        end.state,
        ContainerState::Terminated { exit_code: 0, .. }
    ));
    assert!(c.volume(ns, "models").await.unwrap().bound);
    let mut logs = c.logs(ns, &p.name, LogOptions::default()).await.unwrap();
    let mut data = vec![];
    while let Some(chunk) = logs.next().await {
        data.extend_from_slice(&chunk.unwrap());
    }
    assert!(
        String::from_utf8(data)
            .unwrap()
            .lines()
            .any(|l| l == "hello")
    );
    delete(c, &mut events, &p).await;

    for (script, code) in [
        ("exit 3", 3),
        ("dd if=/dev/zero of=/dev/shm/load bs=1M count=48", 137),
    ] {
        let p = job(script);
        c.create_pod(&p).await.unwrap();
        let end = observed(&mut events, &p, |o| o.phase == "Failed").await;
        assert!(
            matches!(end.state,ContainerState::Terminated{exit_code,reason,..} if exit_code==code && (code!=137 || reason=="OOMKilled"))
        );
        delete(c, &mut events, &p).await;
    }

    let mut p = job("sleep 120");
    p.deadline_seconds = Some(3);
    c.create_pod(&p).await.unwrap();
    observed(&mut events, &p, |o| {
        o.phase == "Failed" && o.reason.as_deref() == Some("DeadlineExceeded")
    })
    .await;
    delete(c, &mut events, &p).await;

    let mut p = job("fail-pull");
    p.image = "example.com/ada/fail-pull:1".into();
    c.create_pod(&p).await.unwrap();
    observed(&mut events,&p,|o|matches!(&o.state,ContainerState::Waiting{reason,..} if matches!(reason.as_str(),"ErrImagePull"|"ImagePullBackOff"))).await;
    delete(c, &mut events, &p).await;

    let id = new_id(IdKind::Service);
    let selector = Labels::from([(labels::ID.into(), id.clone())]);
    let mut svc = PodPlan::new(&id, 1, 0, RestartPolicy::Always);
    svc.namespace = ns.into();
    svc.image = "busybox:1.36".into();
    svc.resources = Resources::new(250, 32, 0);
    svc.command = vec![
        "sh".into(),
        "-c".into(),
        "echo ready > index.html && httpd -p 8080 && while true; do echo hello; sleep 1; done"
            .into(),
    ];
    svc.ports = vec![8080];
    svc.readiness = Some(ReadinessProbe {
        path: "/".into(),
        port: 8080,
    });
    for _ in 0..2 {
        c.apply_service(ns, "web", &selector, 8080, false)
            .await
            .unwrap();
        c.apply_service(ns, "workers", &selector, 8080, true)
            .await
            .unwrap();
    }
    c.create_pod(&svc).await.unwrap();
    let ready = observed(&mut events, &svc, |o| o.ready).await;
    if matches!(h, Harness::Kind(..)) {
        assert!(ready.host_ip.is_some() && ready.pod_ip.is_some());
    }
    h.endpoint(ns, "web", &svc.name).await;
    h.endpoint(ns, "workers", &svc.name).await;
    assert_eq!(c.list_pods(Some(&id)).await.unwrap().len(), 1);
    let mut logs = c
        .logs(
            ns,
            &svc.name,
            LogOptions {
                follow: true,
                tail_lines: Some(0),
                timestamps: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(15), async {
        while !bytes.contains(&b'\n') {
            bytes.extend_from_slice(&logs.next().await.expect("log stream ended").unwrap());
        }
    })
    .await
    .expect("no new log line after follow");
    let text = std::str::from_utf8(&bytes).unwrap();
    let (timestamp, line) = text.split_once(' ').unwrap();
    chrono::DateTime::parse_from_rfc3339(timestamp).unwrap();
    assert!(!line.trim().is_empty());
    drop(logs);
    h.disconnect();
    observed(&mut events, &svc, |o| o.ready && o.uid == ready.uid).await;
    next(&mut events, |e| matches!(e, ClusterEvent::Resynced)).await;
    delete(c, &mut events, &svc).await;
    assert!(matches!(
        c.get_pod(ns, &svc.name).await,
        Err(ClusterError::NotFound(_))
    ));
    for _ in 0..2 {
        c.delete_service(ns, "web").await.unwrap();
        c.delete_service(ns, "workers").await.unwrap();
        c.delete_secret(ns, "greeting").await.unwrap();
        c.delete_secret(ns, "pull").await.unwrap();
        c.delete_volume(ns, "models").await.unwrap();
        c.delete_namespace(ns).await.unwrap();
    }
}

/// A tunnel connector: placed by Kubernetes, listed only by `connectors`, running as user 65532
/// on a read-only root filesystem with the token from a secret. busybox stands in for
/// cloudflared, so nothing is pulled; with `live` the pod really runs and its log is read.
async fn connector_contract(c: &dyn Cluster, live: bool) {
    let ns = format!("quark-{}", new_id(IdKind::Operation));
    let ns = ns.as_str();
    c.ensure_namespace(ns, &Labels::new()).await.unwrap();
    c.apply_secret(
        ns,
        "quark-tunnel-test",
        &BTreeMap::from([("token".into(), b"eyJhIjoi-test".to_vec())]),
    )
    .await
    .unwrap();
    let id = new_id(IdKind::Integration);
    let script = "echo uid=$(id -u) token=${#TUNNEL_TOKEN}; \
        if touch /probe 2>/dev/null; then echo root=writable; else echo root=read-only; fi; \
        exec sleep 3600";
    let plan = PodPlan {
        namespace: ns.into(),
        image: "busybox:1.36".into(),
        command: vec!["sh".into(), "-c".into(), script.into()],
        secrets: vec![SecretEnv {
            env: "TUNNEL_TOKEN".into(),
            secret: "quark-tunnel-test".into(),
            key: "token".into(),
        }],
        resources: Resources::new(100, 128, 0),
        readiness: Some(ReadinessProbe {
            path: "/ready".into(),
            port: 2000,
        }),
        ports: vec![2000],
        role: PodRole::Connector,
        ..PodPlan::new(&id, 1, 0, RestartPolicy::Always)
    };
    let made = c.create_pod(&plan).await.unwrap();
    assert_eq!(made.labels[labels::KIND], CONNECTOR_KIND);
    let found = |pods: Vec<PodObservation>| pods.into_iter().any(|p| p.name == plan.name);
    assert!(found(c.connectors().await.unwrap()));
    assert!(
        !found(c.list_pods(None).await.unwrap()),
        "workload listings leave connectors out"
    );
    if live {
        // Running, but never ready: nothing answers /ready on port 2000.
        let log = timeout(Duration::from_secs(120), async {
            loop {
                let pod = c.get_pod(ns, &plan.name).await.unwrap();
                if matches!(pod.state, ContainerState::Running { .. }) {
                    let mut logs = c.logs(ns, &plan.name, LogOptions::default()).await.unwrap();
                    let mut data = vec![];
                    while let Some(chunk) = logs.next().await {
                        data.extend_from_slice(&chunk.unwrap());
                    }
                    let text = String::from_utf8(data).unwrap();
                    if text.contains("root=") {
                        return text;
                    }
                }
                sleep(Duration::from_secs(1)).await;
            }
        })
        .await
        .expect("the connector ran");
        assert!(log.contains("uid=65532 token=13"), "{log}");
        assert!(log.contains("root=read-only"), "{log}");
        assert!(!c.get_pod(ns, &plan.name).await.unwrap().ready);
    }
    c.delete_pod(ns, &plan.name, 0, true).await.unwrap();
    c.delete_secret(ns, "quark-tunnel-test").await.unwrap();
    c.delete_namespace(ns).await.unwrap();
}

#[tokio::test]
async fn fake_connector_contract() {
    connector_contract(&FakeCluster::simulated(), false).await;
}

#[tokio::test]
async fn kube_connector_contract() {
    let (Ok(file), Ok(context)) = (
        std::env::var("QUARK_TEST_KUBECONFIG"),
        std::env::var("QUARK_TEST_KUBE_CONTEXT"),
    ) else {
        eprintln!("Skipping the live connector contract without both explicit test settings.");
        return;
    };
    let c = KubeCluster::from_kubeconfig(&file, &context, Default::default())
        .await
        .unwrap();
    connector_contract(&c, true).await;
}

#[tokio::test(start_paused = true)]
async fn fake_contract() {
    let fake = FakeCluster::simulated();
    contract(&fake, Harness::Fake(&fake)).await;
}

#[tokio::test]
async fn kube_contract() {
    let (Ok(file), Ok(context)) = (
        std::env::var("QUARK_TEST_KUBECONFIG"),
        std::env::var("QUARK_TEST_KUBE_CONTEXT"),
    ) else {
        eprintln!("Skipping live contract without both explicit test settings.");
        return;
    };
    assert!(!context.trim().is_empty());
    let explicit = KubeCluster::from_kubeconfig(&file, &context, Default::default())
        .await
        .unwrap();
    assert!(!explicit.health().await.unwrap().is_empty());
    let config = Config::from_custom_kubeconfig(
        Kubeconfig::read_from(file).unwrap(),
        &KubeConfigOptions {
            context: Some(context),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let api = Client::try_from(config).unwrap();
    let signal = Arc::new(Notify::new());
    let harness = Harness::Kind(api.clone(), signal.clone());
    // Drop one live watch response mid-stream, leaving ordinary requests intact.
    let service = tower::service_fn(move |req: http::Request<Body>| {
        let client = api.clone();
        let signal = signal.clone();
        async move {
            let watch = req.uri().query().is_some_and(|q| q.contains("watch=true"));
            let response = client.send(req).await?;
            Ok::<_, kube::Error>(response.map(|body| {
                StreamBody::new(BodyStream::new(body).take_until(async move {
                    if watch {
                        signal.notified().await
                    } else {
                        futures::future::pending().await
                    }
                }))
            }))
        }
    });
    let cluster = KubeCluster::new(Client::new(service, "default"), Default::default());
    contract(&cluster, harness).await;
}
