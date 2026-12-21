//! Integrations: the domains services can be published under, and the routes that manage them.
//!
//! Two kinds:
//!
//! - `cloudflare`: Quark holds an API token for a zone. Setting one up checks the token, finds
//!   the zone, makes the tunnel `quark-<name>` (or adopts one of that name that exists already,
//!   so setting up again after a failure never leaves a second tunnel behind), runs its
//!   connector and publishes. The reconciler in [`super::cloudflare`] keeps the tunnel's routes
//!   and DNS records matching what is published.
//! - `domain`: the route to the public gateway was made outside Quark. Quark never calls
//!   Cloudflare for one; given the tunnel's token it runs the tunnel's connector.
//!
//! Tokens are sealed with the master key, stored in `secret_enc` and never returned, logged or
//! put in an error. `check` ends, for both kinds, with a probe of a made-up name under the domain
//! that only this Quark's public gateway can answer ([`super::probe`]).

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use quark_cloudflare::{ApiToken, Client, CloudflareError, check_access};
use quark_model::{
    ApiError, AuditOutcome, CloudflareSetup, DomainSetup, IdKind, Integration, IntegrationScope,
    IntegrationStatus, Violation, ids,
};
use quark_store::{IntegrationConfig, IntegrationRow, StoreError, UserRow};
use serde::{Deserialize, Serialize};

use super::health::ConnectorState;
use super::{Exposure, INTEGRATIONS_TOPIC, announce};
use crate::auth::{Auth, Reader, Writer};
use crate::error::{ApiResult, AppError, Body, Path, Query};
use crate::seams::{AvailableDomain, Integrations};
use crate::state::AppState;

/// The kind of an integration whose tunnel, routes and records Quark keeps.
pub const CLOUDFLARE: &str = "cloudflare";
/// The kind of an integration whose route was made outside Quark.
pub const DOMAIN: &str = "domain";

const SEAL_PURPOSE: &str = "integration secrets";
/// How many integrations of their own one account may have. Each can run a connector pod, so
/// the number is small; the platform's are an admin's to add and are not counted.
pub const MAX_OWN_INTEGRATIONS: usize = 3;

