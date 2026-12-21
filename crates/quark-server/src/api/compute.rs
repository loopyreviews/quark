//! Nodes, capacity and compute-unit usage. Usage comes from the ledger through `quark-sched`:
//! the rate fixed at admission multiplied by the time pods ran, never sampled usage.

use std::collections::BTreeMap;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::routing::get;
use chrono::{DateTime, TimeDelta, Utc};
use quark_model::cu::{Window, WindowKind};
use quark_model::{
    ApiError, AuditOutcome, Capacity, Cu, Node, NodePatch, NodeUsage, UsageGroup, UsageLine,
    UsageSeries, UsageSummary, UserUsage,
};
use quark_sched::Interval;
use quark_store::{IntervalRow, NodeSettings, PodKind};
use serde::Deserialize;

use crate::api::invalid_field;
use crate::auth::{Admin, Reader};
use crate::error::{ApiResult, AppError, Body, Path, Query};
use crate::state::AppState;
use crate::work::snapshot::{self, World};

/// The shortest step of a usage series.
const MIN_STEP: u64 = 3600;
/// The most buckets one series may have.
const MAX_BUCKETS: u64 = 10_000;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/nodes", get(nodes))
        .route("/nodes/{name}", get(node).patch(patch_node))
        .route("/capacity", get(capacity))
        .route("/usage", get(usage))
        .route("/usage/users", get(usage_users))
        .route("/usage/nodes", get(usage_nodes))
        .route("/usage/series", get(usage_series))
}

fn views(state: &AppState, world: &World) -> Vec<Node> {
    let live = state.live.get();
    world
        .snap
        .nodes
        .iter()
        .map(|n| {
            let mut v = quark_sched::node_view(n, &world.snap);
            v.usage = live.as_ref().and_then(|m| m.nodes.get(&n.name).copied());
            v
        })
        .collect()
}

async fn nodes(State(state): State<AppState>, Reader(_): Reader) -> ApiResult<Json<Vec<Node>>> {
    let world = snapshot::world(&state).await?;
    Ok(Json(views(&state, &world)))
}

async fn find_node(state: &AppState, name: &str) -> Result<Node, AppError> {
    let world = snapshot::world(state).await?;
    views(state, &world)
        .into_iter()
        .find(|n| n.name == name)
        .ok_or_else(|| ApiError::not_found(format!("node {name}")).into())
}

async fn node(
    State(state): State<AppState>,
    Reader(_): Reader,
    Path(name): Path<String>,
) -> ApiResult<Json<Node>> {
    Ok(Json(find_node(&state, &name).await?))
}

async fn patch_node(
    State(state): State<AppState>,
    Admin(auth): Admin,
    Path(name): Path<String>,
    Body(p): Body<NodePatch>,
) -> ApiResult<Json<Node>> {
    if let Some(pool) = &p.pool
        && let Err(e) = quark_model::ids::validate_name("pool", pool)
    {
        return Err(invalid_field(
            "pool",
            "invalid_name",
            crate::api::sentence(&e.to_string()),
        ));
    }
    let row = state
        .store
        .node_by_name(&name)
        .await?
        .filter(|n| n.gone_at.is_none())
        .ok_or_else(|| AppError::from(ApiError::not_found(format!("node {name}"))))?;
    if let Some(r) = &p.reserve
        && (r.cpu > row.allocatable.cpu
            || r.memory > row.allocatable.memory
            || r.gpu > row.allocatable.gpu)
    {
        return Err(invalid_field(
            "reserve",
            "over_allocatable",
            format!(
                "The reserve cannot be more than what the node has: {}.",
                row.allocatable
            ),
        ));
    }
    state
        .store
        .configure_node(
            &name,
            &NodeSettings {
                schedulable: p.schedulable,
                pool: p.pool.clone(),
                reserve: p.reserve.map(Some),
            },
        )
        .await?;
    let mut what = Vec::new();
    if let Some(s) = p.schedulable {
        what.push(if s {
            "schedulable".to_string()
        } else {
            "not schedulable".into()
        });
    }
    if let Some(pool) = &p.pool {
        what.push(format!("pool {pool}"));
    }
    if let Some(r) = &p.reserve {
        what.push(format!("reserve {r}"));
    }
    state
        .audit(
            &auth.actor(),
            "node.update",
            Some(&name),
            AuditOutcome::Ok,
            format!("Changed node {name}: {}.", what.join(", ")),
        )
        .await;
    state.hub.changed("nodes", Some(&name), None);
    // The next scheduling pass uses the new settings.
    state.wake.room();
    Ok(Json(find_node(&state, &name).await?))
}

