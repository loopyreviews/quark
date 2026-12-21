//! The client and reconciler against the in-process mock of Cloudflare's API in
//! [`quark_cloudflare::mock`].

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use axum::http::Method;
use quark_cloudflare::mock::*;
use quark_cloudflare::*;
use serde_json::json;

fn hosts(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn publication<'a>(hostnames: &'a BTreeSet<String>) -> Publication<'a> {
    Publication {
        account_id: ACCOUNT,
        zone: "example.com",
        domain: "example.com",
        tunnel_id: TUNNEL,
        target: "http://quark.quark.svc.cluster.local:8082",
        hostnames,
    }
}

fn writes(reqs: &[Recorded]) -> Vec<String> {
    reqs.iter()
        .filter(|r| r.method != Method::GET)
        .map(|r| format!("{} {}", r.method, r.path))
        .collect()
}

#[tokio::test]
async fn first_reconcile_publishes_the_wildcard_and_explicit_names() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&[
        "demo-ada.example.com",
        "a.b.example.com",
        "shop.elsewhere.org",
    ]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();

    assert_eq!(
        mock.record_names(),
        hosts(&["*.example.com", "a.b.example.com"]),
        "one wildcard and one explicit record; the name under the wildcard needs none"
    );
    assert_eq!(
        mock.ingress_hosts(),
        ["a.b.example.com", "*.example.com", "*catch-all*"]
    );
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "*.example.com".into()
    }));
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "a.b.example.com".into()
    }));
    assert!(matches!(
        report.changes.last(),
        Some(Change::UpdatedIngress { .. })
    ));
    // The name outside the zone is refused plainly; the deep one is warned about.
    assert_eq!(report.failures.len(), 1);
    assert!(matches!(
        report.failures[0].error,
        FailureKind::OutsideZone { .. }
    ));
    assert!(
        report.failures[0]
            .to_string()
            .contains("shop.elsewhere.org")
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.hostname.as_deref() == Some("a.b.example.com"))
    );

    let reqs = mock.take_requests();
    let create = reqs
        .iter()
        .find(|r| r.method == Method::POST && r.path.ends_with("/dns_records"))
        .unwrap();
    assert_eq!(create.path, format!("/zones/{ZONE_ID}/dns_records"));
    let body = create.body.as_ref().unwrap();
    assert_eq!(body["type"], "CNAME");
    assert_eq!(body["content"], format!("{TUNNEL}.cfargotunnel.com"));
    assert_eq!(body["proxied"], true);
    assert_eq!(body["comment"], record_comment(TUNNEL));
    let put = reqs.iter().find(|r| r.method == Method::PUT).unwrap();
    assert_eq!(
        put.path,
        format!("/accounts/{ACCOUNT}/cfd_tunnel/{TUNNEL}/configurations")
    );
    assert_eq!(
        put.body.as_ref().unwrap()["config"]["ingress"][2],
        json!({"service": "http_status:404"})
    );
    let zone_lookup = reqs.iter().find(|r| r.path == "/zones").unwrap();
    assert_eq!(zone_lookup.query["name"], "example.com");
    assert_eq!(zone_lookup.query["account.id"], ACCOUNT);
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn reconciling_again_changes_nothing_and_new_names_under_the_wildcard_need_no_write() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["demo-ada.example.com", "example.com"]);
    reconcile(&client, &publication(&names)).await.unwrap();
    mock.take_requests();

    let again = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(again.changes.is_empty(), "{:?}", again.changes);
    assert!(again.is_complete());
    assert!(writes(&mock.take_requests()).is_empty());

    let more = hosts(&[
        "demo-ada.example.com",
        "example.com",
        "notebook-grace.example.com",
        "board-linus.example.com",
    ]);
    let report = reconcile(&client, &publication(&more)).await.unwrap();
    assert!(report.changes.is_empty());
    assert!(writes(&mock.take_requests()).is_empty());
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn names_that_are_no_longer_published_are_removed() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["example.com", "a.b.example.com"]);
    reconcile(&client, &publication(&names)).await.unwrap();
    assert_eq!(
        mock.record_names(),
        hosts(&["*.example.com", "a.b.example.com", "example.com"])
    );

    let fewer = hosts(&["example.com"]);
    let report = reconcile(&client, &publication(&fewer)).await.unwrap();
    assert_eq!(
        mock.record_names(),
        hosts(&["*.example.com", "example.com"])
    );
    assert!(report.changes.contains(&Change::DeletedRecord {
        name: "a.b.example.com".into()
    }));
    assert!(report.changes.contains(&Change::UpdatedIngress {
        added: vec![],
        removed: vec!["a.b.example.com".into()]
    }));
    assert_eq!(
        mock.ingress_hosts(),
        ["example.com", "*.example.com", "*catch-all*"]
    );
}

