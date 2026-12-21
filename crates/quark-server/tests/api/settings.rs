//! Platform settings: one document, validated, defaulted, and applied at once.

use hyper::Method;
use quark_model::AuditOutcome;
use serde_json::json;

use crate::Server;

#[tokio::test]
async fn settings_default_validate_and_apply() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;

    let defaults = s
        .get("/api/v1/settings")
        .session(&grace)
        .send()
        .await
        .json();
    assert_eq!(
        defaults,
        serde_json::to_value(quark_model::Settings::default()).unwrap()
    );

    let mut bad = defaults.clone();
    bad["defaults"]["service_ttl"] = json!(5);
    let r = s
        .req(Method::PUT, "/api/v1/settings")
        .session(&ada)
        .json(bad)
        .send()
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(
        r.json()["error"]["violations"][0]["code"],
        "invalid_settings"
    );
    assert_eq!(
        r.json()["error"]["violations"][0]["message"],
        "The default service lifetime must be at least one minute."
    );
    let entry = s.last_audit("settings.update").await;
    assert_eq!(entry.outcome, AuditOutcome::Denied);

    let r = s
        .req(Method::PUT, "/api/v1/settings")
        .session(&ada)
        .json(json!({"queue": {"backfill": true, "preemption": true, "aggressive": true}}))
        .send()
        .await;
    assert_eq!(r.status, 400, "unknown fields are refused");

    // A partial document fills the rest with defaults.
    let mut changed = defaults.clone();
    changed["roles"]["member"]["max_gpu"] = json!(2);
    let r = s
        .req(Method::PUT, "/api/v1/settings")
        .session(&ada)
        .json(changed.clone())
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json(), changed);
    assert_eq!(
        s.last_audit("settings.update").await.outcome,
        AuditOutcome::Ok
    );

    let me = s.get("/api/v1/auth/me").session(&grace).send().await.json();
    assert_eq!(
        me["user"]["policy"]["max_gpu"], 2,
        "the role policy applies at once"
    );
    assert_eq!(
        s.get("/api/v1/settings")
            .session(&grace)
            .send()
            .await
            .json(),
        changed
    );

    let r = s
        .req(Method::PUT, "/api/v1/settings")
        .session(&ada)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json(), defaults);

    // Settings survive a restart: they live in the store.
    s.req(Method::PUT, "/api/v1/settings")
        .session(&ada)
        .json(changed.clone())
        .send()
        .await;
    assert_eq!(
        s.state.store.settings().await.unwrap().roles.member.max_gpu,
        2
    );
}
