//! Control pages: a short list of jobs and services with their state and a few buttons.
//!
//! The page is rendered on the server and works without JavaScript: each button is a `POST`
//! form, the state is in the HTML, and a `<noscript>` refresh keeps it current. With JavaScript,
//! a small inline script refreshes the rows every five seconds, asks in a dialog of the page's
//! own before stopping or restarting something, and shows that a press is being handled. Every press carries a CSRF token tied to the
//! sign-in, and requests from other sites are refused by their `Origin` and `Sec-Fetch-Site`.

use bytes::Bytes;
use chrono::Utc;
use http::header::{self, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body::Body;
use quark_model::ErrorCode;
use quark_model::job::JobState;
use quark_model::service::{ControlAction, ServiceState};
use serde::{Deserialize, Serialize};

use crate::body::{BoxError, GatewayBody, full};
use crate::gateway::{Ctx, Gateway, Principal, read_form};
use crate::pages::{self, Reply, document, esc, html_response, redirect};
use crate::sign::{Purpose, nonce, tokens_equal};
use crate::traits::{Actor, ControlTarget, Route, RouteTarget, TargetState, Via};

const LOG_LINES: usize = 200;

#[derive(Serialize, Deserialize)]
struct Notice {
    m: String,
    ok: bool,
    x: i64,
    h: String,
}

/// What can be done to a target in its current state, before the control's own limits.
pub fn applicable(state: TargetState) -> Vec<ControlAction> {
    use ControlAction::*;
    match state {
        TargetState::Job(JobState::Queued) => vec![Stop],
        TargetState::Job(s) if s.is_terminal() => vec![Start, Logs],
        TargetState::Job(_) => vec![Stop, Logs],
        TargetState::Service(s) => match s {
            ServiceState::Deploying | ServiceState::Running | ServiceState::Degraded => {
                vec![Stop, Restart, Logs]
            }
            ServiceState::Stopped | ServiceState::Failed => vec![Start, Logs],
            ServiceState::Suspended => vec![Logs],
            ServiceState::Expired => vec![],
        },
    }
}

/// What the control allows on this target right now.
pub fn allowed(control_actions: &[ControlAction], state: TargetState) -> Vec<ControlAction> {
    applicable(state)
        .into_iter()
        .filter(|a| control_actions.is_empty() || control_actions.contains(a))
        .collect()
}

fn state_words(state: TargetState) -> (&'static str, &'static str, &'static str) {
    // (kind, label, tone)
    match state {
        TargetState::Job(s) => (
            "Job",
            match s {
                JobState::Queued => "Waiting to start",
                JobState::Starting => "Starting",
                JobState::Running => "Running",
                JobState::Succeeded => "Finished",
                JobState::Failed => "Failed",
                JobState::Cancelled => "Stopped",
                JobState::TimedOut => "Ran out of time",
            },
            match s {
                JobState::Running | JobState::Succeeded => "ok",
                JobState::Queued | JobState::Starting => "wait",
                JobState::Failed | JobState::TimedOut => "fail",
                JobState::Cancelled => "idle",
            },
        ),
        TargetState::Service(s) => (
            "Service",
            match s {
                ServiceState::Deploying => "Starting",
                ServiceState::Running => "Running",
                ServiceState::Degraded => "Running, not every replica is ready",
                ServiceState::Stopped => "Stopped",
                ServiceState::Suspended => "Paused until its owner's allowance renews",
                ServiceState::Expired => "Ended",
                ServiceState::Failed => "Failed",
            },
            match s {
                ServiceState::Running => "ok",
                ServiceState::Deploying | ServiceState::Degraded => "wait",
                ServiceState::Failed => "fail",
                ServiceState::Stopped | ServiceState::Suspended | ServiceState::Expired => "idle",
            },
        ),
    }
}

fn action_word(a: ControlAction) -> (&'static str, &'static str) {
    match a {
        ControlAction::Start => ("start", "Start"),
        ControlAction::Stop => ("stop", "Stop"),
        ControlAction::Restart => ("restart", "Restart"),
        ControlAction::Logs => ("logs", "Log"),
    }
}

/// What the page asks before a press that takes something down: what kind of thing it is, and
/// one line on what happens to it.
fn ask_words(a: ControlAction, state: TargetState) -> (&'static str, &'static str) {
    match (state, a) {
        (TargetState::Job(JobState::Queued), _) => ("job", "It leaves the queue and does not run."),
        (TargetState::Job(_), _) => ("job", "It stops where it is and does not finish."),
        (TargetState::Service(_), ControlAction::Restart) => {
            ("service", "Its replicas are replaced with new ones.")
        }
        (TargetState::Service(_), _) => ("service", "Its replicas stop until it is started again."),
    }
}

fn parse_action(s: &str) -> Option<ControlAction> {
    match s {
        "start" => Some(ControlAction::Start),
        "stop" => Some(ControlAction::Stop),
        "restart" => Some(ControlAction::Restart),
        _ => None,
    }
}

fn row_html(t: &ControlTarget, actions: &[ControlAction], csrf: &str) -> String {
    let (kind, label, tone) = state_words(t.state);
    let allowed = allowed(actions, t.state);
    let detail = t
        .detail
        .as_deref()
        .map(|d| format!(" · {}", esc(d)))
        .unwrap_or_default();
    let mut buttons = String::new();
    for a in &allowed {
        let (value, word) = action_word(*a);
        match a {
            ControlAction::Logs => buttons.push_str(&format!(
                "<a class=\"btn tint\" href=\"/_quark/logs?target={}\">{word}</a>",
                esc(&url_component(&t.id))
            )),
            ControlAction::Start => buttons.push_str(&format!(
                "<button class=\"btn\" type=\"submit\" name=\"action\" value=\"{value}\">{word}</button>"
            )),
            _ => {
                let (noun, line) = ask_words(*a, t.state);
                buttons.push_str(&format!(
                    "<button class=\"btn tint\" type=\"submit\" name=\"action\" value=\"{value}\" data-ask=\"{word} {}?\" data-line=\"{line}\" data-yes=\"{word} {noun}\">{word}</button>",
                    esc(&t.name)
                ));
            }
        }
    }
    let controls = if buttons.is_empty() {
        String::new()
    } else {
        format!(
            "<form method=\"post\" action=\"/_quark/action\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"target\" value=\"{}\">{buttons}</form>",
            esc(csrf),
            esc(&t.id)
        )
    };
    format!(
        "<li class=\"row\" id=\"t-{}\"><span class=\"dot {tone}\"></span><span class=\"name\">{}</span><span class=\"state\">{kind} · {label}{detail}</span>{controls}</li>",
        esc(&t.id),
        esc(&t.name)
    )
}

fn url_component(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

// The dialog is the page's own: a browser's `confirm` looks foreign and cannot be styled. It is
// built with `textContent`, so a name can never become markup. A confirmed press goes out as an
// ordinary form post, the same request the button sends without JavaScript. A press only asks
// for the change, so the page that comes back with its notice looks again after a second and
// again a little later instead of waiting out the five.
const SCRIPT: &str = r#"(function(){
var busy=false,ask=null;
function el(t,c,x){var e=document.createElement(t);if(c)e.className=c;if(x)e.textContent=x;return e;}
function done(){
  if(!ask)return;
  var a=ask;ask=null;
  document.removeEventListener('keydown',a.key,true);
  a.back.remove();
  if(a.from.isConnected)a.from.focus();
}
function press(form,b){
  busy=true;
  var h=el('input');h.type='hidden';h.name=b.name;h.value=b.value;form.appendChild(h);
  b.disabled=true;b.textContent='Working';
  form.submit();
}
function open(form,b){
  var back=el('div','ask-back'),card=el('div','ask'),foot=el('div','ask-foot');
  var h=el('h2','',b.getAttribute('data-ask')),p=el('p','',b.getAttribute('data-line'));
  var no=el('button','btn tint','Cancel'),yes=el('button',b.value==='stop'?'btn danger':'btn',b.getAttribute('data-yes'));
  no.type=yes.type='button';h.id='ask-t';p.id='ask-d';
  card.setAttribute('role','alertdialog');card.setAttribute('aria-modal','true');
  card.setAttribute('aria-labelledby','ask-t');card.setAttribute('aria-describedby','ask-d');
  foot.appendChild(no);foot.appendChild(yes);card.appendChild(h);card.appendChild(p);card.appendChild(foot);back.appendChild(card);
  function key(e){
    if(e.key==='Escape'){e.preventDefault();done();}
    else if(e.key==='Tab'){e.preventDefault();(document.activeElement===no?yes:no).focus();}
  }
  ask={back:back,key:key,from:b};
  no.addEventListener('click',done);
  yes.addEventListener('click',function(){done();press(form,b);});
  back.addEventListener('pointerdown',function(e){if(e.target===back)done();});
  document.addEventListener('keydown',key,true);
  document.body.appendChild(back);
  no.focus();
  requestAnimationFrame(function(){back.className='ask-back on';});
}
document.addEventListener('submit',function(e){
  var b=e.submitter;
  if(b&&b.getAttribute('data-ask')){e.preventDefault();if(!ask)open(e.target,b);return;}
  busy=true;
  if(b){setTimeout(function(){b.disabled=true;b.textContent='Working';},0);}
});
function refresh(){
  if(busy||ask||document.hidden)return;
  fetch('/_quark/state',{headers:{'accept':'application/json'},credentials:'same-origin'})
    .then(function(r){return r.ok?r.json():null;})
    .then(function(d){
      if(!d||busy||ask)return;
      var list=document.querySelector('.rows');
      if(!list)return;
      // A job that is run again is a new row in the old one's place, and one that is gone has
      // none: when the rows are not the ones on the page, draw them all. What the page said about
      // the last press was about the rows it had, so that goes.
      var have=[].map.call(list.children,function(li){return li.id;}).join(' ');
      var want=d.rows.map(function(r){return 't-'+r.id;}).join(' ');
      if(have!==want){
        while(list.firstChild)list.removeChild(list.firstChild);
        d.rows.forEach(function(r){var li=el('li');list.appendChild(li);li.outerHTML=r.html;});
        var n=document.getElementById('count'),said=document.querySelector('.notice');
        if(n&&d.count)n.textContent=d.count;
        if(said)said.remove();
        return;
      }
      d.rows.forEach(function(r){
        var el=document.getElementById('t-'+r.id);
        if(el&&el.outerHTML!==r.html){el.outerHTML=r.html;}
      });
    })
    .catch(function(){});
}
setInterval(refresh,5000);
document.addEventListener('visibilitychange',refresh);
if(document.querySelector('.notice')){setTimeout(refresh,1000);setTimeout(refresh,2500);}
})();"#;