#[tokio::test]
async fn records_quark_did_not_create_are_never_touched() {
    let mock = Mock::start().await;
    mock.with(|s| {
        s.records.push(json!({"id": "apex-a", "name": "example.com", "type": "A", "content": "192.0.2.10", "proxied": true, "ttl": 1}));
        s.records.push(json!({"id": "other-quark", "name": "old.example.com", "type": "CNAME", "content": "deadbeef.cfargotunnel.com", "proxied": true, "ttl": 1, "comment": record_comment("deadbeef")}));
        s.records.push(json!({"id": "hand", "name": "mail.example.com", "type": "CNAME", "content": "mx.example.net", "proxied": false, "ttl": 300, "comment": "Managed by Quark? no, by hand"}));
    });
    let client = mock.client();
    let names = hosts(&["example.com", "old.example.com.", "MAIL.example.com"]);
    // Every one of these is under the wildcard or the apex, so only the apex needs a record.
    let report = reconcile(&client, &publication(&names)).await.unwrap();

    let names_now = mock.record_names();
    assert!(
        names_now.contains("example.com")
            && names_now.contains("old.example.com")
            && names_now.contains("mail.example.com")
    );
    let apex = mock.with(|s| {
        s.records
            .iter()
            .filter(|r| r["name"] == "example.com")
            .count()
    });
    assert_eq!(
        apex, 1,
        "the A record stays and no CNAME is added next to it"
    );
    assert_eq!(report.failures.len(), 1);
    match &report.failures[0].error {
        FailureKind::Occupied { message } => {
            assert!(
                message.contains("example.com already has a DNS record (A)"),
                "{message}"
            )
        }
        other => panic!("expected an occupied name, got {other:?}"),
    }
    // The ingress still went ahead for everything else.
    assert_eq!(
        mock.ingress_hosts(),
        ["example.com", "*.example.com", "*catch-all*"]
    );
}

#[tokio::test]
async fn stale_records_are_found_across_pages() {
    let mock = Mock::start().await;
    mock.with(|s| {
        s.max_per_page = 2;
        for i in 0..5 {
            s.records.push(json!({"id": format!("stale{i}"), "name": format!("x{i}.y.example.com"), "type": "CNAME", "content": format!("{TUNNEL}.cfargotunnel.com"), "proxied": true, "ttl": 1, "comment": record_comment(TUNNEL)}));
        }
        // The tunnel list pages too, documenting only total_count.
        for i in 0..3 {
            s.tunnels.push(json!({"id": format!("t{i}"), "name": format!("other-{i}"), "status": "down", "deleted_at": null}));
        }
    });
    let client = mock.client();
    let names = hosts(&[]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert_eq!(mock.record_names(), hosts(&["*.example.com"]));
    let deleted = report
        .changes
        .iter()
        .filter(|c| matches!(c, Change::DeletedRecord { .. }))
        .count();
    assert_eq!(deleted, 5);
    let listing_pages = mock
        .take_requests()
        .iter()
        .filter(|r| r.method == Method::GET && r.query.contains_key("comment.exact"))
        .count();
    assert_eq!(listing_pages, 3, "five records two to a page");

    let all = client.list_tunnels(ACCOUNT, None).await.unwrap();
    assert_eq!(all.len(), 4);
}

#[tokio::test]
async fn rate_limits_are_waited_out_when_short_and_reported_when_long() {
    let mock = Mock::start().await;
    let client = mock.client();
    mock.fault(
        Method::GET,
        "/zones",
        429,
        error_body(10013, "Rate limited"),
        Some("1"),
    );
    let started = Instant::now();
    let zone = client.find_zone(ACCOUNT, "Example.com.").await.unwrap();
    assert_eq!(zone.id, ZONE_ID);
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "Retry-After was honoured"
    );
    assert_eq!(mock.take_requests().len(), 2);

    mock.fault(
        Method::GET,
        "/zones",
        429,
        error_body(10013, "Rate limited"),
        Some("120"),
    );
    let err = client.find_zone(ACCOUNT, "example.com").await.unwrap_err();
    assert_eq!(
        err,
        CloudflareError::RateLimited {
            retry_after: Some(Duration::from_secs(120))
        }
    );
    assert_eq!(
        mock.take_requests().len(),
        1,
        "a long wait is the caller's to schedule"
    );

    // A rate-limited create was turned away, so it is safe to send again.
    mock.fault(
        Method::POST,
        "/cfd_tunnel",
        429,
        error_body(10013, "Rate limited"),
        Some("0"),
    );
    let (t, created) = client.ensure_tunnel(ACCOUNT, "quark-second").await.unwrap();
    assert!(created);
    assert_eq!(t.name, "quark-second");
}