async fn capacity(State(state): State<AppState>, Reader(_): Reader) -> ApiResult<Json<Capacity>> {
    let world = snapshot::world(&state).await?;
    let mut c = quark_sched::capacity(&world.snap);
    // Every user's usage, not only the active users' the snapshot carries.
    let now = world.snap.now;
    let all = state
        .store
        .intervals_overlapping(snapshot::ledger_from(now), now)
        .await?;
    c.week_used = used_in(&all, Window::containing(WindowKind::Week, now), now);
    c.month_used = used_in(&all, Window::containing(WindowKind::Month, now), now);
    Ok(Json(c))
}

fn used_in(rows: &[IntervalRow], window: Window, now: DateTime<Utc>) -> Cu {
    let intervals: Vec<Interval> = rows
        .iter()
        .map(|i| Interval {
            rate: Cu(i.cu_rate),
            start: i.started_at,
            end: i.ended_at,
        })
        .collect();
    quark_sched::usage_in_window(&intervals, window, now)
}

#[derive(Debug, Default, Deserialize)]
struct UsageQuery {
    user: Option<String>,
}

/// The usage of `username` in the world; a user the snapshot lacks (suspended) has the zero
/// summary of their policy.
fn summary_of(state: &AppState, world: &World, user: &quark_store::UserRow) -> UsageSummary {
    if let Some(s) = quark_sched::usage_summary(&user.username, &world.snap) {
        return s;
    }
    let policy = state.policy_of(user);
    let now = world.snap.now;
    let window = |kind| {
        quark_model::WindowUsage::new(
            kind,
            Window::containing(kind, now),
            Cu::ZERO,
            Cu::ZERO,
            policy.cu_limit(kind),
        )
    };
    UsageSummary {
        week: window(WindowKind::Week),
        month: window(WindowKind::Month),
        rate: Cu::ZERO,
    }
}

async fn usage(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Query(q): Query<UsageQuery>,
) -> ApiResult<Json<UsageSummary>> {
    let user = match q.user.as_deref() {
        Some(name) if name != auth.user.username => {
            if !auth.is_admin() {
                return Err(
                    ApiError::forbidden("Only admins can see another user's usage.")
                        .hint("Leave out user= to see your own.")
                        .into(),
                );
            }
            state
                .store
                .user_by_username(name)
                .await?
                .ok_or_else(|| AppError::from(ApiError::not_found(format!("user {name}"))))?
        }
        _ => auth.user.clone(),
    };
    let world = snapshot::world(&state).await?;
    Ok(Json(summary_of(&state, &world, &user)))
}

async fn usage_users(
    State(state): State<AppState>,
    Admin(_): Admin,
) -> ApiResult<Json<Vec<UserUsage>>> {
    let world = snapshot::world(&state).await?;
    let jobs: BTreeMap<String, (u32, u32)> = state
        .store
        .job_counts()
        .await?
        .into_iter()
        .map(|(u, r, q)| (u, (r, q)))
        .collect();
    let services: BTreeMap<String, u32> = state.store.service_counts().await?.into_iter().collect();
    let mut users: Vec<_> = world.users.values().collect();
    users.sort_by(|a, b| a.username.cmp(&b.username));
    let out = users
        .into_iter()
        .map(|u| {
            let (running_jobs, queued_jobs) = jobs.get(&u.id).copied().unwrap_or_default();
            UserUsage {
                username: u.username.clone(),
                display_name: u.display_name.clone(),
                avatar_url: u.avatar_url(),
                usage: summary_of(&state, &world, u),
                running_jobs,
                queued_jobs,
                services: services.get(&u.id).copied().unwrap_or_default(),
            }
        })
        .collect();
    Ok(Json(out))
}

