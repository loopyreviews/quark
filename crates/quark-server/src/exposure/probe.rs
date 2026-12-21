//! The probe, as the server runs it: a made-up name under a domain must be answered by this
//! Quark's public gateway with the keyed digest of a fresh nonce. See
//! [`quark_cloudflare::probe`] for how the request is made safely.

use quark_cloudflare::ProbeOutcome;

use super::Exposure;
use crate::state::AppState;

/// Probes `domain` and says what answered.
pub async fn run(state: &AppState, domain: &str) -> ProbeOutcome {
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
    let outcome = quark_cloudflare::probe(&settings, domain, &expected).await;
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