#[tokio::test]
async fn server_errors_are_retried_for_reads_but_not_for_creates() {
    let mock = Mock::start().await;
    let client = mock.client();
    mock.fault(
        Method::GET,
        "/configurations",
        503,
        error_body(10001, "Service unavailable"),
        None,
    );
    mock.fault(
        Method::GET,
        "/configurations",
        502,
        json!("<html>bad gateway</html>"),
        None,
    );
    let cfg = client.tunnel_configuration(ACCOUNT, TUNNEL).await.unwrap();
    assert!(cfg.config.is_none());
    assert_eq!(mock.take_requests().len(), 3);

    mock.fault(
        Method::POST,
        "/cfd_tunnel",
        500,
        error_body(1002, "Internal error"),
        None,
    );
    let err = client.create_tunnel(ACCOUNT, "once").await.unwrap_err();
    assert!(
        matches!(err, CloudflareError::Unavailable { .. }),
        "{err:?}"
    );
    assert_eq!(
        mock.take_requests().len(),
        1,
        "a create that may have landed is not repeated"
    );

    // Three failures in a row exhaust the retries.
    for _ in 0..3 {
        mock.fault(
            Method::GET,
            "/connections",
            500,
            error_body(1002, "Internal error"),
            None,
        );
    }
    let err = client
        .tunnel_connections(ACCOUNT, TUNNEL)
        .await
        .unwrap_err();
    assert!(err.is_transient());
}

