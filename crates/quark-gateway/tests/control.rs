//! Control pages: rendering, buttons with CSRF protection, the actions a control allows, logs,
//! and who pressed what.

mod common;

use common::*;
use http::{Request, StatusCode};
use quark_gateway::memory::Performed;
use quark_gateway::*;
use quark_model::job::JobState;
use quark_model::service::{Access, ControlAction, ServiceState};

const HOST: &str = "train-control-ada.example.com";

fn setup(h: &Harness, access: Access, actions: Vec<ControlAction>) {
    h.routes.insert(
        HOST,
        Route {
            id: "c-train".into(),
            name: "train-control".into(),
            owner: "ada".into(),
            published: false,
            access,
            expires_at: None,
            target: RouteTarget::Control {
                title: Some("Nightly training".into()),
                actions,
            },
        },
    );
    h.secrets.set("ada", "control-password", "let me in");
    h.controls.set_targets(
        "c-train",
        vec![
            ControlTarget {
                id: "j-train".into(),
                name: "train".into(),
                state: TargetState::Job(JobState::Running),
                detail: Some("attempt 2".into()),
            },
            ControlTarget {
                id: "s-board".into(),
                name: "board".into(),
                state: TargetState::Service(ServiceState::Stopped),
                detail: None,
            },
        ],
    );
    h.controls
        .set_log("j-train", "step 1 <ok>\nstep 2 & done\n");
}

async fn sign_in(h: &Harness) -> String {
    let form = "password=let+me+in&next=%2F";
    let resp = send(
        h.private,
        Request::builder()
            .method("POST")
            .uri("/_quark/login")
            .header("host", HOST)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body(form))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    cookie(resp.headers())
}

fn csrf_of(page: &str) -> String {
    let marker = "name=\"csrf\" value=\"";
    let start = page.find(marker).expect("a csrf field") + marker.len();
    page[start..].split('"').next().unwrap().to_string()
}

fn press(jar: &str, form: &str) -> Request<GatewayBody> {
    Request::builder()
        .method("POST")
        .uri("/_quark/action")
        .header("host", HOST)
        .header("cookie", jar)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("origin", format!("http://{HOST}"))
        .header("sec-fetch-site", "same-origin")
        .body(body(form.to_string()))
        .unwrap()
}

