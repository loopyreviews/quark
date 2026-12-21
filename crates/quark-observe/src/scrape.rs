use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Identity from the admitted workload, never from a metrics request body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workload {
    /// Quark username.
    pub owner: String,
    /// Job or service ID.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Optional pipeline name.
    pub pipeline: Option<String>,
}

impl Workload {
    /// Common series labels. IDs come from the server's job or service record.
    pub fn labels(&self) -> BTreeMap<String, String> {
        let mut labels = BTreeMap::from([
            ("quark_owner".into(), self.owner.clone()),
            ("quark_id".into(), self.id.clone()),
            ("quark_name".into(), self.name.clone()),
            (
                "quark_kind".into(),
                if self.id.starts_with("j-") {
                    "job"
                } else {
                    "service"
                }
                .into(),
            ),
        ]);
        if let Some(p) = &self.pipeline {
            labels.insert("quark_pipeline".into(), p.clone());
        }
        labels
    }
}

/// One pod endpoint. The server supplies the pod address and validated spec.
#[derive(Debug, Clone)]
pub struct Target {
    /// Host and port, with brackets around IPv6 literals.
    pub address: String,
    /// Absolute HTTP path.
    pub path: String,
    /// Seconds between scrapes.
    pub interval: u64,
    /// Trusted labels from the server.
    pub workload: Workload,
}

/// JSON body of the HTTP discovery endpoint.
pub fn http_sd(targets: &[Target]) -> Value {
    Value::Array(
        targets
            .iter()
            .map(|t| {
                let mut labels = t.workload.labels();
                labels.insert("__metrics_path__".into(), t.path.clone());
                labels.insert("__scrape_interval__".into(), format!("{}s", t.interval));
                labels.insert(
                    "__scrape_timeout__".into(),
                    format!("{}s", t.interval.clamp(1, 10)),
                );
                json!({"targets":[t.address],"labels":labels})
            })
            .collect(),
    )
}

/// Inputs for generating the chart's prometheus.yml. Retention belongs on the command line.
#[derive(Clone, Debug, Serialize)]
pub struct ScrapeConfig<'a> {
    /// Quark's internal host:port.
    pub address: &'a str,
    /// File containing the bearer token.
    pub token_file: &'a str,
    /// Default scrape interval in seconds.
    pub interval: u64,
    /// HTTP discovery refresh interval in seconds.
    pub refresh: u64,
}

impl ScrapeConfig<'_> {
    /// Generate the configuration for all four scrape jobs.
    pub fn yaml(&self) -> Result<String, serde_yaml::Error> {
        self.yaml_with_workloads(&[])
    }

    /// Include a snapshot for node labels that cannot be inferred from a pod
    /// name. Reload on workload changes when these two extra labels are needed.
    pub fn yaml_with_workloads(&self, workloads: &[Workload]) -> Result<String, serde_yaml::Error> {
        let auth = json!({"credentials_file":self.token_file});
        let targets = json!([{"targets":[self.address]}]);
        let timeout = self.interval.clamp(1, 10);
        let account = "/var/run/secrets/kubernetes.io/serviceaccount";
        let node_auth = json!({"credentials_file": format!("{account}/token")});
        let tls = json!({"ca_file":format!("{account}/ca.crt")});
        let value = json!({
            "global":{"scrape_interval":format!("{}s",self.interval),"scrape_timeout":format!("{timeout}s")},
            "scrape_configs":[
                {"job_name":"quark","static_configs":targets,"authorization":auth},
                // A workload is whatever somebody wrote: a script behind a file server answers
                // with no Content-Type at all, which Prometheus refuses unless told what to
                // assume. The text format is what such a target means.
                {"job_name":"workloads","honor_labels":false,"honor_timestamps":false,
                 "fallback_scrape_protocol":"PrometheusText0.0.4",
                 "follow_redirects":false,"body_size_limit":"8MB","sample_limit":20000,
                 "label_limit":64,"label_name_length_limit":256,"label_value_length_limit":4096,
                 "http_sd_configs":[{"url":format!("http://{}/internal/prometheus/sd",self.address),
                    "refresh_interval":format!("{}s",self.refresh),"authorization":auth}],
                 "relabel_configs":[{"source_labels":["quark_pipeline"],"regex":"","target_label":"quark_pipeline","replacement":"-"}],
                 "metric_relabel_configs":workload_rules()},
                {"job_name":"pushed","metrics_path":"/internal/metrics/pushed",
                 "static_configs":targets,"honor_labels":true,"authorization":auth},
                {"job_name":"nodes","scheme":"https","authorization":node_auth,"tls_config":tls,
                 "kubernetes_sd_configs":[{"role":"node","api_server":"https://kubernetes.default.svc",
                    "authorization":node_auth,"tls_config":tls}],
                 "relabel_configs":[
                    {"source_labels":["__meta_kubernetes_node_name"],"target_label":"instance"},
                    {"target_label":"__address__","replacement":"kubernetes.default.svc:443"},
                    {"source_labels":["__meta_kubernetes_node_name"],"target_label":"__metrics_path__",
                     "replacement":"/api/v1/nodes/$1/proxy/metrics/resource"}],
                 "metric_relabel_configs":node_rules(workloads)}
            ]
        });
        serde_yaml::to_string(&value)
    }
}

