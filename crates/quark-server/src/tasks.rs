//! Background work: housekeeping, writing token use, forgetting old rate-limit entries. Each loop
//! stops when the server shuts down.

use std::time::Duration;

use quark_store::Retention;

use crate::state::AppState;

const HOUSEKEEPING_EVERY: Duration = Duration::from_secs(10 * 60);
const TOKEN_USE_EVERY: Duration = Duration::from_secs(60);
const LIMITER_PRUNE_EVERY: Duration = Duration::from_secs(5 * 60);

/// Starts the background loops. They end when [`AppState::begin_shutdown`] is called.
pub fn spawn(state: &AppState) -> Vec<tokio::task::JoinHandle<()>> {
    vec![
        every(
            state,
            HOUSEKEEPING_EVERY,
            |s| async move { housekeep(&s).await },
        ),
        every(state, TOKEN_USE_EVERY, |s| async move {
            if let Err(e) = s.flush_token_use().await {
                tracing::warn!(error = %e, "cannot record token use; will try again");
            }
        }),
        every(state, LIMITER_PRUNE_EVERY, |s| async move {
            s.limiter.prune(s.now());
        }),
    ]
}

fn every<F, Fut>(state: &AppState, period: Duration, f: F) -> tokio::task::JoinHandle<()>
where
    F: Fn(AppState) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send,
{
    let state = state.clone();
    let mut stop = state.shutdown_signal();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(period);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => f(state.clone()).await,
                _ = AppState::stopping(&mut stop) => break,
            }
        }
    })
}

/// Deletes what has expired, and logs how much.
pub async fn housekeep(state: &AppState) {
    match state
        .store
        .housekeep(state.now(), Retention::default())
        .await
    {
        Ok(done) if done.total() > 0 => tracing::info!(
            sessions = done.sessions,
            device_codes = done.device_codes,
            invites = done.invites,
            idempotency_keys = done.idempotency_keys,
            audit_entries = done.audit_entries,
            "housekeeping removed expired records"
        ),
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "housekeeping failed; will try again"),
    }
}
