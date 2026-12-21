//! The documentation site under `/docs`: static files generated at build time into
//! `web/dist/docs/` and embedded with the rest of the dashboard.
//!
//! - `/docs` is `docs/index.html`; `/docs/<slug>` is `docs/<slug>/index.html`. Those are the
//!   only page URLs: `/docs/`, `/docs/<slug>/` and `.../index.html` redirect (308) to them.
//! - A page asked for with an `Accept` header that prefers `text/markdown` gets its Markdown copy
//!   (`docs/<slug>.md`, `docs/index.md` for the home page) instead.
//! - Any other file under `docs/` is served as itself. `docs/_assets/` holds content-hashed
//!   files, cached for a year; everything else is never cached.
//! - Anything else under `/docs` is the docs' own 404 page, with status 404: never the
//!   dashboard app.
//!
//! Pages get the dashboard's policy headers: they share its origin, and with it the session.

use std::collections::HashMap;

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;

use super::{CONTENT_SECURITY_POLICY, PAGE_CACHE};

/// The embedded files, keyed by their path under `web/dist`.
pub type Files = HashMap<&'static str, &'static [u8]>;

const NOT_BUILT: &str = "<!doctype html><meta charset=utf-8><title>Quark docs</title>\
<p>The docs were not built into this server. Run <code>npm run build</code> in <code>web/</code> and build the server again.</p>\n";

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const NO_STORE: &str = "no-store";

/// Whether `path` belongs to the docs: `/docs` itself or anything under `/docs/`.
pub fn handles(path: &str) -> bool {
    path == "/docs" || path.starts_with("/docs/")
}

/// Whether the docs were built into `files`.
pub fn built(files: &Files) -> bool {
    files.contains_key("docs/index.html")
}

/// What one request under `/docs` gets. `path` is the request's path (see [`handles`]), `query`
/// its query string without the `?`, and `accept` its `Accept` header.
pub fn serve(
    files: &Files,
    path: &str,
    query: Option<&str>,
    accept: Option<&str>,
    head: bool,
) -> Response {
    let rest = path.strip_prefix("/docs").unwrap_or(path);
    if !built(files) {
        let status = if rest.is_empty() {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        };
        return html(NOT_BUILT.as_bytes(), status, head);
    }
    if rest.is_empty() {
        return page(files, "", accept, head);
    }
    let sub = rest.strip_prefix('/').unwrap_or(rest);
    if sub.is_empty() || sub == "index.html" {
        return redirect("/docs", query);
    }
    if let Some(slug) = sub.strip_suffix("/index.html") {
        return if is_page(files, slug) {
            redirect(&format!("/docs/{slug}"), query)
        } else {
            not_found(files, head)
        };
    }
    if let Some(slug) = sub.strip_suffix('/') {
        return if is_page(files, slug) {
            redirect(&format!("/docs/{slug}"), query)
        } else {
            not_found(files, head)
        };
    }
    if is_page(files, sub) {
        return page(files, sub, accept, head);
    }
    let key = format!("docs/{sub}");
    if let Some(bytes) = files.get(key.as_str()) {
        let page = key.ends_with(".html");
        let cache = if sub.starts_with("_assets/") {
            IMMUTABLE
        } else if page {
            PAGE_CACHE
        } else {
            NO_STORE
        };
        let mut resp = file(&key, bytes, StatusCode::OK, cache, head);
        if page {
            policy(&mut resp);
        }
        return resp;
    }
    not_found(files, head)
}

fn is_page(files: &Files, slug: &str) -> bool {
    !slug.is_empty()
        && !slug.ends_with('/')
        && files.contains_key(format!("docs/{slug}/index.html").as_str())
}

/// A page: its HTML, or its Markdown copy when the request prefers Markdown. `slug` is empty
/// for the home page.
fn page(files: &Files, slug: &str, accept: Option<&str>, head: bool) -> Response {
    let (html_key, md_key) = if slug.is_empty() {
        ("docs/index.html".to_string(), "docs/index.md".to_string())
    } else {
        (format!("docs/{slug}/index.html"), format!("docs/{slug}.md"))
    };
    let mut resp = match files.get(md_key.as_str()) {
        Some(md) if prefers_markdown(accept) => file(&md_key, md, StatusCode::OK, NO_STORE, head),
        _ => match files.get(html_key.as_str()) {
            Some(bytes) => html(bytes, StatusCode::OK, head),
            None => return not_found(files, head),
        },
    };
    resp.headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept"));
    resp
}

fn not_found(files: &Files, head: bool) -> Response {
    let body: &'static [u8] = files.get("docs/404.html").copied().unwrap_or(
        b"<!doctype html><meta charset=utf-8><title>Not found</title><p>Not found.</p>\n",
    );
    html(body, StatusCode::NOT_FOUND, head)
}

fn html(bytes: &'static [u8], status: StatusCode, head: bool) -> Response {
    let mut resp = file("index.html", bytes, status, PAGE_CACHE, head);
    policy(&mut resp);
    resp
}

