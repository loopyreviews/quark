use crate::query::latest_in_range;
use quark_model::{Chart, ChartKind, DashboardSpec, DashboardTarget, ids::validate_name};
use serde_json::{Value, json};

/// Stable UID of the confined Prometheus datasource.
pub const DATASOURCE: &str = "quark-prometheus";

/// A dashboard specification cannot be stored as supplied.
#[derive(Debug, thiserror::Error)]
#[error("Check the dashboard definition. {0}")]
pub struct DashboardError(pub(crate) String);

pub(crate) fn check_uid(uid: &str) -> Result<(), DashboardError> {
    if uid.is_empty()
        || uid.len() > 40
        || !uid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(DashboardError(
            "Use a UID of 1 to 40 letters, digits, underscores or hyphens.".into(),
        ));
    }
    Ok(())
}

/// Expand target variables in a dashboard panel or direct metrics query.
pub fn substitute(target: &DashboardTarget, query: &str) -> Result<String, DashboardError> {
    let mut expr = String::new();
    let mut rest = query;
    while let Some((before, tail)) = rest.split_once('$') {
        expr.push_str(before);
        let end = tail
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(tail.len());
        let (name, after) = tail.split_at(end);
        let value = match name {
            "job" => &target.job,
            "service" => &target.service,
            "pipeline" => &target.pipeline,
            _ => {
                expr.push('$');
                expr.push_str(name);
                rest = after;
                continue;
            }
        };
        let value = value
            .as_ref()
            .ok_or_else(|| DashboardError(format!("Specify the target for ${name}.")))?;
        validate_name("target", value).map_err(|e| DashboardError(e.to_string()))?;
        expr.push_str(value);
        rest = after;
    }
    expr.push_str(rest);
    Ok(expr)
}

/// Render a validated chart spec. Use the stored dashboard ID as the UID.
pub fn dashboard(uid: &str, spec: &DashboardSpec) -> Result<Value, DashboardError> {
    check_uid(uid)?;
    if let Some(v) = spec.validate().first() {
        return Err(DashboardError(v.message.clone()));
    }
    let datasource = json!({"type":"prometheus","uid":DATASOURCE});
    let (mut x, mut y) = (0, 0);
    let mut panels = Vec::new();
    for (i, chart) in spec.charts.iter().enumerate() {
        let width = i32::from(chart.width.unwrap_or(12));
        if x + width > 24 {
            x = 0;
            y += 8;
        }
        let kind = match chart.kind {
            ChartKind::Timeseries => "timeseries",
            ChartKind::Gauge => "gauge",
            ChartKind::Stat => "stat",
            ChartKind::Bar => "barchart",
            ChartKind::Table => "table",
        };
        // A panel of latest values (a figure, a gauge, bars, a table) asks once, as the
        // dashboard's range ends, for every series' last value in the range: a workload's series
        // end with it, and a job that is over still has its final readings. Bars and tables are
        // one row per series.
        let latest = !matches!(chart.kind, ChartKind::Timeseries);
        let table = matches!(chart.kind, ChartKind::Bar | ChartKind::Table);
        let expr = substitute(&spec.target, &chart.query)?;
        let unit = chart.unit.as_deref().unwrap_or("short");
        // Grafana colours a figure and a gauge by thresholds of its own, red from 80 up, which
        // says nothing about a step count or a byte count. A figure is a plain number and a
        // gauge one colour, with a share's gauge running to the whole.
        let mut defaults = json!({"unit":unit});
        let options = match chart.kind {
            ChartKind::Stat => json!({"colorMode":"none","graphMode":"none"}),
            ChartKind::Gauge => {
                defaults["thresholds"] =
                    json!({"mode":"absolute","steps":[{"color":"green","value":null}]});
                if let Some(whole) = match unit {
                    "percentunit" => Some(1),
                    "percent" => Some(100),
                    _ => None,
                } {
                    defaults["min"] = json!(0);
                    defaults["max"] = json!(whole);
                }
                json!({"showThresholdMarkers":false,"showThresholdLabels":false})
            }
            _ => json!({}),
        };
        panels.push(json!({
            "id":i+1,"title":chart.title,"type":kind,"datasource":datasource,
            "gridPos":{"x":x,"y":y,"w":width,"h":8},
            "fieldConfig":{"defaults":defaults,"overrides":[]},
            "options":options,
            "targets":[{"refId":"A","datasource":datasource,
                "expr":if latest{latest_in_range(&expr)}else{expr},
                "legendFormat":chart.legend.as_deref().unwrap_or("__auto"),
                "instant":latest,"range":!latest,"format":if table{"table"}else{"time_series"}}]
        }));
        x += width;
    }
    // No refresh of its own: an address cannot turn one off, only on, and the page that frames a
    // dashboard says how often to look with `refresh` in the address.
    Ok(
        json!({"uid":uid,"tags":["quark-managed"],"title":spec.title.as_ref().unwrap_or(&spec.name),"schemaVersion":41,
        "editable":false,"timezone":"browser","time":{"from":"now-6h","to":"now"},
        "refresh":"","panels":panels}),
    )
}

