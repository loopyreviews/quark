//! The services controller: placement, readiness, rollouts, expiry and suspension.

use super::*;
use quark_model::ServiceState;

fn web(name: &str, replicas: u32) -> Value {
    json!({
        "name": name,
        "image": "registry.example.com/team/web:1",
        "port": 8080,
        "replicas": replicas,
        "resources": {"cpu": "1", "memory": "1Gi"},
    })
}

#[tokio::test(start_paused = true)]
async fn replicas_become_ready_and_the_service_runs() {
    let env = Env::new().await;
    let s = env.create_service("grace", web("web", 2)).await;
    env.services().await;
    let pods = env.pods(&s.id).await;
    assert_eq!(pods.len(), 2, "{pods:?}");
    assert_eq!(env.service(&s.id).await.state, ServiceState::Deploying);
    for p in &pods {
        env.cluster.set_running(&Env::ns("grace"), p).unwrap();
    }
    env.services().await;
    let row = env.service(&s.id).await;
    assert_eq!(row.ready_replicas, 2);
    assert_eq!(row.state, ServiceState::Running, "{row:?}");
}

use quark_model::job::reason;
use quark_server::audit::Actor;
use quark_server::work::ops::{self, ServiceAction};

/// Creates a service and brings all its replicas up.
async fn running(env: &Env, owner: &str, spec: Value) -> Service {
    let s = env.create_service(owner, spec).await;
    env.services().await;
    env.run_pods(owner, &s.id).await;
    env.services().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
    s
}

#[tokio::test(start_paused = true)]
async fn the_cluster_ip_selects_ready_replicas() {
    let env = Env::new().await;
    let s = running(&env, "grace", web("web", 2)).await;
    let mut ready = env.cluster.endpoints(&Env::ns("grace"), &s.id).unwrap();
    ready.sort();
    assert_eq!(ready, env.pods(&s.id).await);
}

#[tokio::test(start_paused = true)]
async fn one_ready_replica_of_two_is_degraded_and_a_lost_one_is_replaced() {
    let env = Env::new().await;
    let s = running(&env, "grace", web("web", 2)).await;
    let pods = env.pods(&s.id).await;
    env.cluster.lose_pod(&Env::ns("grace"), &pods[1]);
    env.services().await;
    let row = env.service(&s.id).await;
    assert_eq!(row.state, ServiceState::Degraded, "{row:?}");
    assert_eq!(row.ready_replicas, 1);
    assert!(
        env.events(&s.id)
            .await
            .contains(&"replica_lost".to_string())
    );
    // The replacement is already made; once it is ready the service runs again.
    assert_eq!(env.pods(&s.id).await.len(), 2);
    env.run_pods("grace", &s.id).await;
    env.services().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
}

#[tokio::test(start_paused = true)]
async fn scaling_up_and_down() {
    let env = Env::new().await;
    let s = running(&env, "grace", web("web", 1)).await;
    env.patch_service(&s.id, json!({"replicas": 3}))
        .await
        .unwrap();
    env.services().await;
    assert_eq!(env.pods(&s.id).await.len(), 3);
    assert_eq!(env.service(&s.id).await.state, ServiceState::Degraded);
    env.run_pods("grace", &s.id).await;
    env.services().await;
    assert_eq!(env.service(&s.id).await.ready_replicas, 3);

    env.patch_service(&s.id, json!({"replicas": 1}))
        .await
        .unwrap();
    env.services().await;
    // The highest replicas go first.
    assert_eq!(env.pods(&s.id).await, vec![format!("{}-1-0", s.id)]);
    let row = env.service(&s.id).await;
    assert_eq!((row.state, row.ready_replicas), (ServiceState::Running, 1));
}

#[tokio::test(start_paused = true)]
async fn a_rollout_with_room_surges_one_replica_at_a_time() {
    let env = Env::new().await;
    let s = running(&env, "grace", web("web", 2)).await;
    env.patch_service(&s.id, json!({"env": {"MODE": "fast"}}))
        .await
        .unwrap();
    env.services().await;
    // One new replica beside the two old ones.
    let pods = env.pods(&s.id).await;
    assert_eq!(pods.len(), 3, "{pods:?}");
    assert!(pods.contains(&format!("{}-2-0", s.id)));
    // Until it is ready nothing else moves.
    env.services().await;
    assert_eq!(env.pods(&s.id).await.len(), 3);
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
    for _ in 0..4 {
        env.run_pods("grace", &s.id).await;
        env.services().await;
    }
    let pods = env.pods(&s.id).await;
    assert_eq!(pods, vec![format!("{}-2-0", s.id), format!("{}-2-1", s.id)]);
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
}

#[tokio::test(start_paused = true)]
async fn a_rollout_without_room_replaces_in_place() {
    // Exactly room for two replicas.
    let env = Env::with_nodes(&[node("node-a", 2000, 4096)]).await;
    let s = running(&env, "grace", web("web", 2)).await;
    env.patch_service(&s.id, json!({"env": {"MODE": "fast"}}))
        .await
        .unwrap();
    env.services().await;
    // One old replica is retired to make room, and its successor takes the space.
    env.services().await;
    let pods = env.pods(&s.id).await;
    assert_eq!(pods.len(), 2, "{pods:?}");
    assert!(pods.contains(&format!("{}-2-0", s.id)), "{pods:?}");
    assert_eq!(env.service(&s.id).await.state, ServiceState::Degraded);
    for _ in 0..4 {
        env.run_pods("grace", &s.id).await;
        env.services().await;
    }
    let pods = env.pods(&s.id).await;
    assert_eq!(pods, vec![format!("{}-2-0", s.id), format!("{}-2-1", s.id)]);
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
}