impl Gateway {
    fn csrf_token(&self, ctx: &Ctx, principal: &Principal) -> String {
        self.inner.keys.digest(
            Purpose::Csrf,
            &[ctx.host.as_bytes(), principal.binding.as_bytes()],
        )
    }
}

fn json_response(status: StatusCode, value: &serde_json::Value) -> Response<GatewayBody> {
    let mut r = Response::new(full(value.to_string()));
    *r.status_mut() = status;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn lookup_failed(ctx: &Ctx) -> Response<GatewayBody> {
    pages::unavailable().into_response(ctx.wants_json)
}

/// Answers a request to a control's hostname, after access was checked.
pub(crate) async fn handle<B>(
    gw: &Gateway,
    req: Request<B>,
    ctx: &Ctx,
    route: &Route,
    principal: &Principal,
) -> Response<GatewayBody>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<BoxError>,
{
    let RouteTarget::Control { title, actions } = &route.target else {
        return pages::not_found_path().into_response(ctx.wants_json);
    };
    let title = title.clone().unwrap_or_else(|| route.name.clone());
    match (ctx.method.clone(), ctx.path.as_str()) {
        (Method::GET | Method::HEAD, "/") => page(gw, ctx, route, principal, &title, actions).await,
        (Method::GET, "/_quark/state") => state(gw, ctx, route, principal, actions).await,
        (Method::POST, "/_quark/action") => action(gw, req, ctx, route, principal, actions).await,
        (Method::GET, "/_quark/logs") => logs(gw, ctx, route, actions).await,
        _ => pages::not_found_path().into_response(ctx.wants_json),
    }
}

async fn page(
    gw: &Gateway,
    ctx: &Ctx,
    route: &Route,
    principal: &Principal,
    title: &str,
    actions: &[ControlAction],
) -> Response<GatewayBody> {
    let targets = match gw.inner.controls.targets(&route.id).await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(control = %route.id, "the control's targets could not be read: {e}");
            return lookup_failed(ctx);
        }
    };
    if ctx.wants_json {
        return state(gw, ctx, route, principal, actions).await;
    }
    let csrf = gw.csrf_token(ctx, principal);
    let notice = query_notice(gw, ctx)
        .map(|n| {
            format!(
                "<p class=\"notice\" role=\"status\"><span class=\"dot {}\"></span> {}</p>",
                if n.ok { "ok" } else { "fail" },
                esc(&n.m)
            )
        })
        .unwrap_or_default();
    let count = count_line(targets.len());
    let rows: String = targets
        .iter()
        .map(|t| row_html(t, actions, &csrf))
        .collect();
    let who = match (&principal.user, principal.via) {
        (Some(u), _) => format!("Signed in as {}. ", esc(u)),
        (None, Some(Via::Password)) => "Opened with the password. ".to_string(),
        _ => String::new(),
    };
    let content = format!(
        "<p class=\"lead\">{}. <span><span id=\"count\">{count}</span> The state updates by itself.</span></p>{notice}<ul class=\"rows\">{rows}</ul><p class=\"meta\">{who}<a href=\"/_quark/logout\">Sign out</a></p>",
        esc(title.trim_end_matches('.'))
    );
    let script_nonce = nonce();
    let head = "<noscript><meta http-equiv=\"refresh\" content=\"30\"></noscript>";
    let html = document(title, &content, head).replace(
        "</main>",
        &format!("</main><script nonce=\"{script_nonce}\">{SCRIPT}</script>"),
    );
    html_response(html, Some(&script_nonce))
}

