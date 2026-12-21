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
