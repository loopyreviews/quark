//! A tenant's service and the dashboard share a site: what keeps a page on one from using the
//! other's credentials. Each test is a claim made in `docs/architecture.md`.

use super::*;

const DEMO: &str = "demo-ada.gw.example.com:8081";
const OTHER: &str = "other-ada.gw.example.com:8081";

fn signed_in_only(name: &str) -> Value {
    let mut s = web(name);
    s["expose"] = json!({"access": {"mode": "quark"}});
    s
}

/// Signs `who` in to the service on `host` through Quark and returns the gateway's cookie.
async fn gateway_sign_in(e: &Edge, who: &Session, host: &str) -> String {
    let r = e.private(Method::GET, host, "/").html().send().await;
    assert_eq!(r.status, 302, "{}", r.text());
    let to = url::Url::parse(&r.location()).unwrap();
    let r = e
        .api(
            Method::GET,
            &format!("{}?{}", to.path(), to.query().unwrap()),
        )
        .session(who)
        .send()
        .await;
    assert_eq!(r.status, 302, "{}", r.text());
    let back = url::Url::parse(&r.location()).unwrap();
    let r = e
        .private(
            Method::GET,
            host,
            &format!("{}?{}", back.path(), back.query().unwrap()),
        )
        .send()
        .await;
    assert_eq!(r.status, 303, "{}", r.text());
    r.jar()
}

#[tokio::test]
async fn a_gateway_sign_in_opens_only_its_own_host() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let up = upstream().await;
    e.running_service(&ada, "ada", signed_in_only("demo"), up)
        .await;
    e.running_service(&ada, "ada", signed_in_only("other"), up)
        .await;
    let jar = gateway_sign_in(&e, &ada, DEMO).await;
    let r = e
        .private(Method::GET, DEMO, "/")
        .header("cookie", &jar)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());

    // The browser sends a cookie a sibling host set for the parent domain to every host under
    // it. The grant names its host, so on another service it is no sign-in at all.
    let r = e
        .private(Method::GET, OTHER, "/")
        .header("cookie", &jar)
        .html()
        .send()
        .await;
    assert_eq!(r.status, 302, "{}", r.text());

    // A cookie a sibling page tossed in beside the real one is skipped, not believed, and does
    // not shadow the real one.
    let r = e
        .private(Method::GET, DEMO, "/")
        .header("cookie", &format!("quark_gateway=forged; {jar}"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["headers"]["x-quark-user"], "ada");
}

#[tokio::test]
async fn a_sibling_page_cannot_make_dashboard_requests() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    // SameSite=Lax lets the browser attach the session to a form a sibling host posts, since
    // both are the same site. What it cannot attach is the CSRF header, which needs the
    // dashboard's own script to read the dashboard's own cookie.
    let r = e
        .api(Method::POST, "/api/v1/tokens")
        .header(
            "cookie",
            &format!("quark_session={}; quark_csrf={}", ada.cookie, ada.csrf),
        )
        .header("origin", "https://demo-ada.example.com")
        .header("sec-fetch-site", "same-site")
        .json(json!({"name": "stolen"}))
        .send()
        .await;
    assert_eq!(r.status, 403, "{}", r.text());
    let r = e
        .api(Method::GET, "/api/v1/tokens")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(!r.text().contains("stolen"), "{}", r.text());
}

#[tokio::test]
async fn a_service_never_sees_or_sets_quarks_cookies() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let mut open = web("demo");
    open["expose"] = json!({"access": {"mode": "open"}});
    e.running_service(&ada, "ada", open, upstream().await).await;
    // Cookies the browser sends to every host of the site: the dashboard's and the gateway's
    // are taken out, the service's own stay.
    let r = e
        .private(Method::GET, DEMO, "/")
        .header(
            "cookie",
            &format!(
                "quark_session={}; quark_csrf={}; __Host-quark_gateway=x; theme=dark",
                ada.cookie, ada.csrf
            ),
        )
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["headers"]["cookie"], "theme=dark", "{}", r.text());

    // And a service's response cannot set them.
    let r = e
        .private(
            Method::GET,
            DEMO,
            "/set-cookie?c=quark_session,__Host-quark_gateway,quark_csrf,theme",
        )
        .send()
        .await;
    let set: Vec<String> = r
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert_eq!(set.len(), 1, "{set:?}");
    assert!(set[0].starts_with("theme="), "{set:?}");
}

#[tokio::test]
async fn another_origin_cannot_send_the_csrf_header() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    // A page on another port of the dashboard's host can read quark_csrf, since browsers do not
    // keep cookies apart by port. Sending it needs a custom header, which a browser sends to
    // another origin only after a preflight the API never grants.
    for origin in [
        "http://quark.example.com:31000",
        "https://demo-ada.example.com",
    ] {
        let r = e
            .api(Method::OPTIONS, "/api/v1/tokens")
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header(
                "access-control-request-headers",
                "x-quark-csrf, content-type",
            )
            .send()
            .await;
        assert!(
            r.header("access-control-allow-origin").is_none()
                && r.header("access-control-allow-headers").is_none(),
            "{origin}: {:?}",
            r.headers
        );
        let r = e
            .api(Method::GET, "/api/v1/auth/me")
            .session(&ada)
            .header("origin", origin)
            .send()
            .await;
        assert_eq!(r.status, 200);
        assert!(
            r.header("access-control-allow-origin").is_none(),
            "{origin}"
        );
    }
}