fn node_rules(workloads: &[Workload]) -> Vec<Value> {
    let mut rules = vec![
        json!({"action":"labeldrop","regex":"quark_.*"}),
        json!({"source_labels":["namespace","pod"],"action":"keep","regex":"quark-[a-z][a-z0-9-]*;[js]-[a-z0-9]{10}-[0-9]+-[0-9]+"}),
        json!({"source_labels":["namespace"],"regex":"quark-(.+)","target_label":"quark_owner"}),
        json!({"source_labels":["pod"],"regex":"([js]-[a-z0-9]{10})-.*","target_label":"quark_id"}),
        json!({"source_labels":["pod"],"regex":"j-.*","target_label":"quark_kind","replacement":"job"}),
        json!({"source_labels":["pod"],"regex":"s-.*","target_label":"quark_kind","replacement":"service"}),
    ];
    for w in workloads {
        let identity = regex::escape(&format!("{};{}", w.owner, w.id));
        for (label, replacement) in [
            ("quark_name", Some(&w.name)),
            ("quark_pipeline", w.pipeline.as_ref()),
        ] {
            if let Some(text) = replacement {
                rules.push(
                    json!({"source_labels":["quark_owner","quark_id"],"regex":identity,
                            "target_label":label,"replacement":text.replace('$',"$$")}),
                );
            }
        }
    }
    rules
}

// honor_labels=false guarantees that all five nonempty target labels win. Save
// only those, discard the entire reserved namespace, then restore them. The
// sentinel prevents a missing pipeline from being supplied by the exporter.
fn workload_rules() -> Vec<Value> {
    let mut rules = Vec::new();
    for key in ["owner", "id", "kind", "name", "pipeline"] {
        rules.push(
            json!({"source_labels":[format!("quark_{key}")],"target_label":format!("__tmp_{key}")}),
        );
    }
    rules
        .push(json!({"action":"labeldrop","regex":"quark_.*|(exported_)+(quark_.*|job|instance)"}));
    for key in ["owner", "id", "kind", "name", "pipeline"] {
        rules.push(
            json!({"source_labels":[format!("__tmp_{key}")],"target_label":format!("quark_{key}")}),
        );
    }
    rules.push(json!({"action":"labeldrop","regex":"__tmp_.*"}));
    rules.push(json!({"source_labels":["quark_pipeline"],"regex":"-","target_label":"quark_pipeline","replacement":""}));
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery() {
        for (interval, timeout) in [(5, "5s"), (30, "10s")] {
            let targets = http_sd(&[Target {
                address: "pod:8000".into(),
                path: "/custom".into(),
                interval,
                workload: Workload {
                    owner: "ada".into(),
                    id: "s-0123456789".into(),
                    name: "serve".into(),
                    pipeline: Some("run".into()),
                },
            }]);
            let labels = &targets[0]["labels"];
            assert_eq!(labels["__scrape_timeout__"], timeout);
            assert_eq!(labels["quark_pipeline"], "run");
            assert_eq!(labels["quark_kind"], "service");
            assert_eq!(labels["__metrics_path__"], "/custom");
        }
    }
}
