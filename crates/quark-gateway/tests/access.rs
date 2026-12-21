//! Access: open, password (page and Basic, with attempt limits), Quark single sign-on and API
//! tokens, expiry, the public listener, and open-redirect attempts.

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::*;
use http::{Request, StatusCode};
use quark_gateway::*;
use quark_model::service::Access;

const HOST: &str = "demo-ada.example.com";

fn password_route(h: &Harness) {
    h.routes.insert(
        HOST,
        service_route(
            "s-demo",
            "demo",
            "ada",
            h.upstream.addr,
            Access::Password {
                secret: "demo-password".into(),
            },
        ),
    );
    h.secrets.set("ada", "demo-password", "correct horse");
}

fn quark_route(h: &Harness, users: &[&str]) {
    h.routes.insert(
        HOST,
        service_route(
            "s-demo",
            "demo",
            "ada",
            h.upstream.addr,
            Access::Quark {
                users: users.iter().map(|u| u.to_string()).collect(),
            },
        ),
    );
}

fn login_form(password: &str, next: &str) -> GatewayBody {
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("password", password)
        .append_pair("next", next)
        .finish();
    common::body(body)
}

fn post_login(host: &str, password: &str, next: &str) -> Request<GatewayBody> {
    Request::builder()
        .method("POST")
        .uri("/_quark/login")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "text/html")
        .body(login_form(password, next))
        .unwrap()
}

