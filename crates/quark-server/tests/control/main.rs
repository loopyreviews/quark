//! Controller tests: the real controllers against the fake cluster in scripted mode, with time
//! paused and moved by hand, so every step of a workload's life happens when the test says.
//!
//! Each test calls controller passes directly instead of running the loops, which makes the order
//! of events deterministic. "Restarting the server" is dropping the state and building a new one
//! on the same data directory and cluster.

mod accounting;
mod jobs;
mod services;

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use quark_kube::{Cluster, FakeCluster, NodeObservation};
use quark_model::{Job, JobSpec, JobState, PolicyPatch, Role, Service, ServiceSpec, ids};
use quark_server::clock::TokioClock;
use quark_server::control;
use quark_server::state::Parts;
use quark_server::work::submit::{self, Outcome, Submitter};
use quark_server::{AppState, Config};
use quark_store::{JobRow, NewUser, ServiceRow, Store, UserRow};
use serde_json::{Value, json};

pub const SETUP_TOKEN: &str = "setup-token-for-tests-0123456789";

/// A ready node with `cpu` millicores and `memory` MiB.
pub fn node(name: &str, cpu: u32, memory: u64) -> NodeObservation {
    let capacity = quark_model::Resources::new(cpu, memory, 0);
    NodeObservation {
        name: name.into(),
        ready: true,
        capacity,
        allocatable: capacity,
        labels: [("kubernetes.io/hostname".to_string(), name.to_string())].into(),
        ..Default::default()
    }
}

/// The platform under test.
pub struct Env {
    pub state: AppState,
    pub cluster: Arc<FakeCluster>,
    pub clock: Arc<TokioClock>,
    dir: tempfile::TempDir,
}

impl Env {
    /// A platform with one 8-core, 16 GiB node and no reserve, and the users ada (admin) and
    /// grace and linus (members).
    pub async fn new() -> Env {
        Env::with_nodes(&[node("node-a", 8000, 16384)]).await
    }

    pub async fn with_nodes(nodes: &[NodeObservation]) -> Env {
        hold_time();
        let dir = tempfile::tempdir().unwrap();
        let cluster = Arc::new(FakeCluster::scripted());
        // As on a real cluster: the namespace Quark is installed in was made by whoever
        // installed it, and is not Quark's to make or adopt.
        cluster.add_namespace("quark");
        for n in nodes {
            cluster.add_node(n.clone());
        }
        // The fake's clock starts at its own creation; anchor the server's to the same instant.
        let clock = Arc::new(TokioClock::new(Utc::now()));
        let state = build(dir.path(), cluster.clone(), clock.clone()).await;
        let mut settings = (*state.settings()).clone();
        settings.defaults.node_reserve = quark_model::Resources::ZERO;
        state
            .store
            .put_settings(&settings, state.now())
            .await
            .unwrap();
        state.set_settings(settings);
        for (name, role) in [
            ("ada", Role::Admin),
            ("grace", Role::Member),
            ("linus", Role::Member),
        ] {
            state
                .store
                .insert_user(&NewUser {
                    id: ids::new_id(ids::IdKind::User),
                    username: name.into(),
                    email: Some(format!("{name}@example.com")),
                    email_confirmed: true,
                    display_name: name.into(),
                    role,
                    password_hash: None,
                    overrides: PolicyPatch::default(),
                    now: state.now(),
                })
                .await
                .unwrap();
        }
        // Start every test a minute into a fresh week, so no test crosses a quota window by
        // accident of when it runs.
        let week = quark_model::Window::containing(quark_model::WindowKind::Week, state.now());
        let to_next = (week.end - state.now()).num_milliseconds() as u64 + 60_000;
        tokio::time::advance(Duration::from_millis(to_next)).await;
        control::nodes::pass(&state).await.unwrap();
        Env {
            state,
            cluster,
            clock,
            dir,
        }
    }

    /// Drops the server's state and builds it again on the same data and cluster: a restart.
    pub async fn restart(&mut self) {
        let fresh = build(self.dir.path(), self.cluster.clone(), self.clock.clone()).await;
        self.state.begin_shutdown();
        self.state = fresh;
    }

    pub async fn user(&self, name: &str) -> UserRow {
        self.state
            .store
            .user_by_username(name)
            .await
            .unwrap()
            .unwrap()
    }

    /// Gives `name` policy overrides.
    pub async fn set_policy(&self, name: &str, patch: Value) {
        let user = self.user(name).await;
        let overrides: PolicyPatch = serde_json::from_value(patch).unwrap();
        self.state
            .store
            .update_user(
                &user.id,
                &quark_store::UserChanges {
                    overrides: Some(overrides),
                    ..Default::default()
                },
                self.state.now(),
            )
            .await
            .unwrap();
    }

    pub async fn try_submit(
        &self,
        owner: &str,
        spec: Value,
    ) -> Result<Job, quark_server::error::AppError> {
        let user = self.user(owner).await;
        let actor = quark_server::audit::Actor::system().as_user(owner);
        let who = Submitter {
            actor: &actor,
            owner: &user,
            admin: user.is_admin(),
        };
        let spec: JobSpec = serde_json::from_value(spec).unwrap();
        match submit::submit_job(&self.state, &who, spec, false).await? {
            Outcome::Created(j) => Ok(j),
            Outcome::DryRun(_) => unreachable!("not a dry run"),
        }
    }