#[tokio::test]
async fn the_page_shows_targets_and_works_without_javascript() {
    let h = harness().await;
    setup(
        &h,
        Access::Password {
            secret: "control-password".into(),
        },
        vec![],
    );

    // Access is required like on any route.
    let resp = send(h.private, html(get(HOST, "/")).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::FOUND);

    let jar = sign_in(&h).await;
    let resp = send(
        h.private,
        html(get(HOST, "/"))
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let csp = resp.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_string();
    let page = text(resp).await;
    assert!(page.contains("Nightly training."));
    assert!(page.contains("train") && page.contains("Job · Running · attempt 2"));
    assert!(page.contains("Service · Stopped"));
    // Buttons are plain form posts: the running job can be stopped, the stopped service started.
    assert!(page.contains("<form method=\"post\" action=\"/_quark/action\">"));
    assert!(page.contains("value=\"stop\""));
    assert!(page.contains("value=\"start\""));
    assert!(page.contains("<noscript><meta http-equiv=\"refresh\""));
    assert!(page.contains("Opened with the password."));
    // The one script is allowed by its nonce and nothing else is.
    let nonce = csp
        .split("'nonce-")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap();
    assert!(page.contains(&format!("<script nonce=\"{nonce}\">")));
    assert!(!csp.contains("unsafe-inline'; script") && csp.contains("frame-ancestors 'none'"));
}

#[tokio::test]
async fn pressing_a_button_acts_and_records_who() {
    let h = harness().await;
    setup(
        &h,
        Access::Password {
            secret: "control-password".into(),
        },
        vec![],
    );
    let jar = sign_in(&h).await;
    let page = text(
        send(
            h.private,
            html(get(HOST, "/"))
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    let csrf = csrf_of(&page);

    let resp = send(
        h.private,
        press(&jar, &format!("csrf={csrf}&target=j-train&action=stop")),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let back = location(&resp);
    assert!(back.starts_with("/?n="), "{back}");
    assert_eq!(
        h.controls.performed(),
        vec![Performed {
            control_id: "c-train".into(),
            target_id: "j-train".into(),
            action: ControlAction::Stop,
            actor: Actor {
                user: None,
                via: Via::Password,
                client_ip: "127.0.0.1".parse().unwrap()
            },
        }]
    );

    // The page says what happened and shows the new state.
    let page = text(
        send(
            h.private,
            html(get(HOST, &back))
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    assert!(page.contains("Stopping train."), "{page}");
    assert!(page.contains("Job · Stopped"));

    // The state endpoint serves the same rows for the refresh script.
    let state = json(
        send(
            h.private,
            get(HOST, "/_quark/state")
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    assert_eq!(state["rows"][0]["state"], "cancelled");
    assert_eq!(
        state["rows"][0]["actions"],
        serde_json::json!(["start", "logs"])
    );
    assert!(
        state["rows"][1]["html"]
            .as_str()
            .unwrap()
            .contains("id=\"t-s-board\"")
    );

    // A refusal from the server is shown, not hidden.
    h.controls
        .refuse_with(Some("the owner has used this week's compute units"));
    let resp = send(
        h.private,
        press(&jar, &format!("csrf={csrf}&target=s-board&action=start")),
    )
    .await;
    let page = text(
        send(
            h.private,
            html(get(HOST, &location(&resp)))
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    assert!(
        page.contains("Quark could not do that: the owner has used this week&#39;s compute units"),
        "{page}"
    );
}

/// A job that is over starts again as a new job, and that one takes the old one's place: the
/// press comes back to its row, and Stop reaches it.
#[tokio::test]
async fn a_job_started_again_is_the_one_the_page_shows() {
    let h = harness().await;
    setup(
        &h,
        Access::Password {
            secret: "control-password".into(),
        },
        vec![],
    );
    h.controls.set_targets(
        "c-train",
        vec![
            ControlTarget {
                id: "j-train".into(),
                name: "train".into(),
                state: TargetState::Job(JobState::Succeeded),
                detail: Some("exit code 0".into()),
            },
            ControlTarget {
                id: "s-board".into(),
                name: "board".into(),
                state: TargetState::Service(ServiceState::Running),
                detail: None,
            },
        ],
    );
    let jar = sign_in(&h).await;
    let open = |path: String| {
        let jar = jar.clone();
        async move {
            text(
                send(
                    h.private,
                    html(get(HOST, &path))
                        .header("cookie", &jar)
                        .body(body(""))
                        .unwrap(),
                )
                .await,
            )
            .await
        }
    };
    let page = open("/".into()).await;
    let csrf = csrf_of(&page);
    assert!(page.contains("id=\"t-j-train\""), "{page}");
    assert!(
        page.contains("<span id=\"count\">2 things you can look after from here.</span>"),
        "{page}"
    );

    // Without JavaScript the press is a form post, and the page it comes back to is at the row
    // of the job that runs now.
    let resp = send(
        h.private,
        press(&jar, &format!("csrf={csrf}&target=j-train&action=start")),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let back = location(&resp);
    assert!(back.ends_with("#t-j-train-again"), "{back}");
    let page = open(back).await;
    assert!(page.contains("Starting train."), "{page}");
    assert!(page.contains("id=\"t-j-train-again\""), "{page}");
    assert!(!page.contains("id=\"t-j-train\""), "{page}");
    assert!(page.contains("Job · Waiting to start"), "{page}");
    assert!(
        page.contains("name=\"target\" value=\"j-train-again\""),
        "{page}"
    );

    // The rows the script asks for are the same ones, with the sentence that counts them.
    let state = json(
        send(
            h.private,
            get(HOST, "/_quark/state")
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    assert_eq!(state["rows"][0]["id"], "j-train-again");
    // It waits in the queue, where there is nothing to read yet.
    assert_eq!(state["rows"][0]["actions"], serde_json::json!(["stop"]));
    assert_eq!(state["count"], "2 things you can look after from here.");

    // The run can be stopped from the page that started it. The old job is not on it any more.
    let resp = send(
        h.private,
        press(
            &jar,
            &format!("csrf={csrf}&target=j-train-again&action=stop"),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert!(
        location(&resp).ends_with("#t-j-train-again"),
        "{}",
        location(&resp)
    );
    let resp = send(
        h.private,
        press(&jar, &format!("csrf={csrf}&target=j-train&action=stop")),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let refusal = text(resp).await;
    assert!(refusal.contains("That is not on this page."), "{refusal}");
    assert!(refusal.contains("href=\"/\">Back</a>"), "{refusal}");
    let pressed: Vec<(String, ControlAction)> = h
        .controls
        .performed()
        .into_iter()
        .map(|p| (p.target_id, p.action))
        .collect();
    assert_eq!(
        pressed,
        [
            ("j-train".to_string(), ControlAction::Start),
            ("j-train-again".to_string(), ControlAction::Stop),
        ]
    );

    // An agent is told which job it started.
    let mut again = press(
        &jar,
        &format!("csrf={csrf}&target=j-train-again&action=start"),
    );
    again
        .headers_mut()
        .insert("accept", "application/json".parse().unwrap());
    let resp = send(h.private, again).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let answer = json(resp).await;
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["message"], "Starting train.");
    assert_eq!(answer["target"], "j-train-again-again");

    // A press that changes nothing about which target it is answers with the one pressed.
    let mut stop = press(&jar, &format!("csrf={csrf}&target=s-board&action=stop"));
    stop.headers_mut()
        .insert("accept", "application/json".parse().unwrap());
    let answer = json(send(h.private, stop).await).await;
    assert_eq!(answer["target"], "s-board");
}

#[tokio::test]
async fn cross_site_presses_are_refused() {
    let h = harness().await;
    setup(
        &h,
        Access::Password {
            secret: "control-password".into(),
        },
        vec![],
    );
    let jar = sign_in(&h).await;
    let page = text(
        send(
            h.private,
            html(get(HOST, "/"))
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    let csrf = csrf_of(&page);

    // No token, a wrong token, another site's origin, a cross-site fetch.
    let missing = send(h.private, press(&jar, "target=j-train&action=stop")).await;
    assert_eq!(missing.status(), StatusCode::FORBIDDEN);
    let wrong = send(
        h.private,
        press(&jar, "csrf=AAAA&target=j-train&action=stop"),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::FORBIDDEN);
    let mut evil = press(&jar, &format!("csrf={csrf}&target=j-train&action=stop"));
    evil.headers_mut()
        .insert("origin", "https://evil.example".parse().unwrap());
    assert_eq!(send(h.private, evil).await.status(), StatusCode::FORBIDDEN);
    let mut cross = press(&jar, &format!("csrf={csrf}&target=j-train&action=stop"));
    cross
        .headers_mut()
        .insert("sec-fetch-site", "cross-site".parse().unwrap());
    assert_eq!(send(h.private, cross).await.status(), StatusCode::FORBIDDEN);
    // A token from another sign-in does not fit this one.
    let other_jar = sign_in(&h).await;
    let other = send(
        h.private,
        press(
            &other_jar,
            &format!("csrf={csrf}&target=j-train&action=stop"),
        ),
    )
    .await;
    assert_eq!(other.status(), StatusCode::FORBIDDEN);

    assert!(h.controls.performed().is_empty());
}

#[tokio::test]
async fn only_the_actions_the_control_allows_are_offered_or_accepted() {
    let h = harness().await;
    setup(
        &h,
        Access::Password {
            secret: "control-password".into(),
        },
        vec![ControlAction::Start, ControlAction::Logs],
    );
    let jar = sign_in(&h).await;
    let page = text(
        send(
            h.private,
            html(get(HOST, "/"))
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    assert!(!page.contains("value=\"stop\""), "stop is not offered");
    assert!(page.contains("value=\"start\""));
    let csrf = csrf_of(&page);
    let resp = send(
        h.private,
        press(&jar, &format!("csrf={csrf}&target=j-train&action=stop")),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    // Targets that are not on the page cannot be acted on.
    let resp = send(
        h.private,
        press(
            &jar,
            &format!("csrf={csrf}&target=j-somebody-else&action=start"),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    // An action that does not fit the state is explained, not performed.
    let resp = send(
        h.private,
        press(&jar, &format!("csrf={csrf}&target=j-train&action=start")),
    )
    .await;
    let page = text(
        send(
            h.private,
            html(get(HOST, &location(&resp)))
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await,
    )
    .await;
    assert!(
        page.contains("train is running right now, so it cannot be told to start."),
        "{page}"
    );
    assert!(h.controls.performed().is_empty());
}

#[tokio::test]
async fn the_log_tail_is_shown_escaped() {
    let h = harness().await;
    setup(
        &h,
        Access::Password {
            secret: "control-password".into(),
        },
        vec![],
    );
    let jar = sign_in(&h).await;
    let resp = send(
        h.private,
        html(get(HOST, "/_quark/logs?target=j-train"))
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page = text(resp).await;
    assert!(
        page.contains("step 1 &lt;ok&gt;\nstep 2 &amp; done"),
        "{page}"
    );
    // A stopped service has logs too; an unknown target is a 404.
    let resp = send(
        h.private,
        html(get(HOST, "/_quark/logs?target=nope"))
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn quark_users_and_agents_use_controls_too() {
    let h = harness().await;
    setup(
        &h,
        Access::Quark {
            users: vec!["grace".into()],
        },
        vec![],
    );
    h.identity.add_token("qk_grace", "grace");
    // An agent with a token presses a button with no page and no CSRF token: a bearer token is
    // never sent by a browser on its own.
    let resp = send(
        h.private,
        Request::builder()
            .method("POST")
            .uri("/_quark/action")
            .header("host", HOST)
            .header("authorization", "Bearer qk_grace")
            .header("accept", "application/json")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body("target=s-board&action=start"))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let answer = json(resp).await;
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["message"], "Starting board.");
    let p = &h.controls.performed()[0];
    assert_eq!(p.actor.user.as_deref(), Some("grace"));
    assert_eq!(p.actor.via, Via::Token);

    // A browser without a sign-in goes through single sign-on.
    let resp = send(h.private, html(get(HOST, "/")).body(body("")).unwrap()).await;
    assert!(location(&resp).starts_with(&format!("{BASE_URL}/gateway/authorize?return=")));
}