fn chart(title: &str, query: &str, unit: &str, legend: &str) -> Chart {
    Chart {
        title: title.into(),
        query: query.into(),
        kind: ChartKind::Timeseries,
        unit: Some(unit.into()),
        legend: Some(legend.into()),
        width: None,
    }
}

/// Built-in job dashboard for a resolved job ID.
pub fn job_dashboard(id: &str) -> DashboardSpec {
    DashboardSpec {
        name: "job".into(),
        title: Some(format!("Job {id}")),
        target: DashboardTarget {
            job: Some(id.into()),
            ..Default::default()
        },
        charts: vec![
            chart(
                "CPU usage and limit",
                r#"rate(pod_cpu_usage_seconds_total{job="nodes",quark_id="$job"}[5m]) or quark_pod_limit{job="quark",resource="cores",quark_id="$job"}"#,
                "cores",
                "{{pod}} {{resource}}",
            ),
            chart(
                "Memory and limit",
                r#"pod_memory_working_set_bytes{job="nodes",quark_id="$job"} or quark_pod_limit{job="quark",resource="bytes",quark_id="$job"}"#,
                "bytes",
                "{{pod}} {{resource}}",
            ),
            chart(
                "Restarts",
                r#"quark_pod_restarts{job="quark",quark_id="$job"}"#,
                "short",
                "{{pod}}",
            ),
            chart(
                "Compute units spent",
                r#"quark_workload_cu_used{job="quark",quark_id="$job"}"#,
                "short",
                "Units",
            ),
            chart(
                "Workload metrics",
                r#"{job=~"workloads|pushed",quark_id="$job"}"#,
                "short",
                "{{__name__}} {{instance}}",
            ),
        ],
    }
}