#[tokio::test(start_paused = true)]
async fn a_restart_mid_rollout_finishes_it() {
    let mut env = Env::new().await;
    let s = running(&env, "grace", web("web", 2)).await;
    env.patch_service(&s.id, json!({"env": {"MODE": "fast"}}))
        .await
        .unwrap();
    env.services().await;
    env.restart().await;
    for _ in 0..4 {
        env.run_pods("grace", &s.id).await;
        env.services().await;
    }
    let pods = env.pods(&s.id).await;
    assert_eq!(pods, vec![format!("{}-2-0", s.id), format!("{}-2-1", s.id)]);
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
}

#[tokio::test(start_paused = true)]
async fn stop_start_and_restart() {
    let env = Env::new().await;
    let s = running(&env, "grace", web("web", 1)).await;
    let row = env.service(&s.id).await;
    ops::service_action(&env.state, &Actor::system(), &row, ServiceAction::Stop)
        .await
        .unwrap();
    env.services().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Stopped);
    assert!(env.pods(&s.id).await.is_empty());

    let row = env.service(&s.id).await;
    ops::service_action(&env.state, &Actor::system(), &row, ServiceAction::Start)
        .await
        .unwrap();
    env.services().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Deploying);
    env.run_pods("grace", &s.id).await;
    env.services().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);

    let row = env.service(&s.id).await;
    ops::service_action(&env.state, &Actor::system(), &row, ServiceAction::Restart)
        .await
        .unwrap();
    for _ in 0..3 {
        env.services().await;
        env.run_pods("grace", &s.id).await;
    }
    env.services().await;
    let row = env.service(&s.id).await;
    assert_eq!(row.state, ServiceState::Running);
    assert!(
        env.pods(&s.id).await.iter().all(|p| !p.contains("-1-")),
        "the old replica is replaced"
    );
}

#[tokio::test(start_paused = true)]
async fn a_temporary_service_expires_and_is_kept() {
    let env = Env::new().await;
    let s = running(
        &env,
        "grace",
        json!({
            "name": "demo", "image": "registry.example.com/team/web:1", "port": 8080,
            "resources": {"cpu": "1", "memory": "1Gi"}, "ttl": "1h",
        }),
    )
    .await;
    env.advance(3599).await;
    env.services().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
    env.advance(2).await;
    env.services().await;
    let row = env.service(&s.id).await;
    assert_eq!(row.state, ServiceState::Expired);
    assert!(row.deleted_at.is_none(), "the record is kept");
    env.services().await;
    assert!(env.pods(&s.id).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_service_is_suspended_when_its_owner_runs_out_and_resumes_after() {
    use quark_model::{Window, WindowKind};
    let env = Env::new().await;
    let probe = env.create_service("ada", web("probe", 1)).await;
    let rate = env.service(&probe.id).await.cu_rate;
    // Two hours of one replica a week, and a persistent service created an hour before the week
    // ends: it is reserved only to the boundary, so it fits, and runs out in the next week.
    env.set_policy(
        "grace",
        json!({"persistent_services": true, "cu_weekly": rate * 2.0}),
    )
    .await;
    let end = Window::containing(WindowKind::Week, env.now()).end;
    env.advance(((end - env.now()).num_seconds() - 3600) as u64)
        .await;
    let mut spec = web("web", 1);
    spec["persistent"] = json!(true);
    let s = running(&env, "grace", spec).await;
    for _ in 0..4 {
        env.advance(3600).await;
        env.settle().await;
    }
    let row = env.service(&s.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (ServiceState::Suspended, reason::QUOTA),
        "{row:?}"
    );
    assert!(env.pods(&s.id).await.is_empty());
    assert!(env.events(&s.id).await.contains(&"suspended".to_string()));
    // A new week, but a persistent service needs room to the week's end: still suspended.
    let next = Window::containing(WindowKind::Week, env.now()).end;
    env.advance((next - env.now()).num_seconds() as u64 + 60)
        .await;
    env.settle().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Suspended);
    assert!(env.pods(&s.id).await.is_empty());
    // An hour before that week ends, an hour fits: it resumes.
    let end = Window::containing(WindowKind::Week, env.now()).end;
    env.advance(((end - env.now()).num_seconds() - 3600) as u64)
        .await;
    env.settle().await;
    assert_eq!(env.pods(&s.id).await.len(), 1);
    env.run_pods("grace", &s.id).await;
    env.services().await;
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
}

#[tokio::test(start_paused = true)]
async fn a_replica_on_a_lost_node_moves_to_another() {
    let env = Env::with_nodes(&[node("node-a", 1000, 2048), node("node-b", 1000, 2048)]).await;
    let s = running(&env, "grace", web("web", 2)).await;
    env.cluster.kill_node("node-a");
    control::nodes::pass(&env.state).await.unwrap();
    env.services().await;
    let said = env.state.store.workload_events(&s.id).await.unwrap();
    assert!(
        said.iter().any(|e| e
            .message
            .ends_with("was lost with its node node-a; replacing it.")),
        "{said:?}"
    );
    // There is no room for it elsewhere yet: degraded, with the reason.
    let row = env.service(&s.id).await;
    assert_eq!(
        (row.state, row.ready_replicas),
        (ServiceState::Degraded, 1),
        "{row:?}"
    );
    env.cluster.add_node(node("node-c", 1000, 2048));
    control::nodes::pass(&env.state).await.unwrap();
    env.services().await;
    env.run_pods("grace", &s.id).await;
    env.services().await;
    let rows = env.state.store.pods_of(&s.id).await.unwrap();
    let mut nodes: Vec<&str> = rows.iter().map(|r| r.node.as_str()).collect();
    nodes.sort();
    assert_eq!(nodes, vec!["node-b", "node-c"]);
    assert_eq!(env.service(&s.id).await.state, ServiceState::Running);
}
