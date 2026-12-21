//! The reconciler: makes each Cloudflare integration's tunnel routes and DNS records match the
//! hostnames published through it.
//!
//! It runs when the hub announces a change to routes or integrations, and on a slow timer that
//! catches anything changed by hand in Cloudflare. A burst of changes is one pass. Each
//! integration is reconciled under its own lock, so two reconciles (or a reconcile and a check or
//! a delete) of one integration never overlap. A rate limit pushes that integration's next pass
//! back by what Cloudflare asked for; a pass that publishes the same hostnames as the last
//! successful one is skipped until the timer forces one.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use quark_cloudflare::{CloudflareError, Publication};
use quark_model::IntegrationScope;

use super::integrations::{CLOUDFLARE, tokens, tunnel_target, under};
use super::{Exposure, INTEGRATIONS_TOPIC};
use crate::state::AppState;

/// How long a burst of changes may take to settle.
const SETTLE: Duration = Duration::from_millis(500);
/// How often every integration is reconciled in full.
const EVERY: Duration = Duration::from_secs(300);
/// The least a transient failure waits before the next pass.
const BACKOFF: Duration = Duration::from_secs(15);

/// What the last pass of one integration did.
#[derive(Default)]
pub(crate) struct Last {
    published: Option<BTreeSet<String>>,
    not_before: Option<Instant>,
}

/// The hostnames that should reach the gateway through integration `id`: every route published
/// through it and, for a platform integration whose domain covers it, Quark's own address.
async fn hostnames(
    state: &AppState,
    id: &str,
    scope: IntegrationScope,
    domain: &str,
) -> anyhow::Result<BTreeSet<String>> {
    let mut out: BTreeSet<String> = state
        .store
        .routes()
        .await?
        .into_iter()
        .filter(|r| r.public && r.integration_id.as_deref() == Some(id))
        .map(|r| r.hostname)
        .collect();
    if scope == IntegrationScope::Platform {
        for url in state.config.addresses() {
            if let Some(host) = url.host_str().map(str::to_ascii_lowercase)
                && under(&host, domain)
            {
                out.insert(host);
            }
        }
    }
    Ok(out)
}