async fn usage_nodes(
    State(state): State<AppState>,
    Reader(_): Reader,
) -> ApiResult<Json<Vec<NodeUsage>>> {
    let world = snapshot::world(&state).await?;
    let now = world.snap.now;
    let all = state
        .store
        .intervals_overlapping(snapshot::ledger_from(now), now)
        .await?;
    let out = views(&state, &world)
        .into_iter()
        .map(|n| {
            let mine: Vec<IntervalRow> = all.iter().filter(|i| i.node == n.name).cloned().collect();
            NodeUsage {
                week: used_in(&mine, Window::containing(WindowKind::Week, now), now),
                month: used_in(&mine, Window::containing(WindowKind::Month, now), now),
                capacity_rate: n.capacity_rate,
                rate: n.rate,
                node: n.name,
            }
        })
        .collect();
    Ok(Json(out))
}

#[derive(Debug, Default, Deserialize)]
struct SeriesQuery {
    #[serde(default)]
    group: UsageGroup,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    step: Option<u64>,
    user: Option<String>,
}

async fn usage_series(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Query(q): Query<SeriesQuery>,
) -> ApiResult<Json<UsageSeries>> {
    let now = state.now();
    let to = q.to.unwrap_or(now);
    let from = q.from.unwrap_or(to - TimeDelta::days(7));
    let step = q.step.unwrap_or(MIN_STEP);
    if step < MIN_STEP {
        return Err(invalid_field(
            "step",
            "too_small",
            format!("step must be at least {MIN_STEP} seconds."),
        ));
    }
    if from >= to {
        return Err(invalid_field("from", "after_to", "from must be before to."));
    }
    let buckets = ((to - from).num_seconds().max(0) as u64).div_ceil(step);
    if buckets > MAX_BUCKETS {
        return Err(invalid_field(
            "step",
            "too_many_buckets",
            format!(
                "That range and step make {buckets} buckets; the most is {MAX_BUCKETS}. Use a larger step."
            ),
        ));
    }
    // Members always get their own; an admin gets everyone's, or one user's.
    let only: Option<String> = if auth.is_admin() {
        match q.user.as_deref() {
            Some(name) => Some(
                state
                    .store
                    .user_by_username(name)
                    .await?
                    .ok_or_else(|| AppError::from(ApiError::not_found(format!("user {name}"))))?
                    .id,
            ),
            None => None,
        }
    } else {
        Some(auth.user.id.clone())
    };
    let rows: Vec<IntervalRow> = state
        .store
        .intervals_overlapping(from, to)
        .await?
        .into_iter()
        .filter(|i| only.as_deref().is_none_or(|u| i.user_id == u))
        .collect();
    let mut lines: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let step_delta = TimeDelta::seconds(step as i64);
    for i in &rows {
        let key = match q.group {
            UsageGroup::Total => "total".to_string(),
            UsageGroup::User => i.owner.clone(),
            UsageGroup::Node => i.node.clone(),
            UsageGroup::Kind => match i.kind {
                PodKind::Job => "job".to_string(),
                PodKind::Service => "service".to_string(),
            },
            UsageGroup::Workload => i.workload_id.clone(),
        };
        let values = lines
            .entry(key)
            .or_insert_with(|| vec![0.0; buckets as usize]);
        let start = i.started_at.max(from);
        let end = i.ended_at.unwrap_or(now).min(to);
        if end <= start {
            continue;
        }
        let first = ((start - from).num_seconds().max(0) as u64 / step) as usize;
        let mut b = first;
        while b < values.len() {
            let b_start = from + step_delta * b as i32;
            let b_end = (b_start + step_delta).min(to);
            if b_start >= end {
                break;
            }
            let overlap = end.min(b_end) - start.max(b_start);
            if overlap > TimeDelta::zero() {
                values[b] += i.cu_rate * overlap.num_milliseconds() as f64 / 3_600_000.0;
            }
            b += 1;
        }
    }
    if lines.is_empty() && q.group == UsageGroup::Total {
        lines.insert("total".into(), vec![0.0; buckets as usize]);
    }
    let series = lines
        .into_iter()
        .map(|(key, values)| UsageLine {
            total: Cu(values.iter().sum()),
            values: values.into_iter().map(Cu).collect(),
            key,
        })
        .collect();
    Ok(Json(UsageSeries {
        from,
        to,
        step,
        group: q.group,
        series,
    }))
}
