//! Reading the audit log: admins see everything, members their own actions.

use serde_json::json;

use crate::{PASSWORD, Server};

#[tokio::test]
async fn members_see_their_own_actions() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    s.token(&grace, "laptop", &["read"]).await;

    let mine = s.get("/api/v1/audit").session(&grace).send().await.json();
    let items = mine["items"].as_array().unwrap();
    assert!(!items.is_empty());
    assert!(items.iter().all(|e| e["actor"] == "grace"), "{mine}");
    assert_eq!(items[0]["action"], "token.create");
    assert_eq!(
        s.get("/api/v1/audit?actor=grace")
            .session(&grace)
            .send()
            .await
            .status,
        200
    );
    let r = s
        .get("/api/v1/audit?actor=ada")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 403);

    let all = s.get("/api/v1/audit").session(&ada).send().await.json();
    let actors: Vec<_> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["actor"].as_str().unwrap())
        .collect();
    assert!(actors.contains(&"ada") && actors.contains(&"grace"));
    let ada_only = s
        .get("/api/v1/audit?actor=ada&action=user.create")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(ada_only["items"].as_array().unwrap().len(), 1);
    assert_eq!(ada_only["items"][0]["target"], "grace");
}

#[tokio::test]
async fn filters_and_pages() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let t0 = s.state.now();
    for name in ["a", "b", "c", "d", "e"] {
        s.advance(60);
        s.token(&ada, name, &["read"]).await;
    }
    let page = s
        .get("/api/v1/audit?action=token.create&limit=2")
        .session(&ada)
        .send()
        .await
        .json();
    let names = |p: &serde_json::Value| -> Vec<String> {
        p["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                e["summary"]
                    .as_str()
                    .unwrap()
                    .split('"')
                    .nth(1)
                    .unwrap()
                    .to_string()
            })
            .collect()
    };
    assert_eq!(names(&page), ["e", "d"]);
    let cursor = page["next_cursor"].as_str().unwrap();
    let page = s
        .get(&format!(
            "/api/v1/audit?action=token.create&limit=2&cursor={cursor}"
        ))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(names(&page), ["c", "b"]);

    let since =
        (t0 + chrono::Duration::seconds(150)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let until =
        (t0 + chrono::Duration::seconds(250)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let page = s
        .get(&format!(
            "/api/v1/audit?action=token.create&since={since}&until={until}"
        ))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(names(&page), ["d", "c"]);

    let r = s
        .get("/api/v1/audit?since=yesterday")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 400);
    assert!(r.message().contains("RFC 3339"));
    assert_eq!(
        s.get("/api/v1/audit?cursor=x")
            .session(&ada)
            .send()
            .await
            .status,
        400
    );
    assert_eq!(
        s.get("/api/v1/audit?limit=0")
            .session(&ada)
            .send()
            .await
            .status,
        400
    );
    assert_eq!(
        s.get("/api/v1/audit?limit=501")
            .session(&ada)
            .send()
            .await
            .status,
        400
    );
    assert_eq!(
        s.get("/api/v1/audit?colour=red")
            .session(&ada)
            .send()
            .await
            .status,
        400
    );
}

#[tokio::test]
async fn entries_name_the_token_and_agent_but_never_secrets() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let token = s.token(&ada, "agent", &["read", "write", "admin"]).await;
    let r = s
        .post("/api/v1/users")
        .bearer(&token)
        .header("x-quark-agent", "claude-code")
        .json(json!({"username": "grace", "password": PASSWORD}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let entry = s.last_audit("user.create").await;
    assert_eq!(entry.actor, "ada");
    assert_eq!(entry.token.as_deref(), Some("agent"));
    assert_eq!(entry.agent.as_deref(), Some("claude-code"));
    assert_eq!(entry.ip.as_deref(), Some("127.0.0.1"));

    let log = format!("{:?}", s.audit_log().await);
    for secret in [PASSWORD, token.as_str(), crate::SETUP_TOKEN] {
        assert!(!log.contains(secret), "the audit log holds a secret");
    }
}
