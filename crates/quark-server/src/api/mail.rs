//! The email settings, for admins: show, save, turn off and test. Secrets go in and never come
//! out. When the environment configures email the settings are read-only.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use chrono::Duration;
use quark_model::{ApiError, AuditOutcome, MailSettings, MailTest, SetMailSettings};

use crate::auth::Admin;
use crate::error::{ApiResult, AppError, Body};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings/mail", get(show).put(save).delete(turn_off))
        .route("/settings/mail/test", post(test))
}

fn owned_by_environment() -> AppError {
    ApiError::conflict(
        "The server's environment configures email, so these settings are read-only.",
    )
    .hint("Change the QUARK_MAIL_* variables and restart the server.")
    .into()
}

async fn show(State(state): State<AppState>, _: Admin) -> Json<MailSettings> {
    Json(state.mail.view())
}

async fn save(
    State(state): State<AppState>,
    Admin(auth): Admin,
    Body(req): Body<SetMailSettings>,
) -> ApiResult<Json<MailSettings>> {
    if state.mail.from_environment() {
        return Err(owned_by_environment());
    }
    let previous = state.store.mail_settings().await?;
    let row = crate::mail::seal(&state, &req, previous.as_ref(), auth.username())
        .map_err(|v| AppError::from(ApiError::validation(v)))?;
    let view = crate::mail::save(&state, &row)
        .await
        .map_err(|e| AppError::from(ApiError::invalid(e.to_string())))?;
    state
        .audit(
            &auth.actor(),
            "mail.settings",
            Some("mail"),
            AuditOutcome::Ok,
            format!(
                "{} saved the email settings: {}, from {}.",
                auth.username(),
                view.via.as_deref().unwrap_or("?"),
                view.from.as_deref().unwrap_or("?")
            ),
        )
        .await;
    state.hub.changed("settings", None, None);
    Ok(Json(view))
}

async fn turn_off(State(state): State<AppState>, Admin(auth): Admin) -> ApiResult<StatusCode> {
    if state.mail.from_environment() {
        return Err(owned_by_environment());
    }
    if crate::mail::remove(&state)
        .await
        .map_err(AppError::internal)?
    {
        state
            .audit(
                &auth.actor(),
                "mail.settings",
                Some("mail"),
                AuditOutcome::Ok,
                format!("{} turned email off.", auth.username()),
            )
            .await;
        state.hub.changed("settings", None, None);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn test(State(state): State<AppState>, Admin(auth): Admin) -> ApiResult<Json<MailTest>> {
    if let Some(wait) = state.limiter.hit(
        "mail-test",
        &auth.user.id,
        10,
        Duration::minutes(10),
        state.now(),
    ) {
        return Err(AppError::rate_limited("Too many test emails.", wait));
    }
    let Some(mailer) = state.mail.mailer() else {
        return Err(ApiError::not_configured("Email is off.")
            .hint("Save the email settings first.")
            .into());
    };
    let Some(to) = auth.user.email.clone() else {
        return Err(
            ApiError::conflict("Your account has no email address to send the test to.")
                .hint("Add one on your account page.")
                .into(),
        );
    };
    let via = mailer.describe().to_string();
    let letter = quark_mail::test_letter(&crate::mail::site(&state), &to, &via);
    let sent = crate::mail::send(&state, &to, &letter, "test").await;
    let (outcome, summary) = match &sent {
        Ok(()) => (
            AuditOutcome::Ok,
            format!("{} sent a test email through {via}.", auth.username()),
        ),
        Err(_) => (
            AuditOutcome::Error,
            format!(
                "{} sent a test email through {via}; it did not send.",
                auth.username()
            ),
        ),
    };
    state
        .audit(&auth.actor(), "mail.test", Some("mail"), outcome, summary)
        .await;
    match sent {
        Ok(()) => Ok(Json(MailTest { to, via })),
        Err(reply) => {
            let mut e = ApiError::unavailable(reply).hint(
                "Check the settings, and that the from address is verified with the provider.",
            );
            // The mail server's refusal does not change by asking again.
            e.retryable = false;
            Err(e.into())
        }
    }
}