#[tokio::test]
async fn a_failure_in_the_middle_is_reported_and_the_next_run_finishes() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["example.com", "a.b.example.com", "c.d.example.com"]);
    // Let the wildcard through, then fail the next create.
    mock.with(|s| {
        s.records.push(json!({"id": "pre", "name": "*.example.com", "type": "CNAME", "content": format!("{TUNNEL}.cfargotunnel.com"), "proxied": true, "ttl": 1, "comment": record_comment(TUNNEL)}));
    });
    mock.fault(
        Method::POST,
        "/dns_records",
        500,
        error_body(1002, "Internal error"),
        None,
    );
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(!report.is_complete());
    assert_eq!(report.failures.len(), 1);
    assert_eq!(
        report.failures[0].hostname.as_deref(),
        Some("a.b.example.com")
    );
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "c.d.example.com".into()
    }));
    assert!(report.changes.contains(&Change::CreatedRecord {
        name: "example.com".into()
    }));
    assert!(matches!(
        report.changes.last(),
        Some(Change::UpdatedIngress { .. })
    ));

    let second = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(second.is_complete(), "{:?}", second.failures);
    assert_eq!(
        second.changes,
        vec![Change::CreatedRecord {
            name: "a.b.example.com".into()
        }]
    );
    assert_eq!(
        mock.record_names(),
        hosts(&[
            "*.example.com",
            "example.com",
            "a.b.example.com",
            "c.d.example.com"
        ])
    );
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn a_missing_permission_stops_early_and_names_it() {
    let mock = Mock::start().await;
    let client = mock.client();
    mock.fault(
        Method::POST,
        "/dns_records",
        403,
        error_body(10000, "Authentication error"),
        None,
    );
    let names = hosts(&["a.b.example.com"]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert_eq!(report.failures.len(), 1);
    match &report.failures[0].error {
        FailureKind::Api(CloudflareError::Forbidden { permission, .. }) => {
            assert_eq!(*permission, Some(Permission::DnsEdit))
        }
        other => panic!("expected forbidden, got {other:?}"),
    }
    assert!(report.failures[0].to_string().contains("Zone · DNS · Edit"));
    let w = writes(&mock.take_requests());
    assert_eq!(w.len(), 1, "nothing after the refusal: {w:?}");
}

#[tokio::test]
async fn a_wrong_token_is_unauthorized_and_never_shown() {
    let mock = Mock::start().await;
    let secret = "cf-wrong-secret-value-1234";
    let client = mock.client_with(secret);
    let names = hosts(&["demo-ada.example.com"]);
    let err = reconcile(&client, &publication(&names)).await.unwrap_err();
    assert!(
        matches!(err, CloudflareError::Unauthorized { .. }),
        "{err:?}"
    );
    for text in [err.to_string(), format!("{err:?}"), format!("{client:?}")] {
        assert!(!text.contains(secret), "the token leaked into: {text}");
    }
    let check = check_access(&client, ACCOUNT, "example.com", None)
        .await
        .unwrap();
    assert!(!check.ok());
    assert!(
        check.summary().contains("does not accept the token"),
        "{}",
        check.summary()
    );
}

#[tokio::test]
async fn access_check_says_what_is_missing_in_cloudflares_words() {
    let mock = Mock::start().await;
    let client = mock.client();
    let ok = check_access(&client, ACCOUNT, "example.com", Some(TUNNEL))
        .await
        .unwrap();
    assert!(ok.ok(), "{:?}", ok.problems);
    assert_eq!(ok.zone.as_ref().unwrap().id, ZONE_ID);
    assert_eq!(ok.unconfirmed, vec![Permission::DnsEdit]);
    assert!(
        ok.summary()
            .contains("Zone · DNS · Edit will be confirmed by the first change")
    );

    mock.with(|s| s.forbidden = vec!["/dns_records".into(), "/token".into()]);
    let check = check_access(&client, ACCOUNT, "example.com", Some(TUNNEL))
        .await
        .unwrap();
    let missing: Vec<Option<Permission>> = check.problems.iter().map(|p| p.permission).collect();
    assert_eq!(
        missing,
        vec![Some(Permission::DnsEdit), Some(Permission::TunnelEdit)]
    );
    let summary = check.summary();
    assert!(
        summary.contains("missing Zone · DNS · Edit for the zone example.com"),
        "{summary}"
    );
    assert!(
        summary.contains("Account · Cloudflare Tunnel · Edit"),
        "{summary}"
    );

    mock.with(|s| s.forbidden.clear());
    let wrong_zone = check_access(&client, ACCOUNT, "example.org", None)
        .await
        .unwrap();
    assert!(
        wrong_zone
            .summary()
            .contains("could not find the zone example.org")
    );
    let wrong_account = check_access(
        &client,
        "ffffffffffffffffffffffffffffffff",
        "example.com",
        None,
    )
    .await
    .unwrap();
    assert!(
        wrong_account.summary().contains("no account"),
        "{}",
        wrong_account.summary()
    );
}

#[tokio::test]
async fn tunnels_are_created_once_and_deleted_cleanly() {
    let mock = Mock::start().await;
    let client = mock.client();
    let (t, created) = client.ensure_tunnel(ACCOUNT, "quark-ada").await.unwrap();
    assert!(created);
    assert_eq!(t.status, TunnelStatus::Inactive);
    let (again, created) = client.ensure_tunnel(ACCOUNT, "quark-ada").await.unwrap();
    assert!(!created);
    assert_eq!(again.id, t.id);
    let post = mock
        .take_requests()
        .into_iter()
        .find(|r| r.method == Method::POST)
        .unwrap();
    assert_eq!(
        post.body.unwrap(),
        json!({"name": "quark-ada", "config_src": "cloudflare"})
    );

    let token = client.tunnel_token(ACCOUNT, &t.id).await.unwrap();
    assert!(token.expose().starts_with("eyJ"));
    assert!(!format!("{token:?}").contains("eyJ"));

    mock.with(|s| {
        s.connections.insert(
            t.id.clone(),
            vec![json!({"id": "1bedc50d-42b3-473c-b108-ff3d10c0d925", "arch": "linux_amd64", "version": "2026.11.1", "run_at": "2026-12-20T10:00:00Z", "conns": [{"colo_name": "ams01", "id": "c1", "opened_at": "2026-12-20T10:00:01Z", "origin_ip": "198.51.100.4"}]})],
        )
    });
    let conns = client.tunnel_connections(ACCOUNT, &t.id).await.unwrap();
    assert_eq!(conns[0].conns[0].colo_name.as_deref(), Some("ams01"));
    client.delete_tunnel(ACCOUNT, &t.id).await.unwrap();
    assert!(
        client
            .find_tunnel(ACCOUNT, "quark-ada")
            .await
            .unwrap()
            .is_none()
    );
    // Deleting it again is not an error.
    client.delete_tunnel(ACCOUNT, &t.id).await.unwrap();
}

#[tokio::test]
async fn ingress_settings_made_by_hand_survive() {
    let mock = Mock::start().await;
    mock.with(|s| {
        s.configs.insert(
            TUNNEL.into(),
            (3, json!({"ingress": [
                {"hostname": "*.example.com", "service": "http://quark.quark.svc.cluster.local:8082", "originRequest": {"connectTimeout": 10}},
                {"hostname": "legacy.example.com", "service": "http://old:80"},
                {"service": "http_status:404"}
            ], "warp-routing": {"enabled": false}})),
        )
    });
    let client = mock.client();
    let names = hosts(&[]);
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    // Someone else's rule stays, moved ahead of the wildcard that would otherwise answer for it.
    assert!(report.changes.contains(&Change::UpdatedIngress {
        added: vec![],
        removed: vec![]
    }));
    let cfg = mock.with(|s| s.configs[TUNNEL].1.clone());
    assert_eq!(cfg["ingress"][0]["hostname"], "legacy.example.com");
    assert_eq!(cfg["ingress"][0]["service"], "http://old:80");
    assert_eq!(cfg["ingress"][1]["hostname"], "*.example.com");
    assert_eq!(cfg["ingress"][1]["originRequest"]["connectTimeout"], 10);
    assert_eq!(cfg["ingress"].as_array().unwrap().len(), 3);
    assert_eq!(cfg["warp-routing"]["enabled"], false);
    // And the next run finds nothing to do.
    let report = reconcile(&client, &publication(&names)).await.unwrap();
    assert!(report.changes.is_empty(), "{:?}", report.changes);
}

#[tokio::test]
async fn rules_on_an_adopted_tunnel_survive_publishing_and_unpublishing() {
    let mock = Mock::start().await;
    mock.with(|s| {
        s.configs.insert(
            TUNNEL.into(),
            (
                3,
                json!({"ingress": [
                    {"hostname": "wiki.example.com", "service": "http://wiki:80"},
                    {"service": "http://fallback:80"}
                ]}),
            ),
        )
    });
    let client = mock.client();
    let names = hosts(&["example.com", "demo-ada.example.com"]);
    reconcile(&client, &publication(&names)).await.unwrap();
    let rules = |mock: &Mock| -> Vec<(String, String)> {
        mock.with(|s| {
            s.configs[TUNNEL].1["ingress"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    (
                        r["hostname"].as_str().unwrap_or("*").to_string(),
                        r["service"].as_str().unwrap().to_string(),
                    )
                })
                .collect()
        })
    };
    let target = "http://quark.quark.svc.cluster.local:8082".to_string();
    assert_eq!(
        rules(&mock),
        [
            ("example.com".to_string(), target.clone()),
            ("wiki.example.com".to_string(), "http://wiki:80".to_string()),
            ("*.example.com".to_string(), target.clone()),
            ("*".to_string(), "http://fallback:80".to_string()),
        ]
    );
    // Unpublishing takes only Quark's own rule away.
    let names = hosts(&[]);
    reconcile(&client, &publication(&names)).await.unwrap();
    assert_eq!(
        rules(&mock),
        [
            ("wiki.example.com".to_string(), "http://wiki:80".to_string()),
            ("*.example.com".to_string(), target),
            ("*".to_string(), "http://fallback:80".to_string()),
        ]
    );
}