/// The tokens of one integration, sealed together.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Tokens {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_token: Option<String>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("api_token", &self.api_token.as_ref().map(|_| "<redacted>"))
            .field(
                "tunnel_token",
                &self.tunnel_token.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

pub(crate) fn seal(state: &AppState, tokens: &Tokens) -> anyhow::Result<Vec<u8>> {
    Ok(state.keys.seal(SEAL_PURPOSE, &serde_json::to_vec(tokens)?))
}

/// The tokens of `row`. Empty when it has none.
pub(crate) fn tokens(state: &AppState, row: &IntegrationRow) -> anyhow::Result<Tokens> {
    if row.sealed.is_empty() {
        return Ok(Tokens::default());
    }
    let plain = state.keys.open(SEAL_PURPOSE, &row.sealed).map_err(|e| {
        anyhow::anyhow!(
            "the tokens of integration {} cannot be opened: {e}. Was the master key changed?",
            row.id
        )
    })?;
    Ok(serde_json::from_slice(&plain)?)
}

/// Whether `host` is `domain` or a name under it.
pub fn under(host: &str, domain: &str) -> bool {
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

/// A Cloudflare client for an API token, pointed where the server's settings say.
pub(crate) fn client(state: &AppState, api_token: &str) -> Result<Client, CloudflareError> {
    let outside = Exposure::of(state).map(|e| e.outside()).unwrap_or_default();
    Ok(Client::new(ApiToken::new(api_token))?
        .with_base_url(&outside.cloudflare_api)?
        .with_retry(outside.cloudflare_retry))
}

/// Where the tunnel sends traffic: the public gateway as the connector reaches it.
pub(crate) fn tunnel_target(state: &AppState) -> String {
    state
        .config
        .gateway
        .tunnel_target
        .as_str()
        .trim_end_matches('/')
        .to_string()
}

// ---------------------------------------------------------------------------------------------
// Seam (f): where a user may publish
// ---------------------------------------------------------------------------------------------

/// The ready integrations a user may publish through: their own first, then the platform's.
pub struct Domains;

#[async_trait::async_trait]
impl Integrations for Domains {
    async fn domains_for(
        &self,
        state: &AppState,
        user: &UserRow,
    ) -> anyhow::Result<Vec<AvailableDomain>> {
        let rows = state.store.integrations().await?;
        let ready = |r: &&IntegrationRow| r.status == IntegrationStatus::Ready;
        let own = rows.iter().filter(ready).filter(|r| {
            r.scope == IntegrationScope::User && r.user_id.as_deref() == Some(&user.id)
        });
        let platform = rows
            .iter()
            .filter(ready)
            .filter(|r| r.scope == IntegrationScope::Platform);
        Ok(own
            .chain(platform)
            .map(|r| AvailableDomain {
                integration_id: r.id.clone(),
                domain: r.config.domain.clone(),
                platform: r.scope == IntegrationScope::Platform,
            })
            .collect())
    }
}

// ---------------------------------------------------------------------------------------------
// Views and access
// ---------------------------------------------------------------------------------------------

async fn view(
    state: &AppState,
    row: &IntegrationRow,
    counts: &HashMap<String, u32>,
) -> Result<Integration, AppError> {
    let owner = match &row.user_id {
        Some(id) => state.store.user_by_id(id).await?.map(|u| u.username),
        None => None,
    };
    let cf = row.kind == CLOUDFLARE;
    Ok(Integration {
        id: row.id.clone(),
        kind: row.kind.clone(),
        scope: row.scope,
        owner,
        name: row.name.clone(),
        account_id: cf.then(|| row.config.account_id.clone()).flatten(),
        zone: cf.then(|| row.config.zone.clone()).flatten(),
        domain: row.config.domain.clone(),
        tunnel_id: row.config.tunnel_id.clone(),
        connector: row.config.connector,
        status: row.status,
        message: row.message.clone(),
        hostnames: counts.get(&row.id).copied().unwrap_or(0),
        created_at: row.created_at,
    })
}

async fn counts(state: &AppState) -> Result<HashMap<String, u32>, AppError> {
    Ok(state
        .store
        .integration_hostnames()
        .await?
        .into_iter()
        .collect())
}

async fn view_of(state: &AppState, id: &str) -> Result<Integration, AppError> {
    let row = state
        .store
        .integration(id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("integration {id}")))?;
    view(state, &row, &counts(state).await?).await
}

fn visible(auth: &Auth, row: &IntegrationRow) -> bool {
    row.scope == IntegrationScope::Platform
        || auth.is_admin()
        || row.user_id.as_deref() == Some(&auth.user.id)
}

fn may_change(auth: &Auth, row: &IntegrationRow) -> bool {
    auth.is_admin()
        || (row.scope == IntegrationScope::User && row.user_id.as_deref() == Some(&auth.user.id))
}

/// The integration `id` for a caller who wants to read it or, with `change`, change it.
async fn load(
    state: &AppState,
    auth: &Auth,
    id: &str,
    change: bool,
) -> Result<IntegrationRow, AppError> {
    let row = state
        .store
        .integration(id)
        .await?
        .filter(|r| visible(auth, r))
        .ok_or_else(|| ApiError::not_found(format!("integration {id}")))?;
    if change && !may_change(auth, &row) {
        return Err(ApiError::forbidden(
            "Only an admin can change an integration of the whole platform.",
        )
        .into());
    }
    Ok(row)
}

fn may_create(state: &AppState, auth: &Auth, scope: IntegrationScope) -> Result<(), AppError> {
    match scope {
        IntegrationScope::Platform if !auth.user.is_admin() => Err(ApiError::forbidden(
            "Only an admin can set up an integration for the whole platform.",
        )
        .hint("Leave out ?scope=platform to set one up for your own services.")
        .into()),
        // An admin whose token was made without the admin scope: say which, as the core does.
        IntegrationScope::Platform if !auth.is_admin() => Err(ApiError::forbidden(
            "This token does not have the admin scope, which a platform integration needs.",
        )
        .hint("Create a token with the admin scope, or use the dashboard.")
        .into()),
        IntegrationScope::User if !state.policy_of(&auth.user).own_integrations => {
            Err(ApiError::policy(vec![Violation::new(
                "",
                "policy_own_integrations",
                "Your account may not set up integrations of its own.",
            )])
            .hint("Ask an admin to allow own integrations for you, or to set one up for the platform.")
            .into())
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------------------------

/// A domain name as Quark stores it: lowercase, without a trailing dot, at least two labels of
/// letters, digits and hyphens.
fn domain_name(field: &str, raw: &str) -> Result<String, Violation> {
    let d = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    let bad = |why: &str| {
        Violation::new(
            field,
            "invalid_domain",
            format!("{raw} is not a domain name: {why}. Write it like apps.example.com."),
        )
    };
    if d.len() > 253 {
        return Err(bad("it is longer than 253 characters"));
    }
    let labels: Vec<&str> = d.split('.').collect();
    if labels.len() < 2 {
        return Err(bad("it needs at least two labels"));
    }
    for l in &labels {
        let ok = !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !ok {
            return Err(bad(
                "each label must be 1 to 63 letters, digits or hyphens, not starting or ending with a hyphen",
            ));
        }
    }
    Ok(d)
}

/// A violation if `domain` equals, contains or falls under the domain of another integration.
async fn overlap(
    state: &AppState,
    field: &str,
    domain: &str,
) -> Result<Option<Violation>, AppError> {
    for other in state.store.integrations().await? {
        let o = &other.config.domain;
        let clash = if domain == o {
            Some(format!(
                "{domain} is already the domain of the integration {}.",
                other.name
            ))
        } else if under(domain, o) {
            Some(format!(
                "{domain} falls under {o}, the domain of the integration {}.",
                other.name
            ))
        } else if under(o, domain) {
            Some(format!(
                "{domain} contains {o}, the domain of the integration {}.",
                other.name
            ))
        } else {
            None
        };
        if let Some(m) = clash {
            return Ok(Some(Violation::new(
                field,
                "domain_overlaps",
                format!(
                    "{m} Two integrations cannot share names, so choose a domain that does not overlap it."
                ),
            )));
        }
    }
    Ok(None)
}

/// A violation if a user's own integration for `domain` would carry one of Quark's own
/// addresses. Those belong to the platform's integration: a tunnel its owner controls must
/// never stand in front of the dashboard or the registry.
fn reserved(
    state: &AppState,
    scope: IntegrationScope,
    field: &str,
    domain: &str,
) -> Option<Violation> {
    if scope != IntegrationScope::User {
        return None;
    }
    let own = crate::work::exposure::own_hostnames(state)
        .into_iter()
        .find(|h| under(h, domain))?;
    Some(Violation::new(
        field,
        "domain_reserved",
        format!(
            "{domain} would carry {own}, an address of Quark itself. Only an integration of the whole platform may; choose a domain that does not contain it."
        ),
    ))
}

/// Refuses another integration of their own for an account that has as many as it may.
async fn room_for(state: &AppState, auth: &Auth, scope: IntegrationScope) -> Result<(), AppError> {
    if scope != IntegrationScope::User {
        return Ok(());
    }
    let have = state
        .store
        .integrations()
        .await?
        .iter()
        .filter(|r| {
            r.scope == IntegrationScope::User && r.user_id.as_deref() == Some(&auth.user.id)
        })
        .count();
    if have >= MAX_OWN_INTEGRATIONS {
        return Err(ApiError::quota(format!(
            "You have {have} integrations of your own, the most an account may have."
        ))
        .hint("Delete one you no longer use, then set this one up.")
        .into());
    }
    Ok(())
}

fn name_violation(name: &str) -> Option<Violation> {
    ids::validate_name("integration name", name)
        .err()
        .map(|e| Violation::new("name", "invalid_name", e.to_string()))
}

fn cloudflare_unavailable(e: &CloudflareError) -> AppError {
    let mut err = ApiError::unavailable(e.to_string());
    if e.is_transient() {
        err = err.hint("Nothing was changed. Try again in a minute.");
    }
    let err: AppError = err.into();
    match e.retry_after() {
        Some(d) => err.retry_after(d.as_secs().max(1)),
        None => err,
    }
}

// ---------------------------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------------------------

/// The routes under `/api/v1`.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/integrations", get(list))
        .route("/integrations/cloudflare", post(create_cloudflare))
        .route("/integrations/domain", post(create_domain))
        .route("/integrations/{id}", get(get_one).delete(remove))
        .route("/integrations/{id}/check", post(check_route))
}

#[derive(Debug, Default, Deserialize)]
struct ScopeQuery {
    #[serde(default)]
    scope: Option<IntegrationScope>,
}

async fn list(
    State(state): State<AppState>,
    Reader(auth): Reader,
) -> ApiResult<Json<Vec<Integration>>> {
    let counts = counts(&state).await?;
    let mut out = Vec::new();
    for r in state.store.integrations().await? {
        // The platform's and the caller's own; an admin sees everyone's.
        if visible(&auth, &r) {
            out.push(view(&state, &r, &counts).await?);
        }
    }
    Ok(Json(out))
}

async fn get_one(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(id): Path<String>,
) -> ApiResult<Json<Integration>> {
    let row = load(&state, &auth, &id, false).await?;
    Ok(Json(view(&state, &row, &counts(&state).await?).await?))
}

fn new_row(
    auth: &Auth,
    scope: IntegrationScope,
    kind: &str,
    name: &str,
    config: IntegrationConfig,
    sealed: Vec<u8>,
    now: chrono::DateTime<chrono::Utc>,
) -> IntegrationRow {
    IntegrationRow {
        id: ids::new_id(IdKind::Integration),
        kind: kind.into(),
        scope,
        user_id: (scope == IntegrationScope::User).then(|| auth.user.id.clone()),
        name: name.into(),
        config,
        sealed,
        status: IntegrationStatus::Pending,
        message: Some("Setting up.".into()),
        created_at: now,
        updated_at: now,
    }
}

/// Stores a new integration. Its domain and its owner's count are checked once more here, one
/// request at a time, so two requests sent together cannot both pass the checks made earlier.
async fn insert(state: &AppState, auth: &Auth, row: &IntegrationRow) -> Result<(), AppError> {
    let ex = Exposure::of(state);
    let _one_at_a_time = match &ex {
        Some(ex) => Some(ex.creating.lock().await),
        None => None,
    };
    if let Some(v) = overlap(state, "domain", &row.config.domain).await? {
        return Err(ApiError::validation(vec![v]).into());
    }
    room_for(state, auth, row.scope).await?;
    match state.store.insert_integration(row).await {
        Ok(()) => Ok(()),
        // The only unique index is the owner and the name.
        Err(StoreError::Conflict { .. }) => Err(ApiError::validation(vec![Violation::new(
            "name",
            "name_taken",
            format!(
                "There is already an integration named {} here. Choose another name.",
                row.name
            ),
        )])
        .into()),
        Err(e) => Err(e.into()),
    }
}

async fn create_cloudflare(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Query(q): Query<ScopeQuery>,
    Body(setup): Body<CloudflareSetup>,
) -> ApiResult<(StatusCode, Json<Integration>)> {
    let scope = q.scope.unwrap_or(IntegrationScope::User);
    may_create(&state, &auth, scope)?;
    room_for(&state, &auth, scope).await?;

    let mut problems = Vec::new();
    problems.extend(name_violation(&setup.name));
    let account = setup.account_id.trim().to_ascii_lowercase();
    if account.len() != 32 || !account.bytes().all(|b| b.is_ascii_hexdigit()) {
        problems.push(Violation::new(
            "account_id",
            "invalid_account",
            "The account id is 32 hexadecimal characters. It is on the right of the account's overview page in Cloudflare.",
        ));
    }
    let zone = domain_name("zone", &setup.zone);
    let domain = domain_name(
        "domain",
        setup.domain.as_deref().unwrap_or(setup.zone.as_str()),
    );
    if setup.api_token.trim().is_empty() {
        problems.push(Violation::new(
            "api_token",
            "required",
            "An API token is needed. Create one in Cloudflare under My Profile, API Tokens.",
        ));
    }
    let (zone, domain) = match (zone, domain) {
        (Ok(z), Ok(d)) => (z, d),
        (z, d) => {
            problems.extend(z.err());
            problems.extend(d.err());
            return Err(ApiError::validation(problems).into());
        }
    };
    if !under(&domain, &zone) {
        problems.push(Violation::new(
            "domain",
            "outside_zone",
            format!("The domain {domain} is not in the zone {zone}. Use the zone itself or a subdomain of it."),
        ));
    }
    problems.extend(reserved(&state, scope, "domain", &domain));
    problems.extend(overlap(&state, "domain", &domain).await?);
    if !problems.is_empty() {
        return Err(ApiError::validation(problems).into());
    }

    // 1. What the token may do.
    let client = client(&state, setup.api_token.trim()).map_err(|e| cloudflare_unavailable(&e))?;
    let access = check_access(&client, &account, &zone, None)
        .await
        .map_err(|e| cloudflare_unavailable(&e))?;
    if !access.ok() {
        let violations = access
            .problems
            .iter()
            .map(|p| match p.permission {
                Some(perm) if p.field == "api_token" => Violation::new(
                    "api_token",
                    "missing_permission",
                    format!(
                        "{} In the Cloudflare dashboard open My Profile, then API Tokens, edit this token and add {} under Permissions.",
                        p.message,
                        perm.dashboard_name()
                    ),
                ),
                _ => Violation::new(p.field, "cloudflare_refused", p.message.clone()),
            })
            .collect();
        return Err(ApiError::validation(violations).into());
    }
    // 2. The zone.
    let Some(found_zone) = access.zone else {
        return Err(ApiError::validation(vec![Violation::new(
            "zone",
            "zone_not_found",
            format!("Quark could not find the zone {zone} in the account."),
        )])
        .into());
    };

    let now = state.now();
    let config = IntegrationConfig {
        account_id: Some(account.clone()),
        zone: Some(zone.clone()),
        zone_id: Some(found_zone.id.clone()),
        domain: domain.clone(),
        tunnel_id: None,
        connector: true,
        made_tunnel: false,
    };
    let sealed = seal(
        &state,
        &Tokens {
            api_token: Some(setup.api_token.trim().to_string()),
            tunnel_token: None,
        },
    )
    .map_err(AppError::internal)?;
    let mut row = new_row(&auth, scope, CLOUDFLARE, &setup.name, config, sealed, now);
    insert(&state, &auth, &row).await?;

    // 3. The tunnel. Nothing exists outside Quark yet if this fails, so the row goes too.
    let tunnel_name = format!("quark-{}", setup.name);
    let (tunnel, made) = match client.ensure_tunnel(&account, &tunnel_name).await {
        Ok(t) => t,
        Err(e) => {
            let _ = state.store.delete_integration(&row.id).await;
            return Err(cloudflare_unavailable(&e));
        }
    };
    row.config.tunnel_id = Some(tunnel.id.clone());
    row.config.made_tunnel = made;
    state.store.update_integration(&row).await?;

    // 4. From here on the tunnel exists, so a failure leaves the integration in `error` with a
    //    message, for `check` to finish.
    let ex = Exposure::of(&state);
    match client.tunnel_token(&account, &tunnel.id).await {
        Ok(token) => {
            row.sealed = seal(
                &state,
                &Tokens {
                    api_token: Some(setup.api_token.trim().to_string()),
                    tunnel_token: Some(token.expose().to_string()),
                },
            )
            .map_err(AppError::internal)?;
            state.store.update_integration(&row).await?;
            if let Some(ex) = &ex {
                ex.health.update(&row.id, |f| {
                    f.setup = None;
                    f.connector = ConnectorState::Starting;
                });
            }
            if let Err(e) = super::connector::sync(&state).await {
                tracing::warn!(error = %e, "cannot start a tunnel connector yet");
            }
            if let Err(e) = super::cloudflare::reconcile(&state, &row.id, true).await {
                tracing::warn!(error = %e, integration = %row.id, "the first reconcile failed");
            }
        }
        Err(e) => {
            if let Some(ex) = &ex {
                ex.health.update(&row.id, |f| {
                    f.setup = Some(format!(
                        "The tunnel {tunnel_name} exists, but its connector token could not be read: {e} Run check on the integration to try again."
                    ));
                });
            }
        }
    }
    super::health::settle(&state, &row.id)
        .await
        .map_err(AppError::internal)?;
    let what = if made { "made" } else { "adopted" };
    state
        .audit(
            &auth.actor(),
            "integration.create",
            Some(&row.id),
            AuditOutcome::Ok,
            format!(
                "Connected the Cloudflare zone {zone} as {} for {domain}, and {what} the tunnel {tunnel_name}.",
                row.name
            ),
        )
        .await;
    announce(&state, INTEGRATIONS_TOPIC, None);
    Ok((StatusCode::CREATED, Json(view_of(&state, &row.id).await?)))
}

async fn create_domain(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Query(q): Query<ScopeQuery>,
    Body(setup): Body<DomainSetup>,
) -> ApiResult<(StatusCode, Json<Integration>)> {
    let scope = q.scope.unwrap_or(IntegrationScope::User);
    may_create(&state, &auth, scope)?;
    room_for(&state, &auth, scope).await?;
    let mut problems = Vec::new();
    problems.extend(name_violation(&setup.name));
    let token = setup
        .tunnel_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    if setup.tunnel_token.is_some() && token.is_none() {
        problems.push(Violation::new(
            "tunnel_token",
            "required",
            "The tunnel token is empty. Leave it out if Quark should not run the tunnel's connector.",
        ));
    }
    let domain = match domain_name("domain", &setup.domain) {
        Ok(d) => {
            problems.extend(reserved(&state, scope, "domain", &d));
            problems.extend(overlap(&state, "domain", &d).await?);
            d
        }
        Err(v) => {
            problems.push(v);
            String::new()
        }
    };
    if !problems.is_empty() {
        return Err(ApiError::validation(problems).into());
    }
    let config = IntegrationConfig {
        domain: domain.clone(),
        connector: token.is_some(),
        ..IntegrationConfig::default()
    };
    let sealed = seal(
        &state,
        &Tokens {
            api_token: None,
            tunnel_token: token.map(str::to_string),
        },
    )
    .map_err(AppError::internal)?;
    let row = new_row(
        &auth,
        scope,
        DOMAIN,
        &setup.name,
        config,
        sealed,
        state.now(),
    );
    insert(&state, &auth, &row).await?;
    if token.is_some() {
        if let Some(ex) = Exposure::of(&state) {
            ex.health
                .update(&row.id, |f| f.connector = ConnectorState::Starting);
        }
        if let Err(e) = super::connector::sync(&state).await {
            tracing::warn!(error = %e, "cannot start a tunnel connector yet");
        }
    }
    check(&state, &row.id).await?;
    state
        .audit(
            &auth.actor(),
            "integration.create",
            Some(&row.id),
            AuditOutcome::Ok,
            format!(
                "Declared the domain {domain} as {}{}.",
                row.name,
                if token.is_some() {
                    ", with Quark running its tunnel's connector"
                } else {
                    ""
                }
            ),
        )
        .await;
    Ok((StatusCode::CREATED, Json(view_of(&state, &row.id).await?)))
}

async fn check_route(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<Json<Integration>> {
    let row = load(&state, &auth, &id, true).await?;
    check(&state, &row.id).await?;
    let v = view_of(&state, &row.id).await?;
    state
        .audit(
            &auth.actor(),
            "integration.check",
            Some(&row.id),
            AuditOutcome::Ok,
            format!(
                "Checked the integration {}: {}.",
                row.name,
                match v.status {
                    IntegrationStatus::Ready => "ready",
                    IntegrationStatus::Pending => "pending",
                    IntegrationStatus::Error => "error",
                }
            ),
        )
        .await;
    Ok(Json(v))
}

/// Tests integration `id` again and records what was found: for `cloudflare` the token, the
/// zone and the tunnel (making a missing tunnel or reading a missing connector token again),
/// its live connections and a full reconcile; for both kinds the connector and a probe.
pub async fn check(state: &AppState, id: &str) -> Result<(), AppError> {
    let Some(ex) = Exposure::of(state) else {
        return Ok(());
    };
    let Some(mut row) = state.store.integration(id).await? else {
        return Err(ApiError::not_found(format!("integration {id}")).into());
    };
    if row.kind == CLOUDFLARE {
        let lock = ex.lock_of(id);
        let guard = lock.lock().await;
        let setup = check_cloudflare(state, &mut row).await?;
        ex.health.update(id, |f| f.setup = setup);
        drop(guard);
        if let Err(e) = super::connector::sync(state).await {
            tracing::warn!(error = %e, "cannot sync tunnel connectors");
        }
        if ex.health.get(id).setup.is_none() {
            // The reconcile ends with a probe when it changed something; a check always probes.
            super::cloudflare::reconcile(state, id, true)
                .await
                .map_err(AppError::internal)?;
        }
    }
    if ex.health.get(id).setup.is_none() {
        let outcome = super::probe::run(state, &row.config.domain).await;
        ex.health.update(id, |f| f.probe = Some(outcome));
    }
    super::health::settle(state, id)
        .await
        .map_err(AppError::internal)?;
    Ok(())
}

/// The Cloudflare half of a check. Returns the setup problem, if there is one.
async fn check_cloudflare(
    state: &AppState,
    row: &mut IntegrationRow,
) -> Result<Option<String>, AppError> {
    let mut tokens = tokens(state, row).map_err(AppError::internal)?;
    let Some(api_token) = tokens.api_token.clone() else {
        return Ok(Some(
            "The integration has no API token. Delete it and set it up again.".into(),
        ));
    };
    let (Some(account), Some(zone)) = (row.config.account_id.clone(), row.config.zone.clone())
    else {
        return Ok(Some(
            "The integration is missing its account or zone. Delete it and set it up again.".into(),
        ));
    };
    let client = match client(state, &api_token) {
        Ok(c) => c,
        Err(e) => return Ok(Some(e.to_string())),
    };
    let access = match check_access(&client, &account, &zone, row.config.tunnel_id.as_deref()).await
    {
        Ok(a) => a,
        // Cloudflare did not answer: nothing is known, so keep what was known.
        Err(e) if e.is_transient() => return Err(cloudflare_unavailable(&e)),
        Err(e) => return Ok(Some(e.to_string())),
    };
    let tunnel_gone = access.tunnel.is_none()
        && access
            .problems
            .iter()
            .all(|p| p.field == "tunnel" && p.permission.is_none());
    if !access.ok() && !tunnel_gone {
        return Ok(Some(format!(
            "{} Fix the token in Cloudflare, then run check again.",
            access.summary()
        )));
    }
    let mut changed = false;
    if let Some(z) = &access.zone
        && row.config.zone_id.as_deref() != Some(z.id.as_str())
    {
        row.config.zone_id = Some(z.id.clone());
        changed = true;
    }
    // A tunnel that is gone, or was never made because setup stopped half-way, is made again.
    if row.config.tunnel_id.is_none() || tunnel_gone {
        match client
            .ensure_tunnel(&account, &format!("quark-{}", row.name))
            .await
        {
            Ok((t, made)) => {
                row.config.tunnel_id = Some(t.id);
                row.config.made_tunnel = made;
                tokens.tunnel_token = None;
                changed = true;
            }
            Err(e) if e.is_transient() => return Err(cloudflare_unavailable(&e)),
            Err(e) => return Ok(Some(e.to_string())),
        }
    }
    let Some(tunnel_id) = row.config.tunnel_id.clone() else {
        return Ok(Some("The integration has no tunnel.".into()));
    };
    // The connector token is read again every time, so a token rotated in Cloudflare reaches
    // the connector.
    match client.tunnel_token(&account, &tunnel_id).await {
        Ok(t) => {
            if tokens.tunnel_token.as_deref() != Some(t.expose()) {
                tokens.tunnel_token = Some(t.expose().to_string());
                row.sealed = seal(state, &tokens).map_err(AppError::internal)?;
                changed = true;
            }
        }
        Err(e) if e.is_transient() => return Err(cloudflare_unavailable(&e)),
        Err(e) => {
            return Ok(Some(format!(
                "The connector token of the tunnel could not be read: {e} Run check again once that is fixed."
            )));
        }
    }
    if changed {
        row.updated_at = state.now();
        state.store.update_integration(row).await?;
    }
    if let Some(ex) = Exposure::of(state) {
        match client.tunnel_connections(&account, &tunnel_id).await {
            Ok(conns) => {
                let live: usize = conns.iter().map(|c| c.conns.len()).sum();
                ex.health.update(&row.id, |f| f.connections = Some(live));
            }
            Err(e) => tracing::info!(error = %e, "cannot read a tunnel's connections"),
        }
    }
    Ok(None)
}

async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let row = load(&state, &auth, &id, true).await?;
    let published = counts(&state).await?.get(&row.id).copied().unwrap_or(0);
    if published > 0 {
        return Err(in_use(&row.name, published));
    }
    let ex = Exposure::of(&state);
    let lock = ex.as_ref().map(|e| e.lock_of(&row.id));
    let _guard = match &lock {
        Some(l) => Some(l.lock().await),
        None => None,
    };
    super::connector::remove(&state, &row)
        .await
        .map_err(AppError::internal)?;
    let mut summary = format!(
        "Removed the integration {} for {}",
        row.name, row.config.domain
    );
    if row.kind == CLOUDFLARE
        && let (Some(account), Some(zone), Some(tunnel)) = (
            row.config.account_id.as_deref(),
            row.config.zone.as_deref(),
            row.config.tunnel_id.as_deref(),
        )
    {
        let tokens = tokens(&state, &row).map_err(AppError::internal)?;
        let api_token = tokens.api_token.unwrap_or_default();
        let client = client(&state, &api_token).map_err(|e| cloudflare_unavailable(&e))?;
        // The connector is gone; drop what Cloudflare still holds of its connections.
        match client.clean_tunnel_connections(account, tunnel).await {
            Ok(()) | Err(CloudflareError::NotFound { .. }) => {}
            Err(e) => return Err(cloudflare_unavailable(&e)),
        }
        let report = if row.config.made_tunnel {
            quark_cloudflare::teardown(&client, account, zone, tunnel).await
        } else {
            quark_cloudflare::release(&client, account, zone, tunnel, &tunnel_target(&state)).await
        };
        let report = match report {
            Ok(r) => r,
            Err(CloudflareError::NotFound { .. }) => Default::default(),
            Err(e) => return Err(cloudflare_unavailable(&e)),
        };
        if !report.failures.is_empty() {
            let failures: Vec<String> = report.failures.iter().map(ToString::to_string).collect();
            return Err(ApiError::unavailable(format!(
                "Not everything Quark published through the tunnel could be removed: {} The integration is kept; delete it again to finish.",
                failures.join(" ")
            ))
            .into());
        }
        summary.push_str(if row.config.made_tunnel {
            ", with its tunnel and DNS records"
        } else {
            ", with Quark's DNS records and routes on the adopted tunnel, which is kept"
        });
    }
    match state.store.delete_integration(&row.id).await {
        Ok(_) => {}
        // A service was published through it in the meantime.
        Err(StoreError::Reference { .. }) => return Err(in_use(&row.name, 1)),
        Err(e) => return Err(e.into()),
    }
    if let Some(ex) = &ex {
        ex.health.forget(&row.id);
        ex.forget_lock(&row.id);
    }
    state
        .audit(
            &auth.actor(),
            "integration.delete",
            Some(&row.id),
            AuditOutcome::Ok,
            format!("{summary}."),
        )
        .await;
    announce(&state, INTEGRATIONS_TOPIC, None);
    if let Err(e) = super::table::refresh(&state).await {
        tracing::warn!(error = %e, "cannot rebuild the gateway's routes");
    }
    Ok(StatusCode::NO_CONTENT)
}

fn in_use(name: &str, n: u32) -> AppError {
    let what = if n == 1 {
        "1 hostname is".to_string()
    } else {
        format!("{n} hostnames are")
    };
    ApiError::conflict(format!(
        "The integration {name} is in use: {what} published through it."
    ))
    .hint("Make those services and controls private, or delete them, then delete the integration.")
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_are_normalised_and_checked() {
        assert_eq!(
            domain_name("d", "Apps.Example.com.").unwrap(),
            "apps.example.com"
        );
        assert!(domain_name("d", "localhost").is_err());
        assert!(domain_name("d", "*.example.com").is_err());
        assert!(domain_name("d", "-a.example.com").is_err());
        assert!(domain_name("d", "a..example.com").is_err());
    }

    #[test]
    fn under_means_equal_or_below() {
        assert!(under("example.com", "example.com"));
        assert!(under("a.example.com", "example.com"));
        assert!(!under("badexample.com", "example.com"));
        assert!(!under("example.com", "a.example.com"));
        assert!(!under("example.com", ""));
    }

    #[test]
    fn tokens_never_print() {
        let t = Tokens {
            api_token: Some("cf-secret".into()),
            tunnel_token: Some("tunnel-secret".into()),
        };
        let s = format!("{t:?}");
        assert!(!s.contains("secret\""), "{s}");
        assert!(!s.contains("cf-secret") && !s.contains("tunnel-secret"));
    }
}
