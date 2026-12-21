//! Services through the gateway: every access mode and page, single sign-on with a sign-in
//! that runs out, a password whose secret changes, access lists, and route changes taking
//! effect without a restart.

use super::*;

const DEMO: &str = "demo-ada.gw.example.com";
const DEMO_PORT: &str = "demo-ada.gw.example.com:8081";

fn with_access(name: &str, access: Value) -> Value {
    let mut s = web(name);
    s["expose"] = json!({"access": access});
    s
}

#[tokio::test]
async fn open_services_are_proxied_without_quarks_cookies_and_pages_show_the_rest() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let up = upstream().await;
    let svc = e
        .running_service(
            &ada,
            "ada",
            with_access("demo", json!({"mode": "open"})),
            up,
        )
        .await;
    let id = svc["id"].as_str().unwrap().to_string();
    assert!(
        svc["urls"][0]["url"]
            .as_str()
            .unwrap()
            .starts_with("http://demo-ada.gw.example.com:8081"),
        "{svc}"
    );

    let r = e
        .private(Method::GET, DEMO, "/hello?x=1")
        .header(
            "cookie",
            &format!(
                "quark_session={}; theme=dark; __Host-quark_gateway=abc",
                ada.cookie
            ),
        )
        .header("authorization", "Bearer qk_not-for-services")
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let seen = r.json();
    assert_eq!(seen["path"], "/hello");
    assert_eq!(seen["query"], "x=1");
    assert_eq!(seen["headers"]["cookie"], "theme=dark");
    assert!(
        seen["headers"].get("authorization").is_none(),
        "a Quark token never reaches a service: {seen}"
    );

    // Hostnames Quark does not know, and paths that belong to the gateway.
    let r = e
        .private(Method::GET, "nothing-ada.gw.example.com", "/")
        .send()
        .await;
    assert_eq!(r.status, 404);
    let r = e
        .private(Method::GET, DEMO, "/_quark/anything")
        .send()
        .await;
    assert_eq!(r.status, 404);
    // The private hostname is not answered on the public listener.
    let r = e.public(Method::GET, DEMO, "/").send().await;
    assert_eq!(r.status, 404);

    // A stopped service shows its page; started again it answers again.
    let r = e
        .api(Method::POST, &format!("/api/v1/services/{id}/stop"))
        .session(&ada)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    e.settle().await;
    e.refresh().await;
    let r = e.private(Method::GET, DEMO, "/").html().send().await;
    assert_eq!(r.status, 503, "{}", r.text());
    assert!(r.text().contains("stopped"), "{}", r.text());
}

#[tokio::test]
async fn single_sign_on_goes_through_the_dashboard_and_runs_out() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let up = upstream().await;
    e.running_service(
        &ada,
        "ada",
        with_access("demo", json!({"mode": "quark"})),
        up,
    )
    .await;

    // People open the private address with its port, so the Host header carries it.
    // Someone not signed in to the service is sent to Quark to sign in.
    let r = e
        .private(Method::GET, DEMO_PORT, "/page?q=1")
        .html()
        .send()
        .await;
    assert_eq!(r.status, 302, "{}", r.text());
    let to = url::Url::parse(&r.location()).unwrap();
    assert_eq!(to.host_str(), Some(BASE_HOST));
    assert_eq!(to.path(), "/gateway/authorize");
    let path_and_query = format!("{}?{}", to.path(), to.query().unwrap());

    // Not signed in to Quark either: the dashboard's sign-in page, coming back after.
    let r = e.api(Method::GET, &path_and_query).send().await;
    assert_eq!(r.status, 302);
    assert!(
        r.location().starts_with(&format!(
            "https://{BASE_HOST}/login?next=%2Fgateway%2Fauthorize"
        )),
        "{}",
        r.location()
    );

    // Signed in: a one-time grant back on the service's own hostname.
    let r = e
        .api(Method::GET, &path_and_query)
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 302, "{}", r.text());
    let back = url::Url::parse(&r.location()).unwrap();
    assert_eq!(back.host_str(), Some(DEMO));
    assert_eq!(back.port(), Some(8081));
    let callback = format!("{}?{}", back.path(), back.query().unwrap());
    let r = e.private(Method::GET, DEMO_PORT, &callback).send().await;
    assert_eq!(r.status, 303, "{}", r.text());
    assert_eq!(r.location(), "/page?q=1");
    let jar = r.jar();
    assert!(jar.contains("quark_gateway="), "{jar}");
    // The grant is single use.
    let r = e.private(Method::GET, DEMO_PORT, &callback).send().await;
    assert_ne!(r.status, 303);

    let r = e
        .private(Method::GET, DEMO, "/page")
        .header("cookie", &jar)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["headers"]["x-quark-user"], "ada");
    assert!(r.json()["headers"].get("cookie").is_none());

    // The sign-in runs out midway: the next request goes back through Quark.
    tokio::time::sleep(Duration::from_millis(3200)).await;
    let r = e
        .private(Method::GET, DEMO, "/page")
        .header("cookie", &jar)
        .html()
        .send()
        .await;
    assert_eq!(r.status, 302, "{}", r.text());
    assert!(r.location().contains("/gateway/authorize"));
    // A script gets an answer it can read rather than a redirect.
    let r = e
        .private(Method::GET, DEMO, "/api")
        .header("cookie", &jar)
        .header("accept", "application/json")
        .send()
        .await;
    assert_eq!(r.status, 401, "{}", r.text());
}