/// The dashboard's policy headers, for an HTML page served under `/docs`.
fn policy(resp: &mut Response) {
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    h.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
}

fn file(
    path: &str,
    bytes: &'static [u8],
    status: StatusCode,
    cache: &'static str,
    head: bool,
) -> Response {
    let mut resp = super::file(path, bytes, cache, head);
    *resp.status_mut() = status;
    resp
}

/// A permanent redirect to `to`, a path on this server, keeping the query string.
fn redirect(to: &str, query: Option<&str>) -> Response {
    let location = match query {
        Some(q) if !q.is_empty() => format!("{to}?{q}"),
        _ => to.to_string(),
    };
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::PERMANENT_REDIRECT;
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&location) {
        h.insert(header::LOCATION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

/// Whether an `Accept` header asks for Markdown over HTML: `text/markdown` with a higher
/// quality than `text/html`, or `text/markdown` without `text/html` at all. Wildcards don't
/// count for either, so a browser's `*/*` still gets the page.
fn prefers_markdown(accept: Option<&str>) -> bool {
    let Some(accept) = accept else {
        return false;
    };
    let mut markdown: Option<f32> = None;
    let mut html: Option<f32> = None;
    for part in accept.split(',') {
        let mut fields = part.split(';');
        let media = fields.next().unwrap_or("").trim().to_ascii_lowercase();
        let mut q = 1.0_f32;
        for param in fields {
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("q")
            {
                q = v.trim().parse().unwrap_or(0.0);
            }
        }
        let slot = match media.as_str() {
            "text/markdown" => &mut markdown,
            "text/html" => &mut html,
            _ => continue,
        };
        *slot = Some(slot.map_or(q, |old: f32| old.max(q)));
    }
    match (markdown, html) {
        (Some(m), Some(h)) => m > 0.0 && m > h,
        (Some(m), None) => m > 0.0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    fn files() -> Files {
        let mut f = Files::new();
        f.insert("index.html", b"<p>dashboard</p>");
        f.insert("docs/index.html", b"<p>home</p>");
        f.insert("docs/index.md", b"# Home\n");
        f.insert("docs/jobs/index.html", b"<p>jobs</p>");
        f.insert("docs/jobs.md", b"# Jobs\n");
        f.insert("docs/guide/queue/index.html", b"<p>queue</p>");
        f.insert("docs/guide/queue.md", b"# Queue\n");
        f.insert("docs/404.html", b"<p>docs 404</p>");
        f.insert("docs/llms.txt", b"# Quark\n");
        f.insert("docs/_assets/site-abc123.css", b"body{}");
        f
    }

    fn get(f: &Files, path: &str) -> Response {
        serve(f, path, None, None, false)
    }

    async fn body(resp: Response) -> String {
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn header(resp: &Response, name: header::HeaderName) -> Option<&str> {
        resp.headers().get(name).map(|v| v.to_str().unwrap())
    }

    fn assert_html_policy(resp: &Response) {
        assert_eq!(
            header(resp, header::CONTENT_SECURITY_POLICY),
            Some(CONTENT_SECURITY_POLICY)
        );
        assert_eq!(header(resp, header::X_FRAME_OPTIONS), Some("SAMEORIGIN"));
        assert_eq!(header(resp, header::REFERRER_POLICY), Some("same-origin"));
        assert_eq!(
            header(resp, header::CONTENT_TYPE),
            Some("text/html; charset=utf-8")
        );
    }

    #[test]
    fn only_docs_paths_are_handled() {
        for p in ["/docs", "/docs/", "/docs/jobs", "/docs/_assets/x.css"] {
            assert!(handles(p), "{p}");
        }
        for p in ["/", "/docsx", "/doc", "/jobs/docs", "/docs.md"] {
            assert!(!handles(p), "{p}");
        }
    }

    #[tokio::test]
    async fn home_and_pages() {
        let f = files();
        let home = get(&f, "/docs");
        assert_eq!(home.status(), StatusCode::OK);
        assert_html_policy(&home);
        assert_eq!(
            header(&home, header::CACHE_CONTROL),
            Some("no-store, no-transform")
        );
        assert_eq!(header(&home, header::VARY), Some("Accept"));
        assert_eq!(body(home).await, "<p>home</p>");

        let jobs = get(&f, "/docs/jobs");
        assert_eq!(jobs.status(), StatusCode::OK);
        assert_html_policy(&jobs);
        assert_eq!(body(jobs).await, "<p>jobs</p>");

        let nested = get(&f, "/docs/guide/queue");
        assert_eq!(nested.status(), StatusCode::OK);
        assert_eq!(body(nested).await, "<p>queue</p>");
    }

    #[test]
    fn trailing_slashes_and_index_files_redirect_to_the_clean_url() {
        let f = files();
        for (path, query, to) in [
            ("/docs/", None, "/docs"),
            ("/docs/", Some("q=jobs"), "/docs?q=jobs"),
            ("/docs/index.html", None, "/docs"),
            ("/docs/jobs/", Some("a=1&b=2"), "/docs/jobs?a=1&b=2"),
            ("/docs/jobs/index.html", None, "/docs/jobs"),
            ("/docs/guide/queue/", None, "/docs/guide/queue"),
        ] {
            let resp = serve(&f, path, query, None, false);
            assert_eq!(resp.status(), StatusCode::PERMANENT_REDIRECT, "{path}");
            assert_eq!(header(&resp, header::LOCATION), Some(to), "{path}");
            assert_eq!(
                header(&resp, header::X_CONTENT_TYPE_OPTIONS),
                Some("nosniff")
            );
        }
        // A trailing slash on something that is not a page is not found, not redirected.
        let resp = get(&f, "/docs/nothing/");
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = get(&f, "/docs/nothing/index.html");
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn markdown_copies_and_negotiation() {
        let f = files();
        let md = get(&f, "/docs/jobs.md");
        assert_eq!(md.status(), StatusCode::OK);
        assert_eq!(
            header(&md, header::CONTENT_TYPE),
            Some("text/markdown; charset=utf-8")
        );
        assert_eq!(header(&md, header::CACHE_CONTROL), Some("no-store"));
        assert!(header(&md, header::CONTENT_SECURITY_POLICY).is_none());
        assert_eq!(body(md).await, "# Jobs\n");

        for accept in [
            "text/markdown",
            "text/markdown, text/html;q=0.5",
            "text/html;q=0.8, text/markdown",
        ] {
            let resp = serve(&f, "/docs/jobs", None, Some(accept), false);
            assert_eq!(
                header(&resp, header::CONTENT_TYPE),
                Some("text/markdown; charset=utf-8"),
                "{accept}"
            );
            assert_eq!(header(&resp, header::VARY), Some("Accept"));
            assert_eq!(body(resp).await, "# Jobs\n");
        }
        let home = serve(&f, "/docs", None, Some("text/markdown"), false);
        assert_eq!(body(home).await, "# Home\n");

        for accept in [
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            "*/*",
            "text/html, text/markdown",
            "text/markdown;q=0",
        ] {
            let resp = serve(&f, "/docs/jobs", None, Some(accept), false);
            assert_eq!(
                header(&resp, header::CONTENT_TYPE),
                Some("text/html; charset=utf-8"),
                "{accept}"
            );
        }
    }

    #[tokio::test]
    async fn files_and_assets() {
        let f = files();
        let css = get(&f, "/docs/_assets/site-abc123.css");
        assert_eq!(css.status(), StatusCode::OK);
        assert_eq!(
            header(&css, header::CACHE_CONTROL),
            Some("public, max-age=31536000, immutable")
        );
        assert_eq!(
            header(&css, header::CONTENT_TYPE),
            Some("text/css; charset=utf-8")
        );
        assert_eq!(
            header(&css, header::X_CONTENT_TYPE_OPTIONS),
            Some("nosniff")
        );

        let txt = get(&f, "/docs/llms.txt");
        assert_eq!(
            header(&txt, header::CONTENT_TYPE),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(header(&txt, header::CACHE_CONTROL), Some("no-store"));
        assert_eq!(body(txt).await, "# Quark\n");
    }

    #[tokio::test]
    async fn anything_else_is_the_docs_404() {
        let f = files();
        for path in [
            "/docs/nothing",
            "/docs/_assets/site-old.css",
            "/docs/jobs/extra",
            "/docs//jobs",
            "/docs/../index.html",
        ] {
            let resp = get(&f, path);
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{path}");
            assert_html_policy(&resp);
            assert_eq!(
                header(&resp, header::CACHE_CONTROL),
                Some("no-store, no-transform")
            );
            assert_eq!(body(resp).await, "<p>docs 404</p>", "{path}");
        }
    }

    #[tokio::test]
    async fn head_has_headers_and_no_body() {
        let f = files();
        let resp = serve(&f, "/docs/jobs", None, None, true);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header(&resp, header::CONTENT_LENGTH), Some("11"));
        assert_html_policy(&resp);
        assert_eq!(body(resp).await, "");
        let resp = serve(&f, "/docs/nothing", None, None, true);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(body(resp).await, "");
    }

    #[tokio::test]
    async fn not_built_says_so() {
        let mut f = Files::new();
        f.insert("index.html", b"<p>dashboard</p>");
        assert!(!built(&f));
        let home = get(&f, "/docs");
        assert_eq!(home.status(), StatusCode::OK);
        assert_html_policy(&home);
        assert!(body(home).await.contains("docs were not built"));
        let page = get(&f, "/docs/jobs");
        assert_eq!(page.status(), StatusCode::NOT_FOUND);
        assert!(body(page).await.contains("docs were not built"));
    }
}
