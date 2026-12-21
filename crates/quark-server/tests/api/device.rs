//! The device flow: the command line asks, a signed-in person approves, the command line collects
//! a token once.

use serde_json::{Value, json};

use crate::{Server, Session};

async fn start(s: &Server, client: &str, scopes: &[&str]) -> Value {
    let r = s
        .post("/api/v1/auth/device")
        .json(json!({"client_name": client, "scopes": scopes}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

async fn poll(s: &Server, d: &Value) -> crate::Resp {
    s.post("/api/v1/auth/device/token")
        .json(json!({"device_code": d["device_code"]}))
        .send()
        .await
}

async fn decide(s: &Server, who: &Session, d: &Value, approve: bool) -> crate::Resp {
    s.post("/api/v1/auth/device/approve")
        .session(who)
        .json(json!({"user_code": d["user_code"], "approve": approve}))
        .send()
        .await
}

#[tokio::test]
async fn approve_then_collect_once() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let d = start(&s, "ada-laptop", &[]).await;
    let code = d["user_code"].as_str().unwrap();
    assert_eq!(code.len(), 9);
    assert_eq!(&code[4..5], "-");
    assert!(
        d["verification_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/device?code={code}"))
    );
    assert_eq!(d["interval"], 5);
    assert_eq!(d["expires_in"], 600);

    assert_eq!(poll(&s, &d).await.json()["status"], "pending");
    let r = poll(&s, &d).await;
    assert_eq!(r.status, 429, "polled too fast");
    assert!(r.header("retry-after").is_some());
    s.advance(5);

    // The person sees what they approve, with the code typed loosely.
    let loose = code.to_lowercase().replace('-', " ");
    let r = s
        .get(&format!(
            "/api/v1/auth/device/{}",
            loose.replace(' ', "%20")
        ))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["client_name"], "ada-laptop");
    assert_eq!(r.json()["scopes"], json!(["read", "write"]));

    assert_eq!(decide(&s, &ada, &d, true).await.status, 204);
    assert_eq!(s.last_audit("auth.device_approve").await.actor, "ada");
    assert_eq!(
        decide(&s, &ada, &d, true).await.status,
        409,
        "answered already"
    );

    let r = poll(&s, &d).await;
    assert_eq!(r.status, 200);
    let v = r.json();
    assert_eq!(v["status"], "approved");
    assert_eq!(v["username"], "ada");
    assert_eq!(v["token"]["name"], "ada-laptop");
    let secret = v["token"]["secret"].as_str().unwrap().to_string();
    let me = s.get("/api/v1/auth/me").bearer(&secret).send().await.json();
    assert_eq!(me["user"]["username"], "ada");

    s.advance(5);
    assert_eq!(
        poll(&s, &d).await.json()["status"],
        "expired",
        "the token is handed out once"
    );

    // A second sign-in from the same machine gets a distinct token name.
    let d = start(&s, "ada-laptop", &[]).await;
    decide(&s, &ada, &d, true).await;
    assert_eq!(poll(&s, &d).await.json()["token"]["name"], "ada-laptop-2");
}

#[tokio::test]
async fn denied_and_expired_requests() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let d = start(&s, "unknown-box", &[]).await;
    assert_eq!(decide(&s, &ada, &d, false).await.status, 204);
    assert_eq!(
        s.last_audit("auth.device_deny").await.target.as_deref(),
        Some("unknown-box")
    );
    assert_eq!(poll(&s, &d).await.json()["status"], "denied");

    let d = start(&s, "slow-box", &[]).await;
    s.advance(11 * 60);
    assert_eq!(poll(&s, &d).await.json()["status"], "expired");
    let r = decide(&s, &ada, &d, true).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.message(), "This code has expired.");

    let r = s
        .post("/api/v1/auth/device/token")
        .json(json!({"device_code": "made-up"}))
        .send()
        .await;
    assert_eq!(r.status, 404);
    let r = s
        .get("/api/v1/auth/device/BBBB-BBBB")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn approving_needs_a_session_and_cannot_exceed_the_role() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let d = start(&s, "build-box", &["read", "write", "admin"]).await;

    let token = s.token(&grace, "laptop", &["read", "write"]).await;
    let r = s
        .post("/api/v1/auth/device/approve")
        .bearer(&token)
        .json(json!({"user_code": d["user_code"], "approve": true}))
        .send()
        .await;
    assert_eq!(r.status, 403, "a token cannot approve sign-ins");

    let r = decide(&s, &grace, &d, true).await;
    assert_eq!(r.status, 403);
    assert!(r.message().contains("admin scope"));
    let entry = s.last_audit("auth.device_approve").await;
    assert_eq!(entry.outcome, quark_model::AuditOutcome::Denied);
    assert_eq!(poll(&s, &d).await.json()["status"], "pending");

    // Without a CSRF header, a cookie alone cannot approve.
    let r = s
        .post("/api/v1/auth/device/approve")
        .cookie_only(&ada)
        .json(json!({"user_code": d["user_code"], "approve": true}))
        .send()
        .await;
    assert_eq!(r.status, 403);
    assert_eq!(decide(&s, &ada, &d, true).await.status, 204);
    s.advance(5);
    let v = poll(&s, &d).await.json();
    assert_eq!(v["token"]["scopes"], json!(["read", "write", "admin"]));
}

#[tokio::test]
async fn start_validates_and_is_rate_limited() {
    let s = Server::start().await;
    let r = s
        .post("/api/v1/auth/device")
        .json(json!({"client_name": " "}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    for _ in 0..29 {
        start(&s, "box", &[]).await;
    }
    let r = s
        .post("/api/v1/auth/device")
        .json(json!({"client_name": "box"}))
        .send()
        .await;
    assert_eq!(r.status, 429);
    assert_eq!(r.code(), "rate_limited");
}
