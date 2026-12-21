//! The one error type every handler returns, and extractors whose failures use it.
//!
//! Every failure answers `{"error": ApiError}` with the status of its code and the request id,
//! whether it came from a handler, from reading the request (bad JSON, an unknown field, a wrong
//! content type, a body that is too large), from routing (no such route, wrong method) or from a
//! panic. Internal causes are logged with the request id and never sent to the client.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use quark_model::{ApiError, ErrorBody, ErrorCode};
use quark_store::StoreError;
use serde::de::DeserializeOwned;

tokio::task_local! {
    /// The id of the request being handled, set by the request middleware.
    pub static REQUEST_ID: String;
}

/// The id of the request this task is handling, if any.
pub fn current_request_id() -> Option<String> {
    REQUEST_ID.try_with(Clone::clone).ok()
}

/// A failed request. Boxed, so `Result<T, AppError>` stays small on the happy path.
#[derive(Debug)]
pub struct AppError(Box<Failure>);

#[derive(Debug)]
struct Failure {
    api: ApiError,
    /// Overrides the status of the code, for the few HTTP conditions the codes do not name (413,
    /// 405).
    status: Option<StatusCode>,
    retry_after: Option<u64>,
    /// What really went wrong, for the log.
    cause: Option<anyhow::Error>,
}

pub type ApiResult<T> = Result<T, AppError>;

impl AppError {
    /// An unexpected failure: the cause is logged, the client sees `internal`.
    pub fn internal(cause: impl Into<anyhow::Error>) -> AppError {
        AppError(Box::new(Failure {
            api: ApiError::internal(),
            status: None,
            retry_after: None,
            cause: Some(cause.into()),
        }))
    }

    /// What the client is told.
    pub fn api(&self) -> &ApiError {
        &self.0.api
    }

    /// `rate_limited` with a `Retry-After` in seconds.
    pub fn rate_limited(message: impl Into<String>, retry_after_secs: u64) -> AppError {
        let secs = retry_after_secs.max(1);
        AppError::from(
            ApiError::new(ErrorCode::RateLimited, message)
                .hint(format!("Wait {secs} seconds before trying again.")),
        )
        .retry_after(secs)
    }

    #[must_use]
    pub fn retry_after(mut self, secs: u64) -> AppError {
        self.0.retry_after = Some(secs);
        self
    }

    #[must_use]
    pub fn with_status(mut self, status: StatusCode) -> AppError {
        self.0.status = Some(status);
        self
    }

    pub fn code(&self) -> ErrorCode {
        self.0.api.code
    }

    pub fn status(&self) -> StatusCode {
        self.0.status.unwrap_or_else(|| {
            StatusCode::from_u16(self.0.api.code.http_status())
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
        })
    }

    /// The body too large for a route: 413, in the usual envelope.
    pub fn too_large(limit: usize) -> AppError {
        AppError::from(
            ApiError::invalid(format!(
                "The request body is larger than the {} KiB this route accepts.",
                limit / 1024
            ))
            .hint("Send a smaller body."),
        )
        .with_status(StatusCode::PAYLOAD_TOO_LARGE)
    }
}

impl From<ApiError> for AppError {
    fn from(api: ApiError) -> AppError {
        AppError(Box::new(Failure {
            api,
            status: None,
            retry_after: None,
            cause: None,
        }))
    }
}

impl From<StoreError> for AppError {
    fn from(e: StoreError) -> AppError {
        match e {
            StoreError::Conflict { field } => {
                ApiError::conflict(format!("That {field} is already taken.")).into()
            }
            StoreError::NotFound(what) => ApiError::not_found(what).into(),
            other => AppError::internal(other),
        }
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> AppError {
        AppError::internal(e)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        let Failure {
            mut api,
            retry_after,
            cause,
            ..
        } = *self.0;
        api.request_id = current_request_id();
        if let Some(cause) = &cause {
            tracing::error!(
                request_id = api.request_id.as_deref().unwrap_or("-"),
                error = format!("{cause:#}"),
                "request failed"
            );
        }
        let mut resp = (status, Json(ErrorBody { error: api })).into_response();
        if let Some(secs) = retry_after
            && let Ok(v) = HeaderValue::from_str(&secs.to_string())
        {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        resp
    }
}

/// A JSON body. Refuses anything that is not JSON, does not parse, or has fields the type does not
/// know, in the error envelope, with the parser's own words about where it went wrong.
#[derive(Debug, Clone, Copy, Default)]
pub struct Body<T>(pub T);

impl<T, S> FromRequest<S> for Body<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(Body(v)),
            Err(rejection) => Err(json_rejection(rejection)),
        }
    }
}