    /// Submits a job as `owner` through the API's own path.
    pub async fn submit(&self, owner: &str, spec: Value) -> Job {
        match self.try_submit(owner, spec).await {
            Ok(j) => j,
            Err(e) => panic!("submit failed: {:?}", e.api()),
        }
    }

    pub async fn create_service(&self, owner: &str, spec: Value) -> Service {
        let user = self.user(owner).await;
        let actor = quark_server::audit::Actor::system().as_user(owner);
        let who = Submitter {
            actor: &actor,
            owner: &user,
            admin: user.is_admin(),
        };
        let spec: ServiceSpec = serde_json::from_value(spec).unwrap();
        match submit::submit_service(&self.state, &who, spec, false).await {
            Ok(Outcome::Created(s)) => s,
            Ok(Outcome::DryRun(_)) => unreachable!("not a dry run"),
            Err(e) => panic!("create failed: {:?}", e.api()),
        }
    }

    /// Changes a service as its owner would with `PATCH /services/{id}`.
    pub async fn patch_service(
        &self,
        id: &str,
        patch: Value,
    ) -> Result<Service, quark_server::error::AppError> {
        let row = self.service(id).await;
        let user = self.user(&row.owner).await;
        let actor = quark_server::audit::Actor::system().as_user(&row.owner);
        let who = Submitter {
            actor: &actor,
            owner: &user,
            admin: user.is_admin(),
        };
        let patch: quark_model::ServicePatch = serde_json::from_value(patch).unwrap();
        match submit::patch_service(&self.state, &who, &row, patch, false).await? {
            Outcome::Created(s) => Ok(s),
            Outcome::DryRun(_) => unreachable!("not a dry run"),
        }
    }

    pub async fn job(&self, id: &str) -> JobRow {
        self.state.store.job_by_id(id).await.unwrap().unwrap()
    }

    pub async fn service(&self, id: &str) -> ServiceRow {
        self.state.store.service_by_id(id).await.unwrap().unwrap()
    }

    /// Every controller once, in order.
    pub async fn settle(&self) {
        control::settle(&self.state).await.unwrap();
    }

    /// Every controller, `n` times.
    pub async fn settle_n(&self, n: usize) {
        for _ in 0..n {
            self.settle().await;
        }
    }

    pub async fn scheduler(&self) {
        control::scheduler::pass(&self.state).await.unwrap();
    }

    pub async fn jobs(&self) {
        control::jobs::pass(&self.state).await.unwrap();
    }

    pub async fn services(&self) {
        control::services::pass(&self.state).await.unwrap();
    }

    pub async fn ledger(&self) {
        control::ledger::pass(&self.state).await.unwrap();
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.state.now()
    }

    /// Moves time on, for the server and the fake together.
    pub async fn advance(&self, secs: u64) {
        tokio::time::advance(Duration::from_secs(secs)).await;
    }

    /// The pods of a workload in the cluster, by name.
    pub async fn pods(&self, id: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .cluster
            .list_pods(Some(id))
            .await
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        names.sort();
        names
    }

    /// Marks every pod of a workload running and ready.
    pub async fn run_pods(&self, owner: &str, id: &str) {
        for p in self.pods(id).await {
            self.cluster.set_running(&Env::ns(owner), &p).unwrap();
        }
    }

    /// Ends every pod of a workload with `code`.
    pub async fn finish_pods(&self, owner: &str, id: &str, code: i32) {
        for p in self.pods(id).await {
            self.cluster.finish(&Env::ns(owner), &p, code).unwrap();
        }
    }

    /// Admits and starts a job: a scheduler pass, its pods running, a jobs pass.
    pub async fn start(&self, owner: &str, id: &str) {
        self.scheduler().await;
        self.run_pods(owner, id).await;
        self.jobs().await;
        assert_eq!(
            self.job(id).await.state,
            JobState::Running,
            "{:?}",
            self.job(id).await
        );
    }

    /// The kinds of a workload's events, oldest first.
    pub async fn events(&self, id: &str) -> Vec<String> {
        self.state
            .store
            .workload_events(id)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }

    pub fn ns(owner: &str) -> String {
        ids::user_namespace(owner)
    }
}

/// Keeps a paused runtime from ever being idle, so Tokio never skips time forward on its own.
///
/// A paused clock jumps to the next timer whenever the runtime has nothing to do, and waiting
/// for SQLite (which answers from its own thread) looks like nothing to do: the pool's acquire
/// timeout would fire at once. With this task always ready, time moves only when a test calls
/// [`Env::advance`]. The short real sleep keeps it from spinning a core.
fn hold_time() {
    tokio::spawn(async {
        loop {
            std::thread::sleep(Duration::from_micros(200));
            tokio::task::yield_now().await;
        }
    });
}

async fn build(
    dir: &std::path::Path,
    cluster: Arc<FakeCluster>,
    clock: Arc<TokioClock>,
) -> AppState {
    let config = Config::for_tests(dir, SETUP_TOKEN);
    let store = Store::open(dir).await.unwrap();
    let (state, _) = AppState::new(Parts {
        store,
        config,
        cluster,
        clock,
    })
    .await
    .unwrap();
    state
}

/// A one-worker job spec.
pub fn job(name: &str, cpu: &str, memory: &str, command: &[&str]) -> Value {
    json!({
        "name": name,
        "image": "registry.example.com/team/work:1",
        "command": command,
        "resources": {"cpu": cpu, "memory": memory},
    })
}
