//! The Quark control plane.
//!
//! A library, so tests can build the whole application in process, and a thin binary
//! (`main.rs`) that reads the configuration and calls [`run`].
//!
//! [`app`] builds the router: the API under `/api/v1` (each area a module of [`api`]), the probes,
//! and the dashboard as the fallback, wrapped in the request middleware.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use tokio::net::TcpListener;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;

pub mod api;
pub mod audit;
pub mod auth;
pub mod clock;
pub mod cluster;
pub mod config;
pub mod control;
pub mod error;
pub mod exposure;
pub mod ext;
pub mod hub;
pub mod idempotency;
mod images;
pub mod keys;
pub mod mail;
pub mod middleware;
pub mod observability;
pub mod seams;
pub mod state;
pub mod tasks;
pub mod usage;
pub mod web;
pub mod work;

pub use config::Config;
pub use state::AppState;

/// How long in-flight requests get to finish after a shutdown signal.
const DRAIN: Duration = Duration::from_secs(30);

/// The whole HTTP application.
pub fn app(state: AppState) -> Router {
    let mut api = api::routes(&state);
    let mut root = Router::new();
    let mut distribution = Router::new();
    for m in &state.modules {
        api = api.merge(m.api());
        if m.name() == "registry" {
            distribution = distribution.merge(m.root());
        } else {
            root = root.merge(m.root());
        }
    }
    let api = api
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            observability::api_middleware,
        ))
        .fallback(middleware::no_route)
        .method_not_allowed_fallback(middleware::wrong_method);
    Router::new()
        .nest("/api/v1", api)
        .merge(api::platform::probes())
        .merge(root)
        .fallback(web::fallback)
        .method_not_allowed_fallback(middleware::wrong_method)
        .layer(DefaultBodyLimit::max(middleware::BODY_LIMIT))
        .layer(axum::middleware::from_fn(middleware::hear_the_body_out))
        .layer(CompressionLayer::new())
        // OCI uploads stream without a JSON cap. Preserve byte ranges on downloads.
        .merge(distribution)
        .layer(CatchPanicLayer::custom(middleware::panic_response))
        .layer(axum::middleware::from_fn(middleware::request_context))
        .with_state(state)
}

/// Serves the application on `listener` until `signal` resolves, then lets in-flight requests
/// finish (event streams end at once) for up to 30 seconds.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    signal: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let service = app(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let st = state.clone();
    let server = axum::serve(listener, service).with_graceful_shutdown(async move {
        signal.await;
        tracing::info!("shutting down: finishing requests in flight");
        st.begin_shutdown();
    });
    let mut stopping = state.shutdown_signal();
    tokio::select! {
        r = server => r,
        _ = async {
            AppState::stopping(&mut stopping).await;
            tokio::time::sleep(DRAIN).await;
        } => {
            tracing::warn!("requests were still running {} seconds after the shutdown signal; stopping anyway", DRAIN.as_secs());
            Ok(())
        }
    }
}

/// Resolves on SIGTERM or Ctrl-C.
pub async fn termination() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}

/// Runs the server with `config` until SIGTERM or Ctrl-C.
pub async fn run(config: Config) -> anyhow::Result<()> {
    let store = quark_store::Store::open(&config.data_dir)
        .await
        .with_context(|| {
            format!(
                "QUARK_DATA_DIR: cannot open the database in {}",
                config.data_dir.display()
            )
        })?;
    let cluster = cluster::connect(&config)
        .await
        .map_err(|e| anyhow::anyhow!("QUARK_CLUSTER: {e}"))?;
    tracing::info!(cluster = %cluster::describe(&config), data_dir = %config.data_dir.display(), "starting");
    let listen = config.listen;
    let (state, startup) = AppState::new(state::Parts {
        store,
        config,
        cluster,
        clock: Arc::new(clock::SystemClock),
    })
    .await?;
    if let Some(token) = &startup.generated_setup_token {
        tracing::warn!(
            "Quark has no admin yet. Create the first one in the dashboard or with `quark setup`, using this setup token: {token}"
        );
    } else if state.store.count_active_admins().await? == 0 {
        tracing::warn!(
            "Quark has no admin yet. Create the first one with the setup token from QUARK_SETUP_TOKEN."
        );
    }

    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("QUARK_LISTEN: cannot listen on {listen}"))?;
    for m in &state.modules {
        m.prepare(&state)?;
    }
    tracing::info!(address = %listener.local_addr()?, base_url = %state.config.base_url, "listening");
    let mut background = tasks::spawn(&state);
    background.extend(control::spawn(&state));
    for m in &state.modules {
        background.extend(m.start(&state));
    }

    let served = serve(listener, state.clone(), termination()).await;
    state.begin_shutdown();
    for task in background {
        let _ = task.await;
    }
    if let Err(e) = state.flush_token_use().await {
        tracing::warn!(error = %e, "cannot record the last token use");
    }
    state.store.close().await;
    served.context("the HTTP server failed")?;
    tracing::info!("stopped");
    Ok(())
}