/// How many things the page looks after, as the sentence under its title.
fn count_line(targets: usize) -> String {
    match targets {
        0 => "Nothing is on this page any more.".to_string(),
        1 => "One thing you can look after from here.".to_string(),
        n => format!("{n} things you can look after from here."),
    }
}

fn query_notice(gw: &Gateway, ctx: &Ctx) -> Option<Notice> {
    let q = ctx.query.as_deref()?;
    let token = url::form_urlencoded::parse(q.as_bytes())
        .find(|(k, _)| k == "n")
        .map(|(_, v)| v.into_owned())?;
    gw.inner
        .keys
        .verify::<Notice>(Purpose::Notice, &token)
        .filter(|n| n.x >= Utc::now().timestamp() && n.h == ctx.host)
}

async fn state(
    gw: &Gateway,
    ctx: &Ctx,
    route: &Route,
    principal: &Principal,
    actions: &[ControlAction],
) -> Response<GatewayBody> {
    let targets = match gw.inner.controls.targets(&route.id).await {
        Ok(t) => t,
        Err(_) => return lookup_failed(ctx),
    };
    let csrf = gw.csrf_token(ctx, principal);
    let rows: Vec<serde_json::Value> = targets
        .iter()
        .map(|t| {
            let (kind, label, tone) = state_words(t.state);
            let allowed: Vec<&str> = allowed(actions, t.state)
                .into_iter()
                .map(|a| action_word(a).0)
                .collect();
            serde_json::json!({
                "id": t.id,
                "name": t.name,
                "kind": kind.to_ascii_lowercase(),
                "state": match t.state { TargetState::Job(s) => s.as_str(), TargetState::Service(s) => s.as_str() },
                "label": label,
                "tone": tone,
                "detail": t.detail,
                "actions": allowed,
                "html": row_html(t, actions, &csrf),
            })
        })
        .collect();
    json_response(
        StatusCode::OK,
        &serde_json::json!({ "rows": rows, "count": count_line(targets.len()) }),
    )
}