#[tokio::test]
async fn over_https_the_dashboard_s_session_is_bound_to_its_host() {
    let e = Edge::start_with(|c| {
        c.gateway.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
    })
    .await;
    // Set up straight at the API listener: a plain-HTTP side door, so the plain names.
    let ada = e.setup().await;
    declare(&e, &ada, "zone", "example.com", "platform").await;
    e.refresh().await;

    // Signing in at the dashboard's address over HTTPS sets cookies only its own host can set.
    let r = e
        .public(Method::POST, BASE_HOST, "/api/v1/auth/login")
        .header("x-forwarded-proto", "https")
        .json(json!({"login": "ada", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let set: Vec<String> = r
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|c| c.to_str().unwrap().to_string())
        .collect();
    assert_eq!(set.len(), 2, "{set:?}");
    for c in &set {
        assert!(c.starts_with("__Host-quark_"), "{c}");
        assert!(c.contains("; Secure") && c.contains("; Path=/;"), "{c}");
        assert!(!c.to_ascii_lowercase().contains("domain="), "{c}");
    }
    let session = r.cookie("__Host-quark_session").unwrap();
    let csrf = r.cookie("__Host-quark_csrf").unwrap();

    let me = |cookie: String| {
        let e = &e;
        async move {
            e.public(Method::GET, BASE_HOST, "/api/v1/auth/me")
                .header("x-forwarded-proto", "https")
                .header("cookie", &cookie)
                .send()
                .await
        }
    };
    let r = me(format!("__Host-quark_session={session}")).await;
    assert_eq!(r.status, 200, "{}", r.text());
    // A page on a neighbouring hostname can plant `quark_session` for the domain they share.
    // Under that name even a real session's value is not a session here.
    let r = me(format!("quark_session={session}")).await;
    assert_eq!(r.status, 401, "{}", r.text());
    // Planted in front of the real one, an attacker's own session changes nothing: the visitor
    // stays who they signed in as.
    let linus = e.user(&ada, "linus", "member").await;
    let r = me(format!(
        "quark_session={}; quark_csrf={}; __Host-quark_session={session}",
        linus.cookie, linus.csrf
    ))
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["user"]["username"], "ada", "{}", r.text());
    // A write needs the token that came with the bound session, not the planted one.
    let write = |token: String| {
        let (e, session) = (&e, &session);
        async move {
            e.public(Method::POST, BASE_HOST, "/api/v1/tokens")
                .header("x-forwarded-proto", "https")
                .header(
                    "cookie",
                    &format!("quark_csrf={token}; __Host-quark_session={session}"),
                )
                .header("x-quark-csrf", &token)
                .json(json!({"name": "from-the-edge"}))
                .send()
                .await
        }
    };
    assert_eq!(write(linus.csrf.clone()).await.status, 403);
    assert_eq!(write(csrf.clone()).await.status, 200);

    // Signing out clears the bound cookies.
    let r = e
        .public(Method::POST, BASE_HOST, "/api/v1/auth/logout")
        .header("x-forwarded-proto", "https")
        .header("cookie", &format!("__Host-quark_session={session}"))
        .header("x-quark-csrf", &csrf)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(r.cookie("__Host-quark_session").as_deref(), Some(""));

    // Through the plain-HTTP side door the plain names are the session, and only those.
    let r = e
        .api(Method::GET, "/api/v1/auth/me")
        .header("cookie", &format!("quark_session={}", ada.cookie))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = e
        .api(Method::GET, "/api/v1/auth/me")
        .header("cookie", &format!("__Host-quark_session={}", ada.cookie))
        .send()
        .await;
    assert_eq!(r.status, 401, "{}", r.text());
}

#[tokio::test]
async fn pictures_are_served_by_the_dashboard_alone() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let mut open = web("demo");
    open["expose"] = json!({"access": {"mode": "open"}});
    e.running_service(&ada, "ada", open, upstream().await).await;
    let me = e
        .api(Method::GET, "/api/v1/auth/me")
        .session(&ada)
        .send()
        .await
        .json();
    let id = me["user"]["id"].as_str().unwrap().to_string();
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR picture";
    e.state
        .store
        .set_avatar(&id, "v1", "image/png", png, e.state.now())
        .await
        .unwrap();
    let path = "/api/v1/users/ada/avatar?v=v1";

    // The dashboard serves it.
    let r = e.api(Method::GET, path).session(&ada).send().await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.header("content-type"), Some("image/png"));

    // On a service's hostname the same path is the service's own: Quark never answers it there,
    // and the dashboard's cookies never reach the service.
    let r = e
        .private(Method::GET, DEMO, path)
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_ne!(r.header("content-type"), Some("image/png"));
    assert_eq!(r.json()["path"], "/api/v1/users/ada/avatar", "{}", r.text());
    assert!(r.json()["headers"].get("cookie").is_none(), "{}", r.text());
}
