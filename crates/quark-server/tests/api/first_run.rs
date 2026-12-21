//! The first run: setup required, the setup token, the first admin.

use quark_model::AuditOutcome;
use serde_json::json;

use crate::{PASSWORD, SETUP_TOKEN, Server};

#[tokio::test]
async fn the_whole_first_run() {
    let s = Server::start().await;

    let info = s.get("/api/v1/info").send().await;
    assert_eq!(info.status, 200);
    let v = info.json();
    assert_eq!(v["name"], "quark");
    assert_eq!(v["setup_required"], true);
    assert_eq!(v["features"]["metrics"], false);
    // Where images go and how services are reached are for people who are signed in.
    assert_eq!(v["registry"]["push_host"], "");
    assert_eq!(v["registry"]["pull_host"], "");
    assert_eq!(v["gateway"]["private_url"], "");

    // Nothing to sign in to yet.
    let r = s.login("ada", PASSWORD).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.code(), "setup_required");
    assert_eq!(s.get("/api/v1/auth/me").send().await.status, 401);

    // A wrong token is refused and recorded.
    let r = s
        .post("/api/v1/auth/setup")
        .json(
            json!({"setup_token": "not-the-token-at-all", "username": "ada", "password": PASSWORD}),
        )
        .send()
        .await;
    assert_eq!(r.status, 401);
    assert_eq!(r.code(), "unauthenticated");
    let e = s.last_audit("auth.setup").await;
    assert_eq!(e.outcome, AuditOutcome::Denied);
    assert_eq!(e.actor, "anonymous");

    // Bad fields are listed one by one.
    let r = s
        .post("/api/v1/auth/setup")
        .json(json!({"setup_token": SETUP_TOKEN, "username": "Admin", "email": "nope", "password": "short"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(r.code(), "validation_failed");
    let fields: Vec<String> = r.json()["error"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["field"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(fields, ["username", "email", "password"]);

    // The real thing.
    let r = s
        .post("/api/v1/auth/setup")
        .header("x-quark-agent", "claude-code")
        .json(json!({"setup_token": SETUP_TOKEN, "username": "ada", "email": "ada@example.com", "display_name": "Ada", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let me = r.json();
    assert_eq!(me["user"]["username"], "ada");
    assert_eq!(me["user"]["role"], "admin");
    assert_eq!(me["user"]["display_name"], "Ada");
    assert_eq!(me["user"]["policy"]["native_runtime"], true);
    assert!(
        me["usage"]["week"]["limit"].is_null(),
        "admins are unlimited by default"
    );
    let cookies = r.set_cookies();
    let session_cookie = cookies
        .iter()
        .find(|c| c.starts_with("quark_session="))
        .unwrap();
    assert!(session_cookie.contains("HttpOnly"));
    assert!(session_cookie.contains("SameSite=Lax"));
    assert!(
        !session_cookie.contains("Secure"),
        "the base URL is plain HTTP"
    );
    let csrf_cookie = cookies
        .iter()
        .find(|c| c.starts_with("quark_csrf="))
        .unwrap();
    assert!(!csrf_cookie.contains("HttpOnly"), "the dashboard reads it");
    let ada = r.session();

    let r = s.get("/api/v1/auth/me").session(&ada).send().await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["user"]["username"], "ada");
    assert!(r.json().get("token").is_none());

    assert_eq!(
        s.get("/api/v1/info").send().await.json()["setup_required"],
        false
    );

    // The token is spent.
    let r = s
        .post("/api/v1/auth/setup")
        .json(json!({"setup_token": SETUP_TOKEN, "username": "grace", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert_eq!(r.code(), "conflict");
    assert_eq!(
        s.state
            .store
            .kv_get(quark_server::auth::setup::SETUP_TOKEN_KEY)
            .await
            .unwrap(),
        None
    );

    let e = s.last_audit("auth.setup").await;
    assert_eq!(e.outcome, AuditOutcome::Ok);
    assert_eq!(e.actor, "ada");
    assert_eq!(e.agent.as_deref(), Some("claude-code"));
    assert_eq!(e.ip.as_deref(), Some("127.0.0.1"));

    // And the admin can sign in normally.
    let r = s.login("ada", PASSWORD).await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn a_generated_setup_token_works_and_is_only_stored_hashed() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = quark_server::Config::for_tests(dir.path(), SETUP_TOKEN);
    config.setup_token = None;
    let store = quark_store::Store::open(dir.path()).await.unwrap();
    let (state, startup) = quark_server::AppState::new(quark_server::state::Parts {
        store,
        config,
        cluster: std::sync::Arc::new(quark_server::cluster::FakeCluster::default()),
        clock: std::sync::Arc::new(quark_server::clock::SystemClock),
    })
    .await
    .unwrap();
    let token = startup.generated_setup_token.expect("a generated token");
    assert!(token.len() >= 40);
    let stored = state
        .store
        .kv_get(quark_server::auth::setup::SETUP_TOKEN_KEY)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(stored, token);
    assert!(
        quark_server::auth::setup::check(&state, &token)
            .await
            .unwrap()
    );
    assert!(
        !quark_server::auth::setup::check(&state, "guess")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn setup_guesses_are_rate_limited() {
    let s = Server::start().await;
    let mut last = 0;
    for _ in 0..40 {
        let r = s
            .post("/api/v1/auth/setup")
            .json(json!({"setup_token": "wrong-wrong-wrong-wrong", "username": "ada", "password": PASSWORD}))
            .send()
            .await;
        last = r.status;
        if r.status == 429 {
            assert!(r.header("retry-after").is_some());
            break;
        }
    }
    assert_eq!(last, 429);
}

#[tokio::test]
async fn cookies_are_bound_to_the_host_behind_https() {
    let s =
        Server::start_with(|c| c.base_url = url::Url::parse("https://quark.example.com").unwrap())
            .await;
    // Asked for at the address it is served on over HTTPS, the cookies are that host's alone.
    let r = s
        .post("/api/v1/auth/setup")
        .header("host", "quark.example.com")
        .json(json!({"setup_token": SETUP_TOKEN, "username": "ada", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    let cookies = r.set_cookies();
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    for c in &cookies {
        assert!(c.starts_with("__Host-quark_"), "{c}");
        assert!(c.contains("; Secure"), "{c}");
    }
    // Through a side door over plain HTTP, such as a node port, a browser would keep neither
    // the prefix nor `Secure`, so the plain names are used and signing in works there too.
    let r = s.login("ada", PASSWORD).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let cookies = r.set_cookies();
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    for c in &cookies {
        assert!(c.starts_with("quark_"), "{c}");
        assert!(!c.contains("Secure"), "{c}");
    }
    let me = s.get("/api/v1/auth/me").session(&r.session()).send().await;
    assert_eq!(me.status, 200, "{}", me.text());
    assert_eq!(
        s.get("/api/v1/info").send().await.json()["base_url"],
        "https://quark.example.com"
    );
}

#[tokio::test]
async fn a_different_master_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let start = |key: [u8; 32]| {
        let dir = dir.path().to_path_buf();
        async move {
            let mut config = quark_server::Config::for_tests(&dir, SETUP_TOKEN);
            config.master_key = quark_server::config::MasterKey(key);
            let store = quark_store::Store::open(&dir).await.unwrap();
            let r = quark_server::AppState::new(quark_server::state::Parts {
                store: store.clone(),
                config,
                cluster: std::sync::Arc::new(quark_server::cluster::FakeCluster::default()),
                clock: std::sync::Arc::new(quark_server::clock::SystemClock),
            })
            .await
            .map(|_| ());
            store.close().await;
            r
        }
    };
    start([1; 32]).await.unwrap();
    start([1; 32]).await.unwrap();
    let e = start([2; 32]).await.unwrap_err();
    assert!(e.to_string().contains("QUARK_MASTER_KEY"), "{e}");
}
