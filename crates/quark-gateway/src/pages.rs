//! The gateway's own pages: small, self-contained HTML documents for people, and the same
//! answers as JSON in the API's error shape for programs.
//!
//! The look follows the dashboard's (`web/src/ui/tokens.css`): a paper-grey pane on white,
//! green-black ink, one type weight, a lead sentence in ink running on in a softer ink, pill
//! buttons, no borders or shadows on panes, colour only for status. Every page works without
//! JavaScript and loads nothing from anywhere else.

use http::header::{self, HeaderValue};
use http::{Response, StatusCode};
use quark_model::{ApiError, ErrorBody, ErrorCode};

use crate::body::{GatewayBody, full};

/// The stylesheet every page carries inline.
pub(crate) const CSS: &str = r#"
:root{color-scheme:light dark;--ground:#fff;--pane:#f2f2f1;--card:#fff;--overlay:rgba(16,18,15,.32);--red:#e5484d;--ink:#181d16;--soft:#6b6f6a;--faint:#888b87;--line:rgba(24,29,22,.10);--tint:rgba(24,29,22,.05);--tint-hover:rgba(24,29,22,.09);--on-ink:#f5f5f4;--code:#10120f;--code-ink:#ececea;--ok:#7fce4a;--wait:#f1bd50;--fail:#ec776b;--idle:#b9bbb7}
@media (prefers-color-scheme:dark){:root{--ground:#10120f;--pane:#191b18;--card:#20231f;--overlay:rgba(0,0,0,.5);--ink:#ececea;--soft:#9a9d97;--faint:#737b6f;--line:rgba(236,236,234,.12);--tint:rgba(236,236,234,.07);--tint-hover:rgba(236,236,234,.12);--on-ink:#10120f;--code:#0b0c0a;--idle:#4a4f47}}
*{box-sizing:border-box}
html{-webkit-text-size-adjust:100%}
body{margin:0;min-height:100vh;min-height:100dvh;display:flex;padding:6px;background:var(--ground);color:var(--ink);font:400 16px/24px "Geist",-apple-system,BlinkMacSystemFont,"Helvetica Neue",Helvetica,Arial,sans-serif;letter-spacing:-.005em;-webkit-font-smoothing:antialiased}
main{width:100%;max-width:640px;margin:auto;background:var(--pane);border-radius:14px;padding:40px 44px 36px}
.mark{margin:0 0 18px;font-size:14px;line-height:20px;color:var(--faint)}
.lead{margin:0;font-size:21.2px;line-height:27.5px;letter-spacing:-.01em;text-wrap:pretty}
.lead span{color:var(--soft)}
.meta{margin:20px 0 0;font-size:14px;line-height:20px;color:var(--faint)}
.meta a{color:var(--soft)}
.actions{display:flex;flex-wrap:wrap;align-items:center;gap:9.6px;margin-top:28px}
.btn{font:inherit;font-size:14px;line-height:20px;letter-spacing:-.005em;border:0;border-radius:999px;padding:6.4px 12.8px;cursor:pointer;display:inline-block;text-decoration:none;white-space:nowrap;background:var(--ink);color:var(--on-ink);transition:opacity .15s,background-color .15s}
.btn:hover{opacity:.82}
.btn.tint{background:var(--tint);color:var(--soft)}
.btn.tint:hover{background:var(--tint-hover);opacity:1}
.btn.danger{background:var(--red);color:#fff}
.btn:disabled{opacity:.4;cursor:default}
.btn:focus-visible,input:focus-visible,a:focus-visible{outline:2px solid var(--ink);outline-offset:2px}
label{display:block;margin:28px 0 8px;font-size:14px;line-height:20px;color:var(--faint)}
input[type=password]{font:inherit;font-size:17px;line-height:24px;width:100%;max-width:340px;padding:8px 16px;border:0;border-radius:999px;background:var(--ground);color:var(--ink);box-shadow:inset 0 0 0 1px var(--line)}
.note{display:flex;align-items:baseline;gap:8px;margin:16px 0 0;font-size:14px;line-height:20px;color:var(--ink)}
.dot{flex:none;display:inline-block;width:8px;height:8px;border-radius:50%;background:var(--idle)}
.dot.ok{background:var(--ok)}.dot.wait{background:var(--wait)}.dot.fail{background:var(--fail)}
.notice{margin:24px 0 0;padding:10px 14px;border-radius:12px;background:var(--ground);font-size:14px;line-height:20px}
.rows{list-style:none;margin:28px -10px 0;padding:0;display:grid;gap:2px}
.row{display:grid;grid-template-columns:16px 1fr;gap:2px 10px;padding:10px;border-radius:12px}
.row .dot{margin-top:8px}
.row .name{font-size:17.4px;line-height:22.6px;letter-spacing:-.01em;overflow-wrap:anywhere}
.row .state{grid-column:2;font-size:14px;line-height:20px;color:var(--faint)}
.row form,.row .buttons{grid-column:2;display:flex;flex-wrap:wrap;gap:6.4px;margin:8px 0 0}
.ask-back{position:fixed;inset:0;z-index:10;display:flex;align-items:flex-start;justify-content:center;padding:max(72px,12vh) 16px 16px;background:var(--overlay);opacity:0;transition:opacity .16s ease}
.ask-back.on{opacity:1}
.ask{width:420px;max-width:100%;padding:20px;border-radius:14px;background:var(--card);box-shadow:0 0 0 .5px rgba(0,0,0,.12),0 2px 5px rgba(0,0,0,.07),0 24px 48px -12px rgba(16,18,15,.28);transform:translateY(6px);transition:transform .24s cubic-bezier(.32,.72,0,1)}
.ask-back.on .ask{transform:none}
.ask h2{margin:0;font:inherit;font-size:17px;line-height:22px;letter-spacing:-.01em;overflow-wrap:anywhere}
.ask p{margin:4px 0 0;font-size:13px;line-height:18px;color:var(--soft);overflow-wrap:anywhere}
.ask-foot{display:flex;gap:8px;margin-top:16px}
.ask-foot .btn{flex:1;text-align:center}
pre{margin:24px 0 0;padding:16px 18px;border-radius:10px;background:var(--code);color:var(--code-ink);font:400 13px/20.8px "JetBrains Mono",ui-monospace,"SF Mono",Menlo,Consolas,monospace;white-space:pre-wrap;overflow-wrap:anywhere;max-height:70vh;overflow:auto}
a{color:inherit}
@media (max-width:520px){main{margin:0 0 auto;padding:28px 22px 26px}.lead{font-size:19px;line-height:24.8px}}
@media (prefers-reduced-motion:reduce){*{transition:none!important}}
"#;

/// Escapes text for HTML content and attribute values.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A whole page around `content`.
pub(crate) fn document(title: &str, content: &str, head_extra: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{}</title>{head_extra}<style>{CSS}</style></head><body><main><p class=\"mark\">Quark</p>{content}</main></body></html>",
        esc(title)
    )
}

/// One of the gateway's answers, as a page and as JSON.
#[derive(Debug)]
pub(crate) struct Reply {
    pub status: StatusCode,
    pub title: String,
    /// The lead sentence, in ink. Plain text.
    pub lead: String,
    /// The rest of the paragraph, in the softer ink. Plain text.
    pub rest: String,
    /// More HTML after the paragraph: forms, buttons. Already escaped.
    pub extra: String,
    /// Reload the page after this many seconds.
    pub refresh: Option<u32>,
    pub retry_after: Option<u64>,
    pub code: ErrorCode,
    pub hint: Option<String>,
}

impl Reply {
    pub fn new(
        status: StatusCode,
        code: ErrorCode,
        lead: impl Into<String>,
        rest: impl Into<String>,
    ) -> Reply {
        let lead = lead.into();
        Reply {
            status,
            title: lead.trim_end_matches('.').to_string(),
            lead,
            rest: rest.into(),
            extra: String::new(),
            refresh: None,
            retry_after: None,
            code,
            hint: None,
        }
    }

    pub fn extra(mut self, html: impl Into<String>) -> Reply {
        self.extra = html.into();
        self
    }

    pub fn refresh(mut self, secs: u32) -> Reply {
        self.refresh = Some(secs);
        self.retry_after = Some(u64::from(secs));
        self
    }

    pub fn retry_after(mut self, secs: u64) -> Reply {
        self.retry_after = Some(secs);
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Reply {
        self.hint = Some(hint.into());
        self
    }

    pub fn html(&self) -> String {
        let head = match self.refresh {
            Some(s) => format!("<meta http-equiv=\"refresh\" content=\"{s}\">"),
            None => String::new(),
        };
        let content = format!(
            "<p class=\"lead\">{} <span>{}</span></p>{}",
            esc(&self.lead),
            esc(&self.rest),
            self.extra
        );
        document(&self.title, &content, &head)
    }

    pub fn into_response(self, wants_json: bool) -> Response<GatewayBody> {
        let mut resp = if wants_json {
            let mut err = ApiError::new(
                self.code,
                format!("{} {}", self.lead, self.rest).trim().to_string(),
            );
            if let Some(h) = &self.hint {
                err = err.hint(h.clone());
            }
            let body = serde_json::to_vec(&ErrorBody { error: err }).unwrap_or_default();
            let mut r = Response::new(full(body));
            r.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            r
        } else {
            html_response(self.html(), None)
        };
        *resp.status_mut() = self.status;
        if let Some(s) = self.retry_after
            && let Ok(v) = HeaderValue::from_str(&s.to_string())
        {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        resp
    }
}

/// An HTML response with the gateway's security headers. `script_nonce` allows the one inline
/// script carrying that nonce.
pub(crate) fn html_response(html: String, script_nonce: Option<&str>) -> Response<GatewayBody> {
    let script = match script_nonce {
        Some(n) => format!("; script-src 'nonce-{n}'; connect-src 'self'"),
        None => String::new(),
    };
    let csp = format!(
        "default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'{script}"
    );
    let mut r = Response::new(full(html));
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&csp) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    r
}

/// A redirect. `303` after a form, `302` otherwise.
pub(crate) fn redirect(status: StatusCode, location: &str) -> Response<GatewayBody> {
    let mut r = Response::new(full(""));
    *r.status_mut() = status;
    if let Ok(v) = HeaderValue::from_str(location) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    r
}

// ---------------------------------------------------------------------------------------------
// The pages
// ---------------------------------------------------------------------------------------------

pub(crate) fn unknown_host(host: &str) -> Reply {
    Reply::new(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "Nothing is here.",
        format!(
            "Quark has no service at {host}. Check the address, or ask whoever sent it for a new link."
        ),
    )
}

pub(crate) fn https_only() -> Reply {
    Reply::new(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "This address only takes HTTPS.",
        "The request reached the edge over plain HTTP, where anyone on the way could read or change it, so it was not passed on.",
    )
    .hint("Send it again to the same address with https://.")
}

pub(crate) fn not_found_path() -> Reply {
    Reply::new(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "This page does not exist.",
        "Addresses under /_quark/ belong to Quark, and this one is not one of its pages.",
    )
}

pub(crate) fn starting(name: &str) -> Reply {
    Reply::new(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Unavailable,
        format!("{name} is starting."),
        "This page reloads by itself and opens it as soon as it is ready.",
    )
    .refresh(5)
}

pub(crate) fn stopped(name: &str) -> Reply {
    Reply::new(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Unavailable,
        format!("{name} is stopped."),
        "Its owner stopped it. It comes back at this address when they start it again.",
    )
}

pub(crate) fn suspended(name: &str) -> Reply {
    Reply::new(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Unavailable,
        format!("{name} is paused."),
        "Its owner has used this period's compute allowance, so Quark paused it. It starts again when the allowance renews.",
    )
}

pub(crate) fn expired(name: &str) -> Reply {
    Reply::new(
        StatusCode::GONE,
        ErrorCode::NotFound,
        format!("{name} has ended."),
        "It was temporary and its time ran out. Its owner can start it again or share a new link.",
    )
}

pub(crate) fn failed(name: &str) -> Reply {
    Reply::new(
        StatusCode::BAD_GATEWAY,
        ErrorCode::Unavailable,
        format!("{name} could not start."),
        "Quark cannot run it the way it is set up. Its owner can see why on the dashboard.",
    )
}

pub(crate) fn upstream_failed(name: &str) -> Reply {
    Reply::new(
        StatusCode::BAD_GATEWAY,
        ErrorCode::Unavailable,
        format!("{name} did not answer."),
        "It is running, but it did not respond. It may still be warming up; try again in a moment.",
    )
    .extra("<div class=\"actions\"><a class=\"btn\" href=\"\">Try again</a></div>")
    .retry_after(5)
}

pub(crate) fn unavailable() -> Reply {
    Reply::new(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Unavailable,
        "Quark could not look this address up.",
        "Something it depends on did not answer. Try again in a moment.",
    )
    .retry_after(5)
}

pub(crate) fn login(name: &str, next: &str, failed: bool) -> Reply {
    let note = if failed {
        "<p class=\"note\" role=\"alert\"><span class=\"dot fail\"></span>That password did not work. Check it and try again.</p>"
    } else {
        ""
    };
    let status = if failed {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::OK
    };
    Reply::new(
        status,
        ErrorCode::Unauthenticated,
        format!("{name} is protected."),
        "Enter the password you were given to open it.",
    )
    .extra(format!(
        "<form method=\"post\" action=\"/_quark/login\"><input type=\"hidden\" name=\"next\" value=\"{}\"><label for=\"password\">Password</label><input id=\"password\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required autofocus>{note}<div class=\"actions\"><button class=\"btn\" type=\"submit\">Open</button></div></form>",
        esc(next)
    ))
    .hint("Send the password with HTTP Basic authentication, with any user name.")
}

pub(crate) fn locked_out(retry_after: std::time::Duration) -> Reply {
    let secs = retry_after.as_secs().max(1);
    let wait = if secs < 90 {
        format!("{secs} seconds")
    } else {
        format!("{} minutes", secs.div_ceil(60))
    };
    Reply::new(
        StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::RateLimited,
        "Too many attempts.",
        format!("To keep this password safe, Quark is pausing sign-in from your connection. Try again in {wait}."),
    )
    .retry_after(secs)
}

pub(crate) fn sign_in_needed(name: &str, sign_in_url: &str) -> Reply {
    Reply::new(
        StatusCode::UNAUTHORIZED,
        ErrorCode::Unauthenticated,
        format!("{name} is for people signed in to Quark."),
        "Sign in to open it. Programs can send an API token as a bearer token instead.",
    )
    .extra(format!(
        "<div class=\"actions\"><a class=\"btn\" href=\"{}\">Sign in with Quark</a></div>",
        esc(sign_in_url)
    ))
    .hint("Send Authorization: Bearer <api token>; quark auth token prints one.")
}

pub(crate) fn token_refused() -> Reply {
    Reply::new(
        StatusCode::UNAUTHORIZED,
        ErrorCode::Unauthenticated,
        "The API token was not accepted.",
        "It may have been revoked, or its user disabled.",
    )
    .hint("Create a new token with quark auth token, or sign in again.")
}

pub(crate) fn not_shared(name: &str, user: &str, owner: &str) -> Reply {
    Reply::new(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        format!("{name} is not shared with {user}."),
        format!(
            "Only {owner}, admins and the accounts {owner} lists can open it. Ask {owner} to add this one."
        ),
    )
}

pub(crate) fn signed_out(name: &str) -> Reply {
    Reply::new(
        StatusCode::OK,
        ErrorCode::Unauthenticated,
        format!("You are signed out of {name}."),
        "This browser no longer opens it without signing in again.",
    )
    .extra("<div class=\"actions\"><a class=\"btn tint\" href=\"/\">Open it again</a></div>")
}

pub(crate) fn stale_grant() -> Reply {
    Reply::new(
        StatusCode::BAD_REQUEST,
        ErrorCode::InvalidRequest,
        "This sign-in link has run out.",
        "Sign-in links work once, for a minute. Open the address again to sign in.",
    )
    .extra("<div class=\"actions\"><a class=\"btn\" href=\"/\">Open it again</a></div>")
}

pub(crate) fn bad_return() -> Reply {
    Reply::new(
        StatusCode::BAD_REQUEST,
        ErrorCode::InvalidRequest,
        "That address cannot be opened from here.",
        "Quark only signs people in to its own services, at their own addresses.",
    )
}

pub(crate) fn csrf_failed() -> Reply {
    Reply::new(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "That button press could not be checked.",
        "It did not come from this page. Reload the page and press the button again.",
    )
    .extra("<div class=\"actions\"><a class=\"btn\" href=\"/\">Reload</a></div>")
}

/// A press for something the page does not look after: it never did, or not any more, like a
/// job whose place a newer run took while the page was open.
pub(crate) fn not_on_page() -> Reply {
    Reply::new(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "That is not on this page.",
        "What a page looks after can change: a job that is run again takes the old one's place. Go back to see what is on it now.",
    )
    .extra("<div class=\"actions\"><a class=\"btn\" href=\"/\">Back</a></div>")
}

pub(crate) fn action_not_allowed() -> Reply {
    Reply::new(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "This page cannot do that.",
        "Its owner chose which buttons it has, and this is not one of them.",
    )
    .extra("<div class=\"actions\"><a class=\"btn\" href=\"/\">Back</a></div>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped() {
        assert_eq!(
            esc("<a href=\"x\">'&"),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;"
        );
        let page = unknown_host("<script>x</script>.example.com").html();
        assert!(!page.contains("<script>x"));
    }

    #[test]
    fn json_answers_use_the_api_error_shape() {
        let r = expired("demo").into_response(true);
        assert_eq!(r.status(), StatusCode::GONE);
        assert_eq!(r.headers()["content-type"], "application/json");
    }

    #[test]
    fn pages_use_one_weight_and_no_emoji() {
        assert!(!CSS.contains("font-weight") && !CSS.contains("700") && !CSS.contains("bold"));
        for reply in [
            unknown_host("a.example.com"),
            starting("demo"),
            stopped("demo"),
            suspended("demo"),
            expired("demo"),
            failed("demo"),
            upstream_failed("demo"),
            login("demo", "/", true),
            locked_out(std::time::Duration::from_secs(120)),
        ] {
            let html = reply.html();
            assert!(
                html.is_ascii(),
                "pages stay plain ASCII, so no emoji: {html}"
            );
            assert!(!html.contains("<script"), "status pages need no script");
        }
    }
}