fn json_rejection(r: JsonRejection) -> AppError {
    match r {
        JsonRejection::MissingJsonContentType(_) => ApiError::invalid(
            "The request body must be JSON, sent with the header Content-Type: application/json.",
        )
        .into(),
        JsonRejection::JsonSyntaxError(e) => ApiError::invalid(format!(
            "The request body is not valid JSON: {}.",
            inner(&e.body_text())
        ))
        .into(),
        JsonRejection::JsonDataError(e) => ApiError::invalid(format!(
            "The request body does not match what this route takes: {}.",
            inner(&e.body_text())
        ))
        .into(),
        JsonRejection::BytesRejection(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            AppError::too_large(crate::middleware::BODY_LIMIT)
        }
        other => ApiError::invalid(format!(
            "The request body could not be read: {}.",
            inner(&other.body_text())
        ))
        .into(),
    }
}

/// axum's rejection texts start with a generic sentence and then the parser's detail after a
/// colon; the detail is what helps.
fn inner(text: &str) -> String {
    let detail = text
        .split_once(": ")
        .map(|(_, rest)| rest)
        .unwrap_or(text)
        .trim()
        .trim_end_matches('.');
    detail.to_string()
}

/// Query parameters, refused in the error envelope when they do not parse.
#[derive(Debug, Clone, Copy, Default)]
pub struct Query<T>(pub T);

impl<T, S> FromRequestParts<S> for Query<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match axum::extract::Query::<T>::from_request_parts(parts, state).await {
            Ok(axum::extract::Query(v)) => Ok(Query(v)),
            Err(e) => Err(query_rejection(e)),
        }
    }
}

fn query_rejection(r: QueryRejection) -> AppError {
    ApiError::invalid(format!(
        "The query string is not valid: {}.",
        inner(&r.body_text())
    ))
    .into()
}

/// Path parameters, refused in the error envelope when they do not parse.
#[derive(Debug, Clone, Copy, Default)]
pub struct Path<T>(pub T);

impl<T, S> FromRequestParts<S> for Path<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match axum::extract::Path::<T>::from_request_parts(parts, state).await {
            Ok(axum::extract::Path(v)) => Ok(Path(v)),
            Err(e) => Err(path_rejection(e)),
        }
    }
}

fn path_rejection(r: PathRejection) -> AppError {
    ApiError::invalid(format!("The path is not valid: {}.", inner(&r.body_text()))).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_errors_map_to_codes() {
        let e: AppError = StoreError::Conflict {
            field: "username".into(),
        }
        .into();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert_eq!(e.api().message, "That username is already taken.");
        let e: AppError = StoreError::NotFound("user").into();
        assert_eq!(e.status(), StatusCode::NOT_FOUND);
        let e: AppError = StoreError::Corrupt("x".into()).into();
        assert_eq!(e.code(), ErrorCode::Internal);
        assert!(
            !e.api().message.contains('x'),
            "causes stay out of the body"
        );
    }

    #[test]
    fn statuses_and_retry_after() {
        let e = AppError::rate_limited("Slow down.", 0);
        assert_eq!(e.status(), StatusCode::TOO_MANY_REQUESTS);
        let resp = e.into_response();
        assert_eq!(resp.headers()[header::RETRY_AFTER], "1");
        assert_eq!(
            AppError::too_large(1 << 20).status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    #[test]
    fn rejection_details_are_kept() {
        assert_eq!(
            inner(
                "Failed to deserialize the JSON body into the target type: unknown field `admin` at line 1 column 9"
            ),
            "unknown field `admin` at line 1 column 9"
        );
        assert_eq!(inner("plain"), "plain");
    }
}