#[tokio::test]
async fn deeper_domains_are_warned_about_and_foreign_domains_refused() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["demo-ada.apps.example.com"]);
    let mut p = publication(&names);
    p.domain = "apps.example.com";
    let report = reconcile(&client, &p).await.unwrap();
    assert!(report.warnings[0].message.contains("universal certificate"));
    assert_eq!(mock.record_names(), hosts(&["*.apps.example.com"]));

    p.domain = "example.org";
    let err = reconcile(&client, &p).await.unwrap_err();
    assert!(matches!(err, CloudflareError::Invalid { .. }));
    assert!(err.to_string().contains("not in the zone example.com"));
}

#[tokio::test]
async fn teardown_removes_records_then_the_tunnel() {
    let mock = Mock::start().await;
    let client = mock.client();
    let names = hosts(&["example.com", "demo-ada.example.com"]);
    reconcile(&client, &publication(&names)).await.unwrap();
    mock.with(|s| {
        s.records.push(json!({"id": "keep", "name": "www.example.com", "type": "A", "content": "192.0.2.1", "proxied": true, "ttl": 1}))
    });
    let report = teardown(&client, ACCOUNT, "example.com", TUNNEL)
        .await
        .unwrap();
    assert!(report.is_complete());
    assert_eq!(mock.record_names(), hosts(&["www.example.com"]));
    assert!(
        report
            .changes
            .contains(&Change::DeletedTunnel { id: TUNNEL.into() })
    );
    assert!(client.get_tunnel(ACCOUNT, TUNNEL).await.is_err());
}