/// Built-in service dashboard for a resolved service ID.
pub fn service_dashboard(id: &str) -> DashboardSpec {
    DashboardSpec {
        name: "service".into(),
        title: Some(format!("Service {id}")),
        target: DashboardTarget {
            service: Some(id.into()),
            ..Default::default()
        },
        charts: vec![
            chart(
                "Requests",
                r#"sum(rate(quark_gateway_requests_total{job="quark",quark_id="$service"}[5m]))"#,
                "reqps",
                "Requests",
            ),
            chart(
                "Server errors",
                r#"sum(rate(quark_gateway_requests_total{job="quark",quark_id="$service",status_class="5xx"}[5m]))"#,
                "reqps",
                "Errors",
            ),
            chart(
                "95th percentile latency",
                r#"histogram_quantile(0.95, sum by (le) (rate(quark_gateway_request_duration_seconds_bucket{job="quark",quark_id="$service"}[5m])))"#,
                "s",
                "p95",
            ),
            chart(
                "Compute units spent",
                r#"quark_workload_cu_used{job="quark",quark_id="$service"}"#,
                "short",
                "Units",
            ),
            chart(
                "Restarts",
                r#"quark_pod_restarts{job="quark",quark_id="$service"}"#,
                "short",
                "{{pod}}",
            ),
            chart(
                "Workload metrics",
                r#"{job=~"workloads|pushed",quark_id="$service"}"#,
                "short",
                "{{__name__}} {{instance}}",
            ),
            chart(
                "Replicas",
                r#"count(quark_pod_info{job="quark",quark_id="$service"})"#,
                "short",
                "Replicas",
            ),
            chart(
                "CPU",
                r#"rate(pod_cpu_usage_seconds_total{job="nodes",quark_id="$service"}[5m])"#,
                "cores",
                "{{pod}}",
            ),
            chart(
                "Memory",
                r#"pod_memory_working_set_bytes{job="nodes",quark_id="$service"}"#,
                "bytes",
                "{{pod}}",
            ),
        ],
    }
}

