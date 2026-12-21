//! A user's compute-unit usage against their limits.
//!
//! Usage comes from the ledger of pod runs, which the stage-2 controllers keep. Until they run,
//! nothing has been admitted, so every window has used and reserved nothing and this is exact:
//! the windows, the limits from the effective policy and zero against them. Stage 2 replaces the
//! body of [`summary`] with the ledger sums; its callers do not change.

use quark_model::cu::{Window, WindowKind};
use quark_model::{Cu, Policy, UsageSummary, WindowUsage};
use quark_store::UserRow;

use crate::state::AppState;

/// The usage of `user`, whose effective policy is `policy`, now.
pub async fn summary(
    state: &AppState,
    _user: &UserRow,
    policy: &Policy,
) -> anyhow::Result<UsageSummary> {
    let now = state.now();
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