/// Reconciles integration `id` now, unless nothing it publishes changed since the last
/// successful pass and `force` is false, or Cloudflare asked to wait. Records what it found in
/// the integration's health and settles its status. Returns whether anything was changed in
/// Cloudflare.
pub async fn reconcile(state: &AppState, id: &str, force: bool) -> anyhow::Result<bool> {
    let Some(ex) = Exposure::of(state) else {
        return Ok(false);
    };
    let lock = ex.lock_of(id);
    let _guard = lock.lock().await;
    let Some(row) = state.store.integration(id).await? else {
        return Ok(false);
    };
    if row.kind != CLOUDFLARE {
        return Ok(false);
    }
    let (Some(account), Some(zone), Some(tunnel)) = (
        row.config.account_id.clone(),
        row.config.zone.clone(),
        row.config.tunnel_id.clone(),
    ) else {
        return Ok(false);
    };
    if ex.health.get(id).setup.is_some() && !force {
        // The token or the tunnel is known to be wrong; `check` is what tries again.
        return Ok(false);
    }
    let published = hostnames(state, id, row.scope, &row.config.domain).await?;
    {
        let last = ex.reconciled.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = last.get(id) {
            if l.not_before.is_some_and(|t| Instant::now() < t) {
                return Ok(false);
            }
            if !force && l.published.as_ref() == Some(&published) {
                return Ok(false);
            }
        }
    }
    let api_token = tokens(state, &row)?.api_token.unwrap_or_default();
    let client = super::integrations::client(state, &api_token)?;
    let target = tunnel_target(state);
    let result = quark_cloudflare::reconcile(
        &client,
        &Publication {
            account_id: &account,
            zone: &zone,
            domain: &row.config.domain,
            tunnel_id: &tunnel,
            target: &target,
            hostnames: &published,
        },
    )
    .await;

    let mut changed = false;
    let mut wait = None;
    match result {
        Ok(report) => {
            changed = !report.changes.is_empty();
            for c in &report.changes {
                tracing::info!(integration = %id, "{c}");
            }
            let warnings: Vec<String> = report.warnings.iter().map(|w| w.message.clone()).collect();
            // A name that cannot be published (someone else's record is in the way, or it is
            // outside the zone) is that name's trouble. Counting it against the integration
            // would let whoever asked for one such name take every other name down with it.
            let (names, broken): (Vec<_>, Vec<_>) = report.failures.iter().partition(|f| {
                matches!(
                    f.error,
                    quark_cloudflare::FailureKind::Occupied { .. }
                        | quark_cloudflare::FailureKind::OutsideZone { .. }
                )
            });
            let names: std::collections::BTreeMap<String, String> = names
                .into_iter()
                .filter_map(|f| f.hostname.clone().map(|h| (h, f.to_string())))
                .collect();
            let transient = broken.iter().all(|f| match &f.error {
                quark_cloudflare::FailureKind::Api(e) => e.is_transient(),
                _ => false,
            });
            ex.health.update(id, |f| f.names = names);
            if broken.is_empty() {
                ex.health.update(id, |f| {
                    f.reconcile = None;
                    f.warnings = warnings;
                });
                ex.reconciled
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(
                        id.to_string(),
                        Last {
                            published: Some(published),
                            not_before: None,
                        },
                    );
            } else if transient {
                // Cloudflare is busy or briefly unwell: not the integration's fault, so its
                // status stays, and the pass is tried again after the wait.
                wait = Some(report.retry_after().unwrap_or(BACKOFF).max(BACKOFF));
                ex.health.update(id, |f| f.warnings = warnings);
            } else {
                let failures: Vec<String> = broken.iter().map(ToString::to_string).collect();
                ex.health.update(id, |f| {
                    f.reconcile = Some(format!(
                        "{} Quark tries again on its own; run check to try now.",
                        failures.join(" ")
                    ));
                    f.warnings = warnings;
                });
            }
        }
        Err(e) if e.is_transient() => {
            tracing::info!(integration = %id, error = %e, "Cloudflare asked to wait; trying again later");
            wait = Some(e.retry_after().unwrap_or(BACKOFF).max(BACKOFF));
        }
        Err(e) => {
            let message = match &e {
                CloudflareError::Unauthorized { .. } | CloudflareError::Forbidden { .. } => {
                    format!("{e} Then run check on the integration.")
                }
                _ => format!("{e} Quark tries again on its own; run check to try now."),
            };
            ex.health.update(id, |f| f.reconcile = Some(message));
        }
    }
    if let Some(w) = wait {
        let mut last = ex.reconciled.lock().unwrap_or_else(|e| e.into_inner());
        let entry = last.entry(id.to_string()).or_default();
        entry.not_before = Some(Instant::now() + w);
        entry.published = None;
    }
    drop(_guard);
    // A change in Cloudflare is proven by asking the domain afterwards.
    if changed {
        let outcome = super::probe::run(state, &row.config.domain).await;
        ex.health.update(id, |f| f.probe = Some(outcome));
    }
    super::health::settle(state, id).await?;
    Ok(changed)
}

/// Reconciles every Cloudflare integration.
pub async fn reconcile_all(state: &AppState, force: bool) {
    let rows = match state.store.integrations().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "cannot list integrations to reconcile");
            return;
        }
    };
    for r in rows.into_iter().filter(|r| r.kind == CLOUDFLARE) {
        if let Err(e) = reconcile(state, &r.id, force).await {
            tracing::warn!(integration = %r.id, error = %e, "cannot reconcile an integration");
        }
    }
}

/// Forgets what was last published through `id`, so its next pass runs in full.
pub fn forget(ex: &Exposure, id: &str) {
    ex.reconciled
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
}

/// Reconciles on changes and on the timer until the server stops.
pub async fn run(state: AppState) {
    let Some(ex) = Exposure::of(&state) else {
        return;
    };
    let mut changes = state.hub.subscribe();
    let mut stop = state.shutdown_signal();
    let mut tick = tokio::time::interval(EVERY);
    let mut retry = tokio::time::interval(BACKOFF);
    tick.tick().await;
    retry.tick().await;
    loop {
        let force = tokio::select! {
            _ = AppState::stopping(&mut stop) => return,
            _ = tick.tick() => true,
            _ = retry.tick() => false,
            _ = ex.reconcile_now.notified() => false,
            got = changes.recv() => {
                match got {
                    Ok(c) if c.topic != crate::seams::ROUTES_TOPIC && c.topic != INTEGRATIONS_TOPIC => continue,
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
                tokio::time::sleep(SETTLE).await;
                while changes.try_recv().is_ok() {}
                false
            }
        };
        reconcile_all(&state, force).await;
        // The pass announces integration changes itself; drop those so they do not start
        // another pass.
        while changes.try_recv().is_ok() {}
    }
}