/// Owner-specific overview. Include the selector even for administrators.
pub fn personal_dashboard(owner: &str) -> DashboardSpec {
    DashboardSpec {
        name: "my-work".into(),
        title: Some("My work".into()),
        target: Default::default(),
        charts: vec![
            chart(
                "Jobs",
                &format!(r#"quark_jobs{{job="quark",quark_owner="{owner}"}}"#),
                "short",
                "{{state}}",
            ),
            chart(
                "Services",
                &format!(r#"quark_services{{job="quark",quark_owner="{owner}"}}"#),
                "short",
                "{{state}}",
            ),
            chart(
                "Compute units used",
                &format!(r#"quark_cu_used{{job="quark",quark_owner="{owner}"}}"#),
                "short",
                "{{window}}",
            ),
            chart(
                "Compute units per hour",
                &format!(r#"quark_owner_cu_rate{{job="quark",quark_owner="{owner}"}}"#),
                "short",
                "Rate",
            ),
        ],
    }
}

/// Group pipeline telemetry using workload labels, which node series lack.
pub fn pipeline_dashboard(owner: &str, name: &str) -> DashboardSpec {
    let labels = format!(r#"quark_owner="{owner}",quark_pipeline="$pipeline""#);
    DashboardSpec {
        name: "pipeline".into(),
        title: Some(format!("Pipeline {name}")),
        target: DashboardTarget {
            pipeline: Some(name.into()),
            ..Default::default()
        },
        charts: vec![
            chart(
                "Running pods",
                &format!(r#"count by (quark_name) (quark_pod_info{{job="quark",{labels}}})"#),
                "short",
                "{{quark_name}}",
            ),
            chart(
                "Compute units spent",
                &format!(r#"quark_workload_cu_used{{job="quark",{labels}}}"#),
                "short",
                "{{quark_name}} {{quark_id}}",
            ),
            chart(
                "Workload metrics",
                &format!(r#"{{job=~"workloads|pushed",{labels}}}"#),
                "short",
                "{{quark_name}} {{__name__}}",
            ),
        ],
    }
}

/// Built-in platform overview. Ownerless series are visible only to admins.
pub fn platform_dashboard() -> DashboardSpec {
    DashboardSpec {
        name: "platform".into(),
        title: Some("Quark platform".into()),
        target: DashboardTarget::default(),
        charts: vec![
            chart(
                "Queue depth",
                r#"quark_queue_depth{job="quark"}"#,
                "short",
                "{{pool}} {{priority}}",
            ),
            chart(
                "Running jobs",
                r#"quark_jobs{job="quark",state="running"}"#,
                "short",
                "{{quark_owner}}",
            ),
            chart(
                "Compute units per hour by owner",
                r#"quark_owner_cu_rate{job="quark"}"#,
                "short",
                "{{quark_owner}}",
            ),
            chart(
                "Compute units per hour by node",
                r#"quark_node_cu_rate{job="quark"}"#,
                "short",
                "{{node}}",
            ),
            chart(
                "Node allocation",
                r#"quark_node_resources{job="quark",category="allocated"} / ignoring(category) (quark_node_resources{job="quark",category="allocatable"} > 0)"#,
                "percentunit",
                "{{node}} {{resource}}",
            ),
            chart(
                "Registry storage",
                r#"quark_registry_bytes{job="quark"}"#,
                "bytes",
                "Stored",
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtins() {
        for spec in [
            job_dashboard("j-0123456789"),
            service_dashboard("s-0123456789"),
            platform_dashboard(),
            personal_dashboard("ada"),
            pipeline_dashboard("ada", "train"),
        ] {
            let d = dashboard("example", &spec).unwrap();
            for p in d["panels"].as_array().unwrap() {
                let q = p["targets"][0]["expr"].as_str().unwrap();
                assert!(!q.contains('$'));
                crate::confine(q, "ada").unwrap_or_else(|e| panic!("{q} {e}"));
            }
        }
    }
    #[test]
    fn layout() {
        let mut spec = platform_dashboard();
        spec.target.pipeline = Some("run".into());
        spec.charts[0].query = r#"x{quark_pipeline="$pipeline"}"#.into();
        for (i, kind) in [
            ChartKind::Bar,
            ChartKind::Gauge,
            ChartKind::Stat,
            ChartKind::Table,
        ]
        .into_iter()
        .enumerate()
        {
            spec.charts[i].width = Some([8, 16, 20, 8][i]);
            spec.charts[i].kind = kind;
        }
        spec.charts[1].unit = Some("percentunit".into());
        let d = dashboard("test", &spec).unwrap();
        assert_eq!(d["refresh"], "");
        let panels = &d["panels"];
        assert_eq!(
            panels[0]["targets"][0]["expr"],
            r#"last_over_time(x{quark_pipeline="run"}[$__range])"#
        );
        // A gauge is one colour and a share's runs to the whole; a figure is a plain number.
        let gauge = &panels[1]["fieldConfig"]["defaults"];
        assert_eq!(gauge["thresholds"]["steps"].as_array().unwrap().len(), 1);
        assert_eq!((&gauge["min"], &gauge["max"]), (&json!(0), &json!(1)));
        assert_eq!(panels[1]["options"]["showThresholdMarkers"], false);
        assert_eq!(panels[2]["options"]["colorMode"], "none");
        assert_eq!(
            panels[2]["fieldConfig"]["defaults"]["thresholds"],
            Value::Null
        );
        assert_eq!(panels[4]["options"], json!({}));
        for (i, (kind, x, y)) in [
            ("barchart", 0, 0),
            ("gauge", 8, 0),
            ("stat", 0, 8),
            ("table", 0, 16),
            ("timeseries", 8, 16),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(panels[i]["type"], kind);
            assert_eq!(panels[i]["gridPos"]["x"], x);
            assert_eq!(panels[i]["gridPos"]["y"], y);
            // A line asks across the range. Every other kind asks once, as the range ends, for
            // the last value each series had in it.
            let target = &panels[i]["targets"][0];
            let latest = kind != "timeseries";
            assert_eq!(target["instant"], latest, "{kind}");
            assert_eq!(target["range"], !latest, "{kind}");
            let expr = target["expr"].as_str().unwrap();
            assert_eq!(expr.contains("[$__range"), latest, "{kind}: {expr}");
            assert_eq!(
                target["format"],
                if matches!(kind, "barchart" | "table") {
                    "table"
                } else {
                    "time_series"
                },
                "{kind}"
            );
        }
        spec.target.pipeline = Some("x\"}".into());
        assert!(dashboard("test", &spec).is_err());
        spec.target.pipeline = None;
        assert!(dashboard("test", &spec).is_err());
    }
}
