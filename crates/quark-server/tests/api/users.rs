//! Accounts: creating, reading, changing and deleting users, and the last-admin rule.

use hyper::Method;
use quark_model::AuditOutcome;
use serde_json::json;

use crate::{PASSWORD, Server};

#[tokio::test]
async fn admins_create_users_with_a_password_or_an_invite() {
    let s = Server::start().await;
    let ada = s.setup().await;

    let r = s
        .post("/api/v1/users")
        .session(&ada)
        .json(json!({"username": "grace", "email": "grace@example.com", "display_name": "Grace H", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    assert_eq!(v["user"]["username"], "grace");
    assert_eq!(v["user"]["role"], "member", "the role defaults to member");
    assert_eq!(v["user"]["display_name"], "Grace H");
    assert!(v.get("invite_url").is_none());
    assert_eq!(s.login("grace@example.com", PASSWORD).await.status, 200);

    let r = s
        .post("/api/v1/users")
        .session(&ada)
        .json(json!({"username": "linus", "role": "viewer"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    let url = r.json()["invite_url"].as_str().unwrap().to_string();
    assert!(
        url.starts_with(&format!(
            "{}/invite/",
            s.state.config.base_url.as_str().trim_end_matches('/')
        )),
        "{url}"
    );
    let entry = s.last_audit("user.create").await;
    assert_eq!(entry.target.as_deref(), Some("linus"));
    assert!(entry.summary.contains("invited"));
    assert!(
        !entry.summary.contains(url.rsplit('/').next().unwrap()),
        "no invite token in the audit log"
    );

    // Taken usernames and email addresses are conflicts; bad fields are violations, all at once.
    let r = s
        .post("/api/v1/users")
        .session(&ada)
        .json(json!({"username": "grace"}))
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert!(
        r.message().contains("\"grace\" is already taken"),
        "{}",
        r.message()
    );
    let r = s
        .post("/api/v1/users")
        .session(&ada)
        .json(json!({"username": "grace2", "email": "GRACE@example.com"}))
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert!(r.message().contains("email"), "{}", r.message());
    let r = s
        .post("/api/v1/users")
        .session(&ada)
        .json(json!({"username": "Not Valid", "email": "nope", "password": "short"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(r.code(), "validation_failed");
    let fields: Vec<_> = r.json()["error"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["field"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(fields, ["username", "email", "password"]);
    let r = s
        .post("/api/v1/users")
        .session(&ada)
        .json(json!({"username": "x", "role": "owner"}))
        .send()
        .await;
    assert_eq!(r.status, 400, "an unknown role is a malformed body");

    // The list pages by username.
    let page = s
        .get("/api/v1/users?limit=2")
        .session(&ada)
        .send()
        .await
        .json();
    let names: Vec<_> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].clone())
        .collect();
    assert_eq!(names, [json!("ada"), json!("grace")]);
    let cursor = page["next_cursor"].as_str().unwrap();
    let page = s
        .get(&format!("/api/v1/users?limit=2&cursor={cursor}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(page["items"][0]["username"], "linus");
    assert!(page["next_cursor"].is_null());
}

#[tokio::test]
async fn people_see_themselves_and_the_directory() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    s.user(&ada, "linus", "member").await;

    assert_eq!(
        s.get("/api/v1/users/grace")
            .session(&grace)
            .send()
            .await
            .status,
        200
    );
    let r = s.get("/api/v1/users/linus").session(&grace).send().await;
    assert_eq!(r.status, 403);
    assert_eq!(
        s.get("/api/v1/users/nobody")
            .session(&ada)
            .send()
            .await
            .status,
        404
    );

    // Disabled people leave the directory.
    let r = s
        .req(Method::PATCH, "/api/v1/users/linus")
        .session(&ada)
        .json(json!({"status": "disabled"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    let dir = s
        .get("/api/v1/directory")
        .session(&grace)
        .send()
        .await
        .json();
    let names: Vec<_> = dir
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["ada", "grace"]);
    assert_eq!(dir[0]["role"], "admin");
}

#[tokio::test]
async fn members_change_only_their_own_name_and_email() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&grace)
        .json(json!({"display_name": "Grace Hopper", "email": "grace@example.com"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["display_name"], "Grace Hopper");
    assert_eq!(r.json()["email"], "grace@example.com");
    let entry = s.last_audit("user.update").await;
    assert_eq!(entry.summary, "grace changed grace's email, display name.");

    for body in [
        json!({"role": "admin"}),
        json!({"status": "disabled"}),
        json!({"overrides": {"max_gpu": 8}}),
    ] {
        let r = s
            .req(Method::PATCH, "/api/v1/users/grace")
            .session(&grace)
            .json(body)
            .send()
            .await;
        assert_eq!(r.status, 403);
    }
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&grace)
        .json(json!({"email": "ada@example.com"}))
        .send()
        .await;
    assert_eq!(r.status, 409, "the email belongs to ada");
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&grace)
        .json(json!({"email": "not an address"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
}

#[tokio::test]
async fn overrides_change_the_effective_policy() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let before = s.get("/api/v1/auth/me").session(&grace).send().await.json();
    assert_ne!(before["user"]["policy"]["max_gpu"], 4);

    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"overrides": {"max_gpu": 4, "native_runtime": true}}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    assert_eq!(v["overrides"]["max_gpu"], 4);
    assert_eq!(v["policy"]["max_gpu"], 4);
    assert_eq!(v["policy"]["native_runtime"], true);
    let me = s.get("/api/v1/auth/me").session(&grace).send().await.json();
    assert_eq!(me["user"]["policy"]["max_gpu"], 4);
    assert_eq!(
        me["user"]["policy"]["max_cpu"], before["user"]["policy"]["max_cpu"],
        "the rest is the role's"
    );

    // Becoming a viewer keeps the overrides on top of the viewer policy.
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"role": "viewer"}))
        .send()
        .await;
    assert_eq!(r.json()["policy"]["submit_jobs"], false);
    assert_eq!(r.json()["policy"]["max_gpu"], 4);
    assert_eq!(
        s.last_audit("user.update").await.summary,
        "ada changed grace's role from member to viewer."
    );
}

#[tokio::test]
async fn the_last_admin_stays() {
    let s = Server::start().await;
    let ada = s.setup().await;

    for (body, what) in [
        (json!({"role": "member"}), "demoted"),
        (json!({"status": "disabled"}), "disabled"),
    ] {
        let r = s
            .req(Method::PATCH, "/api/v1/users/ada")
            .session(&ada)
            .json(body)
            .send()
            .await;
        assert_eq!(r.status, 409);
        assert_eq!(
            r.message(),
            format!("ada is the last admin, so they cannot be {what}.")
        );
        let entry = s.last_audit("user.update").await;
        assert_eq!(entry.outcome, AuditOutcome::Denied);
    }
    let r = s
        .req(Method::DELETE, "/api/v1/users/ada")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert_eq!(
        s.last_audit("user.delete").await.outcome,
        AuditOutcome::Denied
    );

    // With a second admin, either can step down, but not both at once.
    let grace = s.user(&ada, "grace", "admin").await;
    let (a, b) = tokio::join!(
        s.req(Method::PATCH, "/api/v1/users/ada")
            .session(&grace)
            .json(json!({"role": "member"}))
            .send(),
        s.req(Method::PATCH, "/api/v1/users/grace")
            .session(&ada)
            .json(json!({"role": "member"}))
            .send(),
    );
    let mut statuses = [a.status, b.status];
    statuses.sort();
    // The loser is refused one of two ways, depending on which request the server reads first:
    // theirs would leave no admin (409), or the winner already took their admin role, so they
    // may no longer change anyone (403).
    assert!(
        statuses == [200, 409] || statuses == [200, 403],
        "exactly one demotion wins: {statuses:?}"
    );
    let admins: Vec<_> = s
        .get("/api/v1/directory")
        .session(&ada)
        .send()
        .await
        .json()
        .as_array()
        .unwrap()
        .iter()
        .filter(|u| u["role"] == "admin")
        .map(|u| u["username"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(admins.len(), 1);
}

#[tokio::test]
async fn disabling_cuts_off_sessions_and_tokens_at_once() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let token = s.token(&grace, "laptop", &["read", "write"]).await;
    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&token).send().await.status,
        200
    );

    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"status": "disabled"}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert!(
        s.last_audit("user.update")
            .await
            .summary
            .contains("ending 1 sessions")
    );

    let r = s.get("/api/v1/auth/me").session(&grace).send().await;
    assert_eq!(r.status, 401, "the session is gone");
    let r = s.get("/api/v1/auth/me").bearer(&token).send().await;
    assert_eq!(r.status, 401);
    assert!(r.message().contains("disabled"), "{}", r.message());

    // Enabled again, the token works again; the session does not come back.
    s.req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"status": "active"}))
        .send()
        .await;
    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&token).send().await.status,
        200
    );
    assert_eq!(
        s.get("/api/v1/auth/me").session(&grace).send().await.status,
        401
    );
}

#[tokio::test]
async fn deleting_users() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let token = s.token(&grace, "laptop", &["read"]).await;

    let r = s
        .req(Method::DELETE, "/api/v1/users/grace")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204);
    assert_eq!(
        s.last_audit("user.delete").await.summary,
        "ada deleted the user grace."
    );
    assert_eq!(
        s.get("/api/v1/auth/me").bearer(&token).send().await.status,
        401
    );
    assert_eq!(
        s.get("/api/v1/auth/me").session(&grace).send().await.status,
        401
    );
    assert_eq!(
        s.req(Method::DELETE, "/api/v1/users/grace")
            .session(&ada)
            .send()
            .await
            .status,
        404
    );
    // The name is free again.
    s.user(&ada, "grace", "member").await;
}

#[tokio::test]
async fn users_with_unfinished_work_are_deleted_only_by_force() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let linus = s.user(&ada, "linus", "member").await;
    let r = s
        .post("/api/v1/jobs")
        .session(&linus)
        .json(json!({"name": "train", "image": "registry.example.com/train:1", "command": ["sleep", "60"], "resources": {"cpu": "1", "memory": "1Gi"}}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let job = r.json()["id"].as_str().unwrap().to_string();

    let r = s
        .req(Method::DELETE, "/api/v1/users/linus")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 409);
    assert_eq!(
        r.message(),
        "linus has 1 unfinished job and 0 live services."
    );
    assert!(
        r.json()["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("force=true")
    );
    assert_eq!(
        s.last_audit("user.delete").await.outcome,
        AuditOutcome::Denied
    );

    let r = s
        .req(Method::DELETE, "/api/v1/users/linus?force=true")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert!(
        s.state
            .store
            .user_by_username("linus")
            .await
            .unwrap()
            .is_none()
    );
    // The queued job went with them.
    assert!(s.state.store.job_by_id(&job).await.unwrap().is_none());
    assert_eq!(s.last_audit("user.delete").await.outcome, AuditOutcome::Ok);
}
