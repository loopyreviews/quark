//! Keep the sidecar configuration in sync without requiring Helm in unit tests.
use quark_observe::{ScrapeConfig, grafana_env};
use std::collections::BTreeMap;

#[test]
fn prometheus_config_matches_generator() {
    let rendered = ScrapeConfig {
        address: "127.0.0.1:QUARK_API_PORT",
        token_file: "/etc/quark/token/metrics-token",
        interval: 15,
        refresh: 15,
    }
    .yaml()
    .unwrap();
    assert_eq!(
        rendered,
        include_str!("../../../deploy/chart/prometheus.yml")
    );
}
#[test]
fn grafana_settings_match_generator() {
    let template = include_str!("../../../deploy/chart/templates/_grafana.tpl");
    let start = template.find("- name: GF_SERVER_HTTP_ADDR").unwrap();
    let end = template.find("{{- end }}").unwrap();
    let yaml = template[start..end].replace(
        r#"{{ printf "%s/grafana/" (trimAll "/" .Values.config.QUARK_BASE_URL) | quote }}"#,
        "https://example.com/grafana/",
    );
    let items: Vec<BTreeMap<String, String>> = serde_yaml::from_str(&yaml).unwrap();
    let env: BTreeMap<_, _> = items
        .iter()
        .map(|e| (e["name"].as_str(), e["value"].clone()))
        .collect();
    assert_eq!(env.len(), items.len());
    assert_eq!(
        env,
        grafana_env("https://example.com").into_iter().collect()
    );
}