async fn action<B>(
    gw: &Gateway,
    req: Request<B>,
    ctx: &Ctx,
    route: &Route,
    principal: &Principal,
    actions: &[ControlAction],
) -> Response<GatewayBody>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<BoxError>,
{
    // A bearer token is never sent by a browser on its own, so it needs no CSRF check; every
    // other credential is, so the press must provably come from this page.
    let token_auth = principal.via == Some(Via::Token);
    if !token_auth {
        let headers = req.headers();
        let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
        if site.is_some_and(|s| s != "same-origin" && s != "none") {
            return pages::csrf_failed().into_response(ctx.wants_json);
        }
        let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        if origin.is_some_and(|o| o != ctx.origin()) {
            return pages::csrf_failed().into_response(ctx.wants_json);
        }
    }
    let Some(fields) = read_form(req).await else {
        return Reply::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            "That button press could not be read.",
            "Reload the page and press the button again.",
        )
        .into_response(ctx.wants_json);
    };
    if !token_auth {
        let expected = gw.csrf_token(ctx, principal);
        let given = fields.get("csrf").map(String::as_str).unwrap_or("");
        if !tokens_equal(given, &expected) {
            return pages::csrf_failed().into_response(ctx.wants_json);
        }
    }
    let Some(act) = fields.get("action").and_then(|a| parse_action(a)) else {
        return pages::action_not_allowed().into_response(ctx.wants_json);
    };
    let target_id = fields.get("target").cloned().unwrap_or_default();
    let targets = match gw.inner.controls.targets(&route.id).await {
        Ok(t) => t,
        Err(_) => return lookup_failed(ctx),
    };
    let Some(target) = targets.iter().find(|t| t.id == target_id) else {
        return pages::not_on_page().into_response(ctx.wants_json);
    };
    if !(actions.is_empty() || actions.contains(&act)) {
        return pages::action_not_allowed().into_response(ctx.wants_json);
    }
    let actor = Actor {
        user: principal.user.clone(),
        via: principal.via.unwrap_or(Via::Password),
        client_ip: ctx.client.ip,
    };
    // The row to come back to: the one pressed, unless a job that was over runs again as a new
    // one, which takes its place on the page.
    let mut shown = target.id.clone();
    let (message, ok) = if allowed(actions, target.state).contains(&act) {
        match gw
            .inner
            .controls
            .perform(&route.id, &target.id, act, &actor)
            .await
        {
            Ok(pressed) => {
                shown = pressed.target;
                (pressed.message, true)
            }
            Err(e) => (format!("Quark could not do that: {e}"), false),
        }
    } else {
        let (_, label, _) = state_words(target.state);
        (
            format!(
                "{} is {} right now, so it cannot be told to {}.",
                target.name,
                label.to_ascii_lowercase(),
                action_word(act).0
            ),
            false,
        )
    };
    tracing::info!(
        control = %route.id,
        target = %target.id,
        action = action_word(act).0,
        user = actor.user.as_deref().unwrap_or("-"),
        via = actor.via.as_str(),
        ok,
        "control button pressed"
    );
    if ctx.wants_json {
        let status = if ok {
            StatusCode::OK
        } else {
            StatusCode::CONFLICT
        };
        return json_response(
            status,
            &serde_json::json!({ "ok": ok, "message": message, "target": shown }),
        );
    }
    let notice = Notice {
        m: message,
        ok,
        x: Utc::now().timestamp() + 300,
        h: ctx.host.clone(),
    };
    let token = gw.inner.keys.sign(Purpose::Notice, &notice);
    redirect(
        StatusCode::SEE_OTHER,
        &format!("/?n={}#t-{}", url_component(&token), url_component(&shown)),
    )
}

