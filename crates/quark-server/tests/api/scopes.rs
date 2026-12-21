//! Roles and token scopes: what each credential may do, and that refusals of writes are audited.

use hyper::Method;
use quark_model::AuditOutcome;
use serde_json::json;

use crate::{PASSWORD, Server};

#[tokio::test]
async fn a_member_is_refused_every_admin_route() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let before = s.audit_log().await.len();

    let tries = [
        (Method::GET, "/api/v1/users", None),
        (
            Method::POST,
            "/api/v1/users",
            Some(json!({"username": "linus"})),
        ),
        (
            Method::PATCH,
            "/api/v1/users/ada",
            Some(json!({"role": "member"})),
        ),
        (
            Method::PATCH,
            "/api/v1/users/grace",
            Some(json!({"role": "admin"})),
        ),
        (Method::POST, "/api/v1/users/ada/invite", None),
        (Method::DELETE, "/api/v1/users/ada", None),
        (Method::PUT, "/api/v1/settings", Some(json!({}))),
        (Method::GET, "/api/v1/users/ada", None),
    ];
    let mut writes = 0;
    for (method, path, body) in tries {
        let is_write = method != Method::GET;
        let mut req = s.req(method.clone(), path).session(&grace);
        if let Some(b) = body {
            req = req.json(b);
        }
        let r = req.send().await;
        assert_eq!(r.status, 403, "{method} {path}: {}", r.text());
        assert_eq!(r.code(), "forbidden", "{method} {path}");
        writes += usize::from(is_write);
    }
    let denials: Vec<_> = s
        .audit_log()
        .await
        .into_iter()
        .take(s.audit_log().await.len() - before)
        .collect();
    assert_eq!(
        denials.len(),
        writes,
        "every refused write is recorded, reads are not"
    );
    assert!(
        denials
            .iter()
            .all(|e| e.outcome == AuditOutcome::Denied && e.actor == "grace")
    );
    assert!(
        denials
            .iter()
            .any(|e| e.target.as_deref() == Some("PUT /api/v1/settings"))
    );
}

#[tokio::test]
async fn token_scopes_are_enforced() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let read = s.token(&grace, "read-only", &["read"]).await;
    let registry = s.token(&grace, "docker", &["registry"]).await;
    let write = s.token(&grace, "rw", &["read", "write"]).await;

    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&read).send().await.status,
        200
    );
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .bearer(&read)
        .json(json!({"display_name": "Grace"}))
        .send()
        .await;
    assert_eq!(r.status, 403);
    assert!(r.message().contains("write scope"));
    assert_eq!(
        s.last_audit("access.denied").await.token.as_deref(),
        Some("read-only")
    );

    let r = s.get("/api/v1/auth/me").bearer(&registry).send().await;
    assert_eq!(
        r.status, 403,
        "the registry scope alone grants nothing in the API"
    );
    assert!(r.message().contains("registry scope"));

    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .bearer(&write)
        .json(json!({"display_name": "Grace"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    let me = s.get("/api/v1/auth/me").bearer(&write).send().await.json();
    assert_eq!(me["token"]["name"], "rw");
    assert_eq!(me["user"]["display_name"], "Grace");

    // Tokens are not for the password or for approving devices.
    let r = s
        .post("/api/v1/auth/password")
        .bearer(&write)
        .json(json!({"current": PASSWORD, "new": "another-password"}))
        .send()
        .await;
    assert_eq!(r.status, 403);
    assert_eq!(
        s.get("/api/v1/auth/device/BCDF-GHJK")
            .bearer(&write)
            .send()
            .await
            .status,
        403
    );

    // A member's token cannot make more tokens; a member cannot ask for the admin scope.
    let r = s
        .post("/api/v1/tokens")
        .bearer(&write)
        .json(json!({"name": "x"}))
        .send()
        .await;
    assert_eq!(r.status, 403);
    let r = s
        .post("/api/v1/tokens")
        .session(&grace)
        .json(json!({"name": "x", "scopes": ["admin"]}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(
        r.json()["error"]["violations"][0]["code"],
        "scope_not_allowed"
    );
}

#[tokio::test]
async fn an_admins_token_needs_the_admin_scope() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let plain = s.token(&ada, "plain", &["read", "write"]).await;
    let admin = s.token(&ada, "admin", &["read", "write", "admin"]).await;

    let r = s.get("/api/v1/users").bearer(&plain).send().await;
    assert_eq!(r.status, 403);
    assert!(r.message().contains("admin scope"));
    assert_eq!(
        s.get("/api/v1/users").bearer(&admin).send().await.status,
        200
    );

    // Without the admin scope an admin's token cannot see others' accounts either.
    s.user(&ada, "grace", "member").await;
    assert_eq!(
        s.get("/api/v1/users/grace")
            .bearer(&plain)
            .send()
            .await
            .status,
        403
    );
    assert_eq!(
        s.get("/api/v1/users/grace")
            .bearer(&admin)
            .send()
            .await
            .status,
        200
    );

    // Token creation: session, or an admin's token with the admin scope.
    assert_eq!(
        s.post("/api/v1/tokens")
            .bearer(&plain)
            .json(json!({"name": "a"}))
            .send()
            .await
            .status,
        403
    );
    assert_eq!(
        s.post("/api/v1/tokens")
            .bearer(&admin)
            .json(json!({"name": "b"}))
            .send()
            .await
            .status,
        200
    );

    // Demoted, the admin scope stops counting at once.
    let second = s.user(&ada, "grace2", "admin").await;
    let r = s
        .req(Method::PATCH, "/api/v1/users/ada")
        .session(&second)
        .json(json!({"role": "member"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        s.get("/api/v1/users").bearer(&admin).send().await.status,
        403
    );
}

#[tokio::test]
async fn viewers_read_and_manage_only_themselves() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let linus = s.user(&ada, "linus", "viewer").await;
    let me = s.get("/api/v1/auth/me").session(&linus).send().await.json();
    assert_eq!(me["user"]["role"], "viewer");
    assert_eq!(me["user"]["policy"]["submit_jobs"], false);
    assert_eq!(
        s.get("/api/v1/settings")
            .session(&linus)
            .send()
            .await
            .status,
        200
    );
    assert_eq!(
        s.get("/api/v1/directory")
            .session(&linus)
            .send()
            .await
            .status,
        200
    );
    assert_eq!(
        s.get("/api/v1/users").session(&linus).send().await.status,
        403
    );
}

#[tokio::test]
async fn unsigned_requests_are_refused() {
    let s = Server::start().await;
    s.setup().await;
    for path in [
        "/api/v1/auth/me",
        "/api/v1/settings",
        "/api/v1/tokens",
        "/api/v1/directory",
        "/api/v1/audit",
        "/api/v1/events",
    ] {
        let r = s.get(path).send().await;
        assert_eq!(r.status, 401, "{path}");
        assert_eq!(r.code(), "unauthenticated");
    }
    let r = s
        .get("/api/v1/auth/me")
        .header("authorization", "Basic YWRhOng=")
        .send()
        .await;
    assert_eq!(r.status, 401);
    assert!(r.message().contains("Bearer"));
    let r = s.get("/api/v1/auth/me").bearer("not-a-token").send().await;
    assert!(r.message().contains("qk_"));
    let r = s
        .get("/api/v1/auth/me")
        .bearer("qk_000000000000000000000000000000000000000000")
        .send()
        .await;
    assert_eq!(r.status, 401);
}
