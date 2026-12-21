//! The dashboard: the built single-page app, embedded in the binary, and the documentation
//! site built beside it.
//!
//! Hashed assets (`assets/...`, which Vite names after their content) are cached for a year;
//! `index.html` is never cached, so a new build is picked up on the next load. Any other GET that
//! is not a file falls back to `index.html`, so client-side routes load the app, except under the
//! prefixes that belong to the server, which answer in the API's error envelope, and under
//! `/docs`, which is the documentation site's own (see [`docs`]): its pages, files and 404.

use std::sync::LazyLock;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use quark_model::ApiError;

use crate::error::AppError;
use crate::state::AppState;

mod dashboard {
    include!(concat!(env!("OUT_DIR"), "/dashboard.rs"));
}

pub mod docs;

/// Paths that belong to the server, never to the app.
const RESERVED: &[&str] = &["/api", "/v2", "/grafana", "/internal", "/metrics"];

static FILES: LazyLock<docs::Files> = LazyLock::new(|| dashboard::FILES.iter().copied().collect());

const NOT_BUILT: &str = "<!doctype html><meta charset=utf-8><title>Quark</title>\
<p>The dashboard was not built into this server. Run <code>npm run build</code> in <code>web/</code> and build the server again.</p>\n";

/// What the dashboard's page may load and where it may send, as a browser enforces it. The app
/// is its own files and talks only to this server, so everything is `'self'`: no script from
/// anywhere else and none written into the page, no plugin, no form posted elsewhere. Styles
/// may be inline, which the drawn marks and measured layouts need. Images may be `data:` and
/// `blob:` (drawn in the page); frames are this server's own (Grafana under `/grafana`), and
/// only this server's pages may frame the dashboard.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-src 'self'; frame-ancestors 'self'; base-uri 'none'; form-action 'self'; object-src 'none'";

/// Whether the dashboard was built into this binary.
pub fn built() -> bool {
    dashboard::BUILT
}

/// Whether the documentation site was built into this binary with the dashboard.
pub fn docs_built() -> bool {
    docs::built(&FILES)
}

fn reserved(path: &str) -> bool {
    RESERVED
        .iter()
        .any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

fn content_type(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn file(path: &str, bytes: &'static [u8], cache: &'static str, head: bool) -> Response {
    let body = if head {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(path)),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(len) = HeaderValue::from_str(&bytes.len().to_string()) {
        h.insert(header::CONTENT_LENGTH, len);
    }
    resp
}

/// How a page is cached: not at all, and it is not to be rewritten on the way. A proxy in front
/// of the server may otherwise add scripts of its own to the HTML (an analytics beacon, a decoder
/// for the addresses it hides), which the page's policy refuses and reports on every load.
pub(crate) const PAGE_CACHE: &str = "no-store, no-transform";

fn index(head: bool) -> Response {
    let mut resp = match FILES.get("index.html") {
        Some(bytes) => file("index.html", bytes, PAGE_CACHE, head),
        None => file("index.html", NOT_BUILT.as_bytes(), PAGE_CACHE, head),
    };
    let h = resp.headers_mut();
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    resp
}

/// The router's fallback: the app, or the error envelope under the server's own prefixes.
pub async fn fallback(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let path = uri.path();
    if reserved(path) {
        return crate::middleware::nothing_serves(&state, &method, path).into_response();
    }
    let head = method == Method::HEAD;
    if method != Method::GET && !head {
        return AppError::from(ApiError::invalid(format!("{path} does not take {method}.")))
            .with_status(StatusCode::METHOD_NOT_ALLOWED)
            .into_response();
    }
    if docs::handles(path) {
        let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
        return docs::serve(&FILES, path, uri.query(), accept, head);
    }
    let rel = path.trim_start_matches('/');
    if rel.is_empty() || rel == "index.html" {
        return index(head);
    }
    if let Some(bytes) = FILES.get(rel) {
        let cache = if rel.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return file(rel, bytes, cache, head);
    }
    // A missing hashed asset is an old page asking for a file of an earlier build: answering with
    // the app would hand it HTML where it expects script.
    if rel.starts_with("assets/") {
        return crate::middleware::nothing_serves(&state, &method, path).into_response();
    }
    index(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_prefixes() {
        for p in [
            "/api",
            "/api/v1/x",
            "/v2/",
            "/grafana/d/1",
            "/internal/prom",
            "/metrics",
        ] {
            assert!(reserved(p), "{p}");
        }
        for p in ["/", "/jobs", "/apiary", "/metricsboard", "/v2x"] {
            assert!(!reserved(p), "{p}");
        }
    }

    #[test]
    fn the_page_comes_with_its_policy() {
        let resp = index(false);
        let csp = resp.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        for part in [
            "default-src 'self'",
            "script-src 'self'",
            "frame-ancestors 'self'",
            "object-src 'none'",
            "base-uri 'none'",
        ] {
            assert!(csp.split("; ").any(|d| d == part), "{part} in {csp}");
        }
        // Script is the app's own files only: nothing inline, nothing evaluated.
        let script = csp
            .split("; ")
            .find(|d| d.starts_with("script-src"))
            .unwrap();
        assert!(!script.contains("unsafe"), "{script}");
        assert_eq!(resp.headers()[header::X_FRAME_OPTIONS], "SAMEORIGIN");
        assert_eq!(
            resp.headers()[header::CACHE_CONTROL],
            "no-store, no-transform"
        );
    }

    #[test]
    fn content_types() {
        assert_eq!(
            content_type("assets/index-abc.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("favicon.svg"), "image/svg+xml");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