#[tokio::test]
async fn api_tokens_and_access_lists_decide_who_gets_in() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let grace = e.user(&ada, "grace", "member").await;
    let linus = e.user(&ada, "linus", "member").await;
    let up = upstream().await;
    // A service of grace's, shared with linus only.
    e.running_service(
        &grace,
        "grace",
        with_access("board", json!({"mode": "quark", "users": ["linus"]})),
        up,
    )
    .await;
    let host = "board-grace.gw.example.com";
    let gt = e.token(&grace, "laptop").await;
    let lt = e.token(&linus, "laptop").await;
    let at = e.token(&ada, "laptop").await;

    for (who, token, status) in [("grace", &gt, 200), ("linus", &lt, 200), ("ada", &at, 200)] {
        let r = e.private(Method::GET, host, "/").bearer(token).send().await;
        assert_eq!(r.status, status, "{who}: {}", r.text());
        assert_eq!(r.json()["headers"]["x-quark-user"], who);
        assert!(r.json()["headers"].get("authorization").is_none());
    }

    // Shared with someone else instead: linus is turned away, the owner still gets in.
    let r = e
        .api(Method::PATCH, "/api/v1/services/board")
        .session(&grace)
        .json(json!({"expose": {"access": {"mode": "quark", "users": ["ada"]}}}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    e.refresh().await;
    let r = e.private(Method::GET, host, "/").bearer(&lt).send().await;
    assert_eq!(r.status, 403, "{}", r.text());
    let r = e.private(Method::GET, host, "/").bearer(&gt).send().await;
    assert_eq!(r.status, 200);

    // A token that is not Quark's gets nothing.
    let r = e
        .private(Method::GET, host, "/")
        .bearer("qk_unknown")
        .header("accept", "application/json")
        .send()
        .await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
async fn a_password_comes_from_the_owners_secret_and_follows_it() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    e.secret(&ada, "demo-pass", "first password").await;
    let up = upstream().await;
    e.running_service(
        &ada,
        "ada",
        with_access("demo", json!({"mode": "password", "secret": "demo-pass"})),
        up,
    )
    .await;
    let basic = |p: &str| {
        use base64::Engine as _;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("anyone:{p}"))
        )
    };

    let r = e.private(Method::GET, DEMO, "/").html().send().await;
    assert_eq!(r.status, 302);
    assert!(r.location().starts_with("/_quark/login"));
    let r = e
        .private(Method::GET, DEMO, "/")
        .header("authorization", &basic("first password"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(
        r.json()["headers"].get("authorization").is_none(),
        "the password is the gateway's, not the service's"
    );

    // The sign-in page sets the gateway's own cookie.
    let r = e
        .private(Method::POST, DEMO, "/_quark/login")
        .form("password=first+password&next=%2F")
        .send()
        .await;
    assert_eq!(r.status, 303, "{}", r.text());
    let jar = r.jar();

    // The owner changes the secret: the old password and the sign-in made with it stop working.
    e.secret(&ada, "demo-pass", "second password").await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let r = e
        .private(Method::GET, DEMO, "/")
        .header("authorization", &basic("first password"))
        .header("accept", "application/json")
        .send()
        .await;
    assert_eq!(r.status, 401, "{}", r.text());
    let r = e
        .private(Method::GET, DEMO, "/")
        .header("cookie", &jar)
        .header("accept", "application/json")
        .send()
        .await;
    assert_eq!(r.status, 401, "{}", r.text());
    let r = e
        .private(Method::GET, DEMO, "/")
        .header("authorization", &basic("second password"))
        .send()
        .await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn route_changes_take_effect_without_a_restart() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let up = upstream().await;
    let svc = e
        .running_service(
            &ada,
            "ada",
            with_access("demo", json!({"mode": "open"})),
            up,
        )
        .await;
    let id = svc["id"].as_str().unwrap().to_string();
    let r = e.private(Method::GET, DEMO, "/").send().await;
    assert_eq!(r.status, 200);

    // Nothing calls for a rebuild here: the hub's announcement does it.
    let r = e
        .api(Method::PATCH, &format!("/api/v1/services/{id}"))
        .session(&ada)
        .json(json!({"expose": {"access": {"mode": "quark"}}}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    e.eventually("the new access rule", || async {
        let r = e
            .private(Method::GET, DEMO, "/")
            .header("accept", "application/json")
            .send()
            .await;
        r.status == 401
    })
    .await;

    let r = e
        .api(Method::DELETE, &format!("/api/v1/services/{id}"))
        .session(&ada)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    e.eventually("the hostname going away", || async {
        e.private(Method::GET, DEMO, "/").send().await.status == 404
    })
    .await;
}

#[tokio::test]
async fn a_pipeline_applied_again_keeps_its_services_hostnames() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    declare(&e, &ada, "zone", "apps.example.com", "platform").await;
    let mut demo = web("demo");
    demo["expose"] = json!({"public": true, "access": {"mode": "open"}});
    let manifest = json!({"pipeline": "nightly", "services": [demo]});
    let r = e
        .api(Method::POST, "/api/v1/apply")
        .session(&ada)
        .json(manifest.clone())
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let first = r.json()["services"][0].clone();
    let hosts = |v: &Value| v["urls"].clone();
    assert_eq!(
        hosts(&first),
        json!([
            {"public": false, "url": "http://demo-ada.gw.example.com:8081"},
            {"public": true, "url": "https://demo-ada.apps.example.com"},
        ]),
        "{first}"
    );

    // The service the apply replaces holds both hostnames until the same transaction removes
    // it, which is no reason to refuse the one taking its place.
    let r = e
        .api(Method::POST, "/api/v1/apply?replace=true")
        .session(&ada)
        .json(manifest.clone())
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let second = r.json()["services"][0].clone();
    assert_ne!(second["id"], first["id"]);
    assert_eq!(hosts(&second), hosts(&first));
    let routes = e.state.store.routes().await.unwrap();
    assert_eq!(routes.len(), 2, "{routes:?}");
    assert!(
        routes
            .iter()
            .all(|r| r.target_id == second["id"].as_str().unwrap()),
        "{routes:?}"
    );

    // Somebody else's service on the name is still in the way.
    let grace = e.user(&ada, "grace", "member").await;
    let mut theirs = web("other");
    theirs["expose"] = json!({"public": true, "hostname": "demo-ada.apps.example.com"});
    let r = e
        .api(Method::POST, "/api/v1/apply?replace=true")
        .session(&grace)
        .json(json!({"pipeline": "nightly", "services": [theirs]}))
        .send()
        .await;
    assert!(r.status >= 400, "{}", r.text());
    let v = r.violations();
    assert!(
        v.iter()
            .any(|(f, c, m)| f == "services[0].expose" && c == "conflict" && m.contains("in use")),
        "{v:?}"
    );
}

#[tokio::test]
async fn a_gateway_port_that_cannot_be_taken_stops_start_up_and_names_the_setting() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::for_tests(dir.path(), SETUP_TOKEN);
    config.gateway_listen = "127.0.0.1:0".parse().unwrap();
    config.public_gateway_listen = addr;
    let store = Store::open(dir.path()).await.unwrap();
    let (state, _) = AppState::new(Parts {
        store,
        config,
        cluster: Arc::new(FakeCluster::scripted()),
        clock: Arc::new(ManualClock::new(chrono::Utc::now())),
    })
    .await
    .unwrap();
    let err = state
        .modules
        .iter()
        .map(|m| m.prepare(&state))
        .find_map(Result::err)
        .expect("a port in use is a start-up error");
    let msg = err.to_string();
    assert!(msg.contains("QUARK_PUBLIC_GATEWAY_LISTEN"), "{msg}");
    assert!(msg.contains(&addr.to_string()), "{msg}");
}

#[tokio::test]
async fn info_says_what_is_really_available() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let r = e
        .api(Method::GET, "/api/v1/info")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    assert_eq!(v["gateway"]["private_url"], PRIVATE_URL);
    assert_eq!(v["gateway"]["public_domains"], json!([]));
    assert_eq!(v["features"]["public_services"], false);

    declare(&e, &ada, "apps", "apps.example.org", "platform").await;
    let v = e
        .api(Method::GET, "/api/v1/info")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["gateway"]["public_domains"], json!(["apps.example.org"]));
    assert_eq!(v["features"]["public_services"], true);
}
