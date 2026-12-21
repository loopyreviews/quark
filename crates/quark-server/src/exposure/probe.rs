//! The probe, as the server runs it: a made-up name under a domain must be answered by this
//! Quark's public gateway with the keyed digest of a fresh nonce. See
//! [`quark_cloudflare::probe`] for how the request is made safely.
//!
//! A probe runs when an integration is set up or checked and after a reconcile changed something
//! in Cloudflare. Any of those can come too early (the tunnel is not connected yet, the record
//! has not spread) or meet a passing fault, and the answer would then stand for good. So a loop
//! asks again, for every integration whose last probe did not reach this Quark: soon after a
//! connector comes up or the server starts, then slowly for as long as it takes.

use std::time::Duration;

use quark_cloudflare::ProbeOutcome;

use super::Exposure;
use super::health::ConnectorState;
use crate::state::AppState;

/// How long between probes of the integrations that are not known to lead here.
const EVERY: Duration = Duration::from_secs(120);
/// How long between probes right after something changed, and how many of those are made
/// before going back to the slow pace.
const SOON: Duration = Duration::from_secs(10);
const SOON_TRIES: u32 = 6;

fn kind(o: Option<&ProbeOutcome>) -> u8 {
    match o {
        None => 0,
        Some(ProbeOutcome::Ours { .. }) => 1,
        Some(ProbeOutcome::Wrong { .. }) => 2,
        Some(ProbeOutcome::Unknown { .. }) => 3,
    }
}

async fn ask(state: &AppState, domain: &str) -> ProbeOutcome {
    let gateway = match super::serve::gateway(state) {
        Ok(g) => g,
        Err(e) => {
            return ProbeOutcome::Unknown {
                hostname: domain.to_string(),
                message: format!("The probe could not run: {e}."),
            };
        }
    };
    let settings = Exposure::of(state)
        .map(|e| e.outside().probe)
        .unwrap_or_default();
    let expected = move |nonce: &str| gateway.probe_answer(nonce);
    quark_cloudflare::probe(&settings, domain, &expected).await
}

/// Probes `domain` and says what answered.
pub async fn run(state: &AppState, domain: &str) -> ProbeOutcome {
    let outcome = ask(state, domain).await;
    match &outcome {
        ProbeOutcome::Ours { hostname } => {
            tracing::info!(%hostname, "the probe reached this Quark")
        }
        ProbeOutcome::Wrong { message, .. } | ProbeOutcome::Unknown { message, .. } => {
            tracing::info!(domain, "{message}")
        }
    }
    outcome
}

/// Probes every integration whose last probe did not reach this Quark, where a probe can say
/// something: its setup is sound and its connector, if it has one, is up. Returns how many are
/// still not known to lead here.
pub async fn again(state: &AppState) -> anyhow::Result<usize> {
    let Some(ex) = Exposure::of(state) else {
        return Ok(0);
    };
    let mut open = 0;
    for row in state.store.integrations().await? {
        let facts = ex.health.get(&row.id);
        if matches!(facts.probe, Some(ProbeOutcome::Ours { .. })) {
            continue;
        }
        open += 1;
        if facts.setup.is_some()
            || matches!(
                facts.connector,
                ConnectorState::Starting | ConnectorState::Trouble(_)
            )
        {
            continue;
        }
        let outcome = ask(state, &row.config.domain).await;
        // The same answer as last time is said once, not every two minutes.
        if kind(Some(&outcome)) != kind(facts.probe.as_ref()) {
            match &outcome {
                ProbeOutcome::Ours { hostname } => {
                    tracing::info!(integration = %row.id, %hostname, "the probe reached this Quark")
                }
                ProbeOutcome::Wrong { message, .. } | ProbeOutcome::Unknown { message, .. } => {
                    tracing::info!(integration = %row.id, "{message}")
                }
            }
        }
        if matches!(outcome, ProbeOutcome::Ours { .. }) {
            open -= 1;
        }
        // The integration may have been deleted while it was asked.
        if state.store.integration(&row.id).await?.is_some() {
            ex.health.update(&row.id, |f| f.probe = Some(outcome));
            super::health::settle(state, &row.id).await?;
        }
    }
    Ok(open)
}

/// Probes again on its own until the server stops: soon after the server starts or a connector
/// comes up, then at a slow pace for as long as some integration is not known to lead here.
pub async fn run_again(state: AppState) {
    let Some(ex) = Exposure::of(&state) else {
        return;
    };
    let mut stop = state.shutdown_signal();
    // After a restart nothing is known about any integration, so start by asking soon.
    let mut soon = SOON_TRIES;
    loop {
        let wait = if soon > 0 { SOON } else { EVERY };
        tokio::select! {
            _ = AppState::stopping(&mut stop) => return,
            _ = tokio::time::sleep(wait) => soon = soon.saturating_sub(1),
            _ = ex.probe_now.notified() => soon = SOON_TRIES,
        }
        match again(&state).await {
            Ok(0) => soon = 0,
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "cannot probe the integrations again"),
        }
    }
}
