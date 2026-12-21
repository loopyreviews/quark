//! A user's compute-unit usage against their limits, from the ledger of pod runs through
//! `quark-sched`: what ran in each window, what running work still reserves, and the limits of
//! their effective policy.

use quark_model::cu::{Window, WindowKind};
use quark_model::{Cu, Policy, UsageSummary, WindowUsage};
use quark_store::UserRow;

use crate::state::AppState;
use crate::work::snapshot;

/// The usage of `user`, whose effective policy is `policy`, now.
pub async fn summary(
    state: &AppState,
    user: &UserRow,
    policy: &Policy,
) -> anyhow::Result<UsageSummary> {
    let world = snapshot::world(state).await?;
    if let Some(s) = quark_sched::usage_summary(&user.username, &world.snap) {
        return Ok(s);
    }
    // Not in the snapshot (not active): nothing of theirs can run, so nothing is reserved.
    let now = world.snap.now;
    let window = |kind| {
        WindowUsage::new(
            kind,
            Window::containing(kind, now),
            Cu::ZERO,
            Cu::ZERO,
            policy.cu_limit(kind),
        )
    };
    Ok(UsageSummary {
        week: window(WindowKind::Week),
        month: window(WindowKind::Month),
        rate: Cu::ZERO,
    })
}