#[tokio::test]
async fn open_routes_need_nothing() {
    let h = harness().await;
    h.routes.insert(
        HOST,
        service_route("s-demo", "demo", "ada", h.upstream.addr, Access::Open),
    );
    let resp = send(h.private, get(HOST, "/").body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn password_access_end_to_end() {
    let h = harness().await;
    password_route(&h);

    // A browser is sent to the sign-in page, keeping where it was going.
    let resp = send(
        h.private,
        html(get(HOST, "/lab?x=1")).body(body("")).unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    assert_eq!(location(&resp), "/_quark/login?next=%2Flab%3Fx%3D1");
    let page = send(
        h.private,
        html(get(HOST, "/_quark/login?next=%2Flab%3Fx%3D1"))
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(page.status(), StatusCode::OK);
    let page = text(page).await;
    assert!(page.contains("demo is protected."));
    assert!(page.contains("name=\"next\" value=\"/lab?x=1\""));
    assert!(page.contains("type=\"password\""));
    assert!(!page.contains("<script"), "signing in needs no JavaScript");

    // A wrong password says so, and nothing else.
    let resp = send(h.private, post_login(HOST, "wrong", "/lab")).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(resp.headers().get("set-cookie").is_none());
    assert!(text(resp).await.contains("That password did not work."));

    // The right one sets a host-only, HttpOnly cookie and goes on.
    let resp = send(h.private, post_login(HOST, "correct horse", "/lab")).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&resp), "/lab");
    let set = resp.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(set.starts_with("quark_gateway="), "{set}");
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Lax") && set.contains("Path=/"));
    assert!(!set.contains("Domain"), "host-only");
    assert!(
        !set.contains("Secure"),
        "plain HTTP cannot keep a Secure cookie"
    );
    let jar = cookie(resp.headers());

    let resp = send(
        h.private,
        get(HOST, "/lab")
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let echo = json(resp).await;
    assert!(
        echoed_header(&echo, "cookie").is_none(),
        "the gateway's cookie stays with the gateway"
    );
    assert!(
        echoed_header(&echo, "x-quark-user").is_none(),
        "a password names nobody"
    );

    // The cookie is bound to its hostname.
    h.routes.insert(
        "other-ada.example.com",
        service_route(
            "s-other",
            "other",
            "ada",
            h.upstream.addr,
            Access::Password {
                secret: "demo-password".into(),
            },
        ),
    );
    let resp = send(
        h.private,
        get("other-ada.example.com", "/")
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Changing the password ends every sign-in made with the old one.
    h.secrets.set("ada", "demo-password", "battery staple");
    let resp = send(
        h.private,
        get(HOST, "/lab")
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Signing out clears the cookie.
    let resp = send(
        h.private,
        get(HOST, "/_quark/logout").body(body("")).unwrap(),
    )
    .await;
    let cleared: Vec<&str> = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect();
    assert!(cleared.iter().all(|c| c.contains("Max-Age=0")) && cleared.len() == 2);
}

#[tokio::test]
async fn http_basic_takes_any_user_name() {
    let h = harness().await;
    password_route(&h);
    let auth = format!("Basic {}", STANDARD.encode("whoever:correct horse"));
    let resp = send(
        h.private,
        get(HOST, "/")
            .header("authorization", &auth)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let echo = json(resp).await;
    assert!(
        echoed_header(&echo, "authorization").is_none(),
        "the password is not handed on"
    );

    let bad = format!("Basic {}", STANDARD.encode("whoever:nope"));
    let resp = send(
        h.private,
        get(HOST, "/")
            .header("authorization", &bad)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(
        resp.headers()["www-authenticate"]
            .to_str()
            .unwrap()
            .starts_with("Basic realm=\"demo-ada.example.com\"")
    );

    // Scripts that send nothing are told how to authenticate; browsers are not shown a dialog.
    let resp = send(h.private, get(HOST, "/").body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(resp.headers().get("www-authenticate").is_some());
    let resp = send(h.private, html(get(HOST, "/")).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    assert!(resp.headers().get("www-authenticate").is_none());
}

#[tokio::test]
async fn password_attempts_are_limited_per_client_and_hostname() {
    let h = harness_with(|c| {
        c.login_limit = LoginLimit {
            free_attempts: 3,
            base_lockout: Duration::from_secs(3600),
            max_lockout: Duration::from_secs(3600),
            ..LoginLimit::default()
        }
    })
    .await;
    let mut route = service_route(
        "s-demo",
        "demo",
        "ada",
        h.upstream.addr,
        Access::Password {
            secret: "demo-password".into(),
        },
    );
    route.published = true;
    h.routes.insert(HOST, route);
    h.secrets.set("ada", "demo-password", "correct horse");

    let from = |ip: &str, password: &str| {
        let mut r = post_login(HOST, password, "/");
        r.headers_mut()
            .insert("cf-connecting-ip", ip.parse().unwrap());
        r.headers_mut()
            .insert("x-forwarded-proto", "https".parse().unwrap());
        r
    };
    for _ in 0..2 {
        assert_eq!(
            send(h.public, from("198.51.100.1", "wrong")).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let locked = send(h.public, from("198.51.100.1", "wrong")).await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(locked.headers()["retry-after"], "3600");
    assert!(text(locked).await.contains("Too many attempts."));

    // Even the right password waits out the lockout.
    assert_eq!(
        send(h.public, from("198.51.100.1", "correct horse"))
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    // Basic counts against the same limit.
    let basic = get(HOST, "/")
        .header("cf-connecting-ip", "198.51.100.1")
        .header(
            "authorization",
            format!("Basic {}", STANDARD.encode("x:correct horse")),
        )
        .body(body(""))
        .unwrap();
    assert_eq!(
        send(h.public, basic).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // Someone else is not affected.
    let other = send(h.public, from("198.51.100.2", "correct horse")).await;
    assert_eq!(other.status(), StatusCode::SEE_OTHER);
    let set = other.headers()["set-cookie"].to_str().unwrap();
    assert!(
        set.starts_with("__Host-quark_gateway=") && set.contains("; Secure"),
        "HTTPS through the tunnel: {set}"
    );
}

#[tokio::test]
async fn a_wrong_hostname_looks_exactly_like_a_wrong_password() {
    let h = harness().await;
    password_route(&h);
    let wrong_password = send(h.private, post_login(HOST, "nope", "/")).await;
    let wrong_host = send(
        h.private,
        post_login("nothing-here.example.com", "nope", "/"),
    )
    .await;
    assert_eq!(wrong_password.status(), wrong_host.status());
    let a = text(wrong_password).await.replace("demo", "NAME");
    let b = text(wrong_host)
        .await
        .replace("nothing-here.example.com", "NAME");
    assert_eq!(a, b);
}

#[tokio::test]
async fn login_next_cannot_leave_the_host() {
    let h = harness().await;
    password_route(&h);
    for next in [
        "//evil.example/x",
        "https://evil.example/",
        "/\\evil.example",
        "/_quark/logout",
        "javascript:alert(1)",
    ] {
        let resp = send(h.private, post_login(HOST, "correct horse", next)).await;
        assert_eq!(location(&resp), "/", "{next}");
    }
    let resp = send(
        h.private,
        html(get(HOST, "/_quark/login?next=%2F%2Fevil.example"))
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert!(text(resp).await.contains("name=\"next\" value=\"/\""));
}

#[tokio::test]
async fn single_sign_on_round_trip() {
    let h = harness().await;
    quark_route(&h, &["grace"]);
    let authority = format!("{HOST}:{}", h.private.port());

    // 1. A browser without a sign-in is sent to the dashboard.
    let resp = send(
        h.private,
        html(get(&authority, "/lab?tab=2")).body(body("")).unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let to_dashboard = location(&resp);
    let expected_return = format!("http://{authority}/lab?tab=2");
    assert_eq!(
        to_dashboard,
        format!(
            "{BASE_URL}/gateway/authorize?return={}",
            url::form_urlencoded::byte_serialize(expected_return.as_bytes()).collect::<String>()
        )
    );
    let query = to_dashboard.split_once('?').unwrap().1.to_string();

    // 2. The dashboard sends someone not signed in to its sign-in page and back.
    let resp = h.gw.authorize(Some(&query), None).await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let sign_in = resp.headers()["location"].to_str().unwrap();
    assert!(
        sign_in.starts_with(&format!(
            "{BASE_URL}/login?next=%2Fgateway%2Fauthorize%3Freturn%3D"
        )),
        "{sign_in}"
    );

    // 3. Signed in, it redirects to the service's own hostname with a grant.
    let resp = h.gw.authorize(Some(&query), Some("grace")).await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let callback = resp.headers()["location"].to_str().unwrap().to_string();
    let prefix = format!("http://{authority}/_quark/callback?grant=");
    assert!(callback.starts_with(&prefix), "{callback}");
    let callback_path = callback
        .strip_prefix(&format!("http://{authority}"))
        .unwrap()
        .to_string();

    // 4. The gateway turns the grant into its own cookie and goes where the person was going.
    let resp = send(
        h.private,
        html(get(&authority, &callback_path))
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&resp), "/lab?tab=2");
    let jar = cookie(resp.headers());
    let resp = send(
        h.private,
        get(&authority, "/lab?tab=2")
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        echoed_header(&json(resp).await, "x-quark-user").as_deref(),
        Some("grace")
    );

    // 5. A grant works once.
    let replay = send(
        h.private,
        html(get(&authority, &callback_path))
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(replay.status(), StatusCode::BAD_REQUEST);
    assert!(text(replay).await.contains("sign-in link has run out"));

    // 6. A grant is bound to its hostname.
    quark_route(&h, &["grace"]);
    h.routes.insert(
        "other-ada.example.com",
        service_route(
            "s-other",
            "other",
            "ada",
            h.upstream.addr,
            Access::Quark { users: vec![] },
        ),
    );
    let resp = h.gw.authorize(Some(&query), Some("grace")).await;
    let fresh = resp.headers()["location"].to_str().unwrap().to_string();
    let path = fresh.strip_prefix(&format!("http://{authority}")).unwrap();
    let elsewhere = send(
        h.private,
        get("other-ada.example.com", path).body(body("")).unwrap(),
    )
    .await;
    assert_eq!(elsewhere.status(), StatusCode::BAD_REQUEST);

    // 7. A tampered grant is refused.
    let tampered = callback_path.replace("grant=", "grant=x");
    let resp = send(
        h.private,
        get(&authority, &tampered).body(body("")).unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // 8. Someone not on the list is told so, by name, and gets no grant.
    let resp = h.gw.authorize(Some(&query), Some("linus")).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get("location").is_none());

    // 9. A sign-in stops working when the person is taken off the list.
    quark_route(&h, &["linus"]);
    let resp = send(
        h.private,
        get(&authority, "/")
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn api_tokens_reach_private_services() {
    let h = harness().await;
    quark_route(&h, &["grace"]);
    h.identity.add_token("qk_grace", "grace");
    h.identity.add_token("qk_linus", "linus");
    let with = |t: &str| {
        get(HOST, "/")
            .header("authorization", format!("Bearer {t}"))
            .header("accept", "application/json")
            .body(body(""))
            .unwrap()
    };

    let ok = send(h.private, with("qk_grace")).await;
    assert_eq!(ok.status(), StatusCode::OK);
    let echo = json(ok).await;
    assert_eq!(
        echoed_header(&echo, "x-quark-user").as_deref(),
        Some("grace")
    );
    assert!(echoed_header(&echo, "authorization").is_none());

    let unknown = send(h.private, with("qk_nobody")).await;
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json(unknown).await["error"]["code"], "unauthenticated");
    let not_listed = send(h.private, with("qk_linus")).await;
    assert_eq!(not_listed.status(), StatusCode::FORBIDDEN);

    h.identity.disable_user("grace");
    assert_eq!(
        send(h.private, with("qk_grace")).await.status(),
        StatusCode::UNAUTHORIZED
    );

    // Without any credential, a program is told how to get in rather than redirected.
    let resp = send(
        h.private,
        get(HOST, "/")
            .header("accept", "application/json")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let err = json(resp).await;
    assert!(err["error"]["hint"].as_str().unwrap().contains("Bearer"));
    assert_eq!(h.upstream.state.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn sign_on_never_redirects_anywhere_else() {
    let h = harness_with(|c| c.private_url = Some("http://{label}.example.com:8081".into())).await;
    quark_route(&h, &[]);
    let mut published = service_route(
        "s-pub",
        "pub",
        "ada",
        h.upstream.addr,
        Access::Quark { users: vec![] },
    );
    published.published = true;
    h.routes.insert("pub-ada.example.com", published);
    h.routes.insert(
        "pw-ada.example.com",
        service_route(
            "s-pw",
            "pw",
            "ada",
            h.upstream.addr,
            Access::Password { secret: "x".into() },
        ),
    );

    let attempt = |ret: &str| {
        let q = format!(
            "return={}",
            url::form_urlencoded::byte_serialize(ret.as_bytes()).collect::<String>()
        );
        let gw = h.gw.clone();
        async move { gw.authorize(Some(&q), Some("ada")).await }
    };
    for ret in [
        "https://evil.example/x",
        "http://demo-ada.example.com.evil.example:8081/",
        "http://evil.example:8081/?demo-ada.example.com",
        "javascript:alert(1)",
        "//evil.example",
        "/relative",
        "http://ada@demo-ada.example.com:8081/",
        "http://demo-ada.example.com:9999/",
        "https://demo-ada.example.com:8081/",
        "http://pw-ada.example.com:8081/",
        "http://pub-ada.example.com/",
        "https://pub-ada.example.com:8443/",
        "http://127.0.0.1:8081/",
        "data:text/html,hi",
    ] {
        let resp = attempt(ret).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{ret}");
        assert!(resp.headers().get("location").is_none(), "{ret}");
    }
    let resp = h.gw.authorize(None, Some("ada")).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // The allowed shapes go to their own hostname, and a path that would leave it becomes `/`.
    let ok = attempt("http://Demo-Ada.example.com:8081//evil.example/x").await;
    assert_eq!(ok.status(), StatusCode::FOUND);
    let loc = ok.headers()["location"].to_str().unwrap().to_string();
    assert!(
        loc.starts_with("http://demo-ada.example.com:8081/_quark/callback?grant="),
        "{loc}"
    );
    let ok = attempt("https://pub-ada.example.com/app").await;
    assert!(
        ok.headers()["location"]
            .to_str()
            .unwrap()
            .starts_with("https://pub-ada.example.com/_quark/callback?grant=")
    );

    // The grant for the doubled slash lands on `/`.
    let path = loc
        .strip_prefix("http://demo-ada.example.com:8081")
        .unwrap();
    let resp = send(
        h.private,
        get("demo-ada.example.com:8081", path)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(location(&resp), "/");
}

#[tokio::test]
async fn expired_routes_answer_410_before_asking_for_access() {
    let h = harness().await;
    password_route(&h);
    h.routes.update(HOST, |r| {
        r.expires_at = Some(chrono::Utc::now() - chrono::Duration::seconds(1))
    });
    let resp = send(h.private, html(get(HOST, "/")).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::GONE);
    assert!(text(resp).await.contains("demo has ended."));
    let resp = send(
        h.private,
        get(HOST, "/")
            .header("accept", "application/json")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::GONE);
    assert_eq!(json(resp).await["error"]["code"], "not_found");
    let resp = send(h.private, post_login(HOST, "correct horse", "/")).await;
    assert_eq!(resp.status(), StatusCode::GONE);

    h.routes.update(HOST, |r| {
        r.expires_at = Some(chrono::Utc::now() + chrono::Duration::hours(1))
    });
    let resp = send(h.private, post_login(HOST, "correct horse", "/")).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn the_public_listener_refuses_unpublished_hostnames() {
    let h = harness().await;
    h.routes.insert(
        HOST,
        service_route("s-demo", "demo", "ada", h.upstream.addr, Access::Open),
    );
    let resp = send(h.public, html(get(HOST, "/")).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(
        text(resp).await.contains("Nothing is here."),
        "the same page as an unknown name"
    );
    assert_eq!(
        send(h.private, get(HOST, "/").body(body("")).unwrap())
            .await
            .status(),
        StatusCode::OK
    );

    h.routes.update(HOST, |r| r.published = true);
    assert_eq!(
        send(h.public, get(HOST, "/").body(body("")).unwrap())
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(h.upstream.state.hits.load(Ordering::SeqCst), 2);
}

/// Signs `user` in to the published route at `HOST` over HTTPS and returns the cookie's value.
async fn https_sign_in(h: &Harness, user: &str) -> String {
    let query = format!("return=https%3A%2F%2F{HOST}%2F");
    let resp = h.gw.authorize(Some(&query), Some(user)).await;
    assert_eq!(resp.status(), StatusCode::FOUND, "{user}");
    let callback = resp.headers()["location"].to_str().unwrap().to_string();
    let path = callback
        .strip_prefix(&format!("https://{HOST}"))
        .unwrap_or_else(|| panic!("{callback}"));
    let resp = send(
        h.public,
        html(get(HOST, path))
            .header("x-forwarded-proto", "https")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let jar = cookie(resp.headers());
    jar.strip_prefix("__Host-quark_gateway=")
        .unwrap_or_else(|| panic!("{jar}"))
        .to_string()
}

#[tokio::test]
async fn over_https_a_cookie_planted_under_the_plain_name_is_no_sign_in() {
    let h = harness().await;
    let mut route = service_route(
        "s-demo",
        "demo",
        "ada",
        h.upstream.addr,
        Access::Quark {
            users: vec!["grace".into(), "mallory".into()],
        },
    );
    route.published = true;
    h.routes.insert(HOST, route);
    for u in ["grace", "mallory"] {
        h.identity.add_user(u);
    }
    let grace = https_sign_in(&h, "grace").await;
    let mallory = https_sign_in(&h, "mallory").await;
    let ask = |jar: String| {
        let h = &h;
        async move {
            send(
                h.public,
                get(HOST, "/app")
                    .header("x-forwarded-proto", "https")
                    .header("accept", "application/json")
                    .header("cookie", jar)
                    .body(body(""))
                    .unwrap(),
            )
            .await
        }
    };

    // A sibling site can set `quark_gateway` for the parent domain with a longer path, and the
    // browser then sends it ahead of the visitor's own cookie. It is skipped: the visitor stays
    // who they signed in as.
    let resp = ask(format!(
        "quark_gateway={mallory}; __Host-quark_gateway={grace}"
    ))
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        echoed_header(&json(resp).await, "x-quark-user").as_deref(),
        Some("grace")
    );
    // Alone, it opens nothing, valid as its signature is.
    let resp = ask(format!("quark_gateway={mallory}")).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    // Over plain HTTP on the private listener the plain name is the cookie, and the HTTPS one
    // is not.
    h.routes.insert(
        HOST,
        service_route(
            "s-demo",
            "demo",
            "ada",
            h.upstream.addr,
            Access::Quark {
                users: vec!["grace".into()],
            },
        ),
    );
    let resp = send(
        h.private,
        get(HOST, "/app")
            .header("accept", "application/json")
            .header("cookie", format!("__Host-quark_gateway={grace}"))
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn short_secrets_and_bad_urls_are_refused_at_construction() {
    use std::sync::Arc;
    let make = |cfg: GatewayConfig| {
        Gateway::new(
            cfg,
            Arc::new(memory::MemoryRoutes::new()),
            Arc::new(memory::MemorySecrets::new()),
            Arc::new(memory::MemoryIdentity::new()),
            Arc::new(memory::MemoryControls::new()),
        )
    };
    assert!(matches!(
        make(GatewayConfig::new(BASE_URL, b"short".to_vec())),
        Err(ConfigError::ShortSecret(5))
    ));
    assert!(matches!(
        make(GatewayConfig::new("not a url", SECRET)),
        Err(ConfigError::BadBaseUrl(_))
    ));
    let mut c = GatewayConfig::new(BASE_URL, SECRET);
    c.private_url = Some("http://apps.example.com:8081".into());
    assert!(matches!(make(c), Err(ConfigError::BadPrivateUrl(_))));
}