async fn logs(
    gw: &Gateway,
    ctx: &Ctx,
    route: &Route,
    actions: &[ControlAction],
) -> Response<GatewayBody> {
    let q: std::collections::HashMap<String, String> = ctx
        .query
        .as_deref()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    let target_id = q.get("target").cloned().unwrap_or_default();
    let targets = match gw.inner.controls.targets(&route.id).await {
        Ok(t) => t,
        Err(_) => return lookup_failed(ctx),
    };
    let Some(target) = targets.iter().find(|t| t.id == target_id) else {
        return pages::not_found_path().into_response(ctx.wants_json);
    };
    if !allowed(actions, target.state).contains(&ControlAction::Logs) {
        return pages::action_not_allowed().into_response(ctx.wants_json);
    }
    let text = match gw
        .inner
        .controls
        .log_tail(&route.id, &target.id, LOG_LINES)
        .await
    {
        Ok(t) => t,
        Err(_) => return lookup_failed(ctx),
    };
    let body = if text.trim().is_empty() {
        "It has not written anything yet.".to_string()
    } else {
        text
    };
    let content = format!(
        "<p class=\"lead\">{}. <span>The last {LOG_LINES} lines of its log, newest at the bottom.</span></p><pre>{}</pre><div class=\"actions\"><a class=\"btn\" href=\"/\">Back</a><a class=\"btn tint\" href=\"/_quark/logs?target={}\">Reload</a></div>",
        esc(&target.name),
        esc(&body),
        esc(&url_component(&target.id))
    );
    html_response(
        document(&format!("{} log", target.name), &content, ""),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_follow_state_and_the_controls_limits() {
        let running = TargetState::Service(ServiceState::Running);
        assert_eq!(
            allowed(&[], running),
            vec![
                ControlAction::Stop,
                ControlAction::Restart,
                ControlAction::Logs
            ]
        );
        assert_eq!(
            allowed(&[ControlAction::Restart], running),
            vec![ControlAction::Restart]
        );
        assert_eq!(
            allowed(&[], TargetState::Job(JobState::Succeeded)),
            vec![ControlAction::Start, ControlAction::Logs]
        );
        assert_eq!(
            allowed(&[], TargetState::Job(JobState::Queued)),
            vec![ControlAction::Stop]
        );
        assert!(allowed(&[], TargetState::Service(ServiceState::Expired)).is_empty());
    }

    #[test]
    fn rows_escape_names() {
        let t = ControlTarget {
            id: "s-1".into(),
            name: "<b>x</b>".into(),
            state: TargetState::Service(ServiceState::Stopped),
            detail: Some("\"quoted\"".into()),
        };
        let html = row_html(&t, &[], "tok");
        assert!(!html.contains("<b>x"));
        assert!(html.contains("&lt;b&gt;x"));
        assert!(html.contains("value=\"start\""));
    }

    fn target(name: &str, state: TargetState) -> ControlTarget {
        ControlTarget {
            id: "t-1".into(),
            name: name.into(),
            state,
            detail: None,
        }
    }

    #[test]
    fn a_press_that_takes_something_down_carries_what_the_page_asks() {
        let service = row_html(
            &target("demo", TargetState::Service(ServiceState::Running)),
            &[],
            "tok",
        );
        assert!(service.contains(
            "value=\"stop\" data-ask=\"Stop demo?\" data-line=\"Its replicas stop until it is started again.\" data-yes=\"Stop service\""
        ));
        assert!(service.contains(
            "value=\"restart\" data-ask=\"Restart demo?\" data-line=\"Its replicas are replaced with new ones.\" data-yes=\"Restart service\""
        ));

        let queued = row_html(
            &target("train", TargetState::Job(JobState::Queued)),
            &[],
            "tok",
        );
        assert!(
            queued.contains(
                "data-line=\"It leaves the queue and does not run.\" data-yes=\"Stop job\""
            )
        );
        let running = row_html(
            &target("train", TargetState::Job(JobState::Running)),
            &[],
            "tok",
        );
        assert!(running.contains("data-line=\"It stops where it is and does not finish.\""));

        // Starting something asks nothing, and a name with markup stays text in the question.
        let stopped = row_html(
            &target("<i>x", TargetState::Service(ServiceState::Stopped)),
            &[],
            "tok",
        );
        assert!(!stopped.contains("data-ask"));
        let named = row_html(
            &target("<i>x", TargetState::Service(ServiceState::Running)),
            &[],
            "tok",
        );
        assert!(named.contains("data-ask=\"Stop &lt;i&gt;x?\""));
    }

    #[test]
    fn the_page_never_opens_a_dialog_of_the_browsers_own() {
        for native in ["confirm(", "alert(", "prompt("] {
            assert!(!SCRIPT.contains(native), "the script calls {native}");
        }
        // What the dialog shows is set as text, never parsed as markup.
        assert!(!SCRIPT.contains("innerHTML"));
        assert!(SCRIPT.contains("textContent"));
    }

    /// A job run again from somewhere else is a row the page never had, so replacing the rows it
    /// has one by one would leave the old one standing: when the rows differ it draws them all,
    /// and the sentence that counts them.
    #[test]
    fn the_script_draws_the_rows_again_when_they_are_not_the_ones_it_has() {
        assert!(SCRIPT.contains("if(have!==want){"), "{SCRIPT}");
        assert!(SCRIPT.contains("list.removeChild(list.firstChild)"));
        assert!(SCRIPT.contains("li.outerHTML=r.html"));
        assert!(SCRIPT.contains("getElementById('count')"));
        assert!(SCRIPT.contains("if(said)said.remove();"));
    }
}
