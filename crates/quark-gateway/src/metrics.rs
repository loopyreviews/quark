//! Request counts and latency per route, in the Prometheus text format.
//!
//! Series are labelled `quark_owner`, `quark_kind`, `quark_id` and `quark_name`, the labels
//! every Quark series carries, so a member's queries see their own routes. Requests are counted
//! by status class (`2xx`..`5xx`), and their latency, measured to the response headers since a
//! stream has no end, goes into one histogram per route. The number of routes tracked is capped;
//! past the cap the route seen least recently is dropped, so a flood of hostnames cannot grow
//! memory or the scrape without bound.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Mutex;
use std::time::Duration;

/// Upper bounds of the latency buckets, in seconds.
const BUCKETS: [f64; 12] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0,
];

/// The labels of one route.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RouteLabels {
    pub owner: String,
    pub kind: &'static str,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Default)]
struct Series {
    by_class: [u64; 5],
    buckets: [u64; BUCKETS.len()],
    count: u64,
    sum: f64,
    seen: u64,
}

#[derive(Debug, Default)]
struct State {
    routes: HashMap<RouteLabels, Series>,
    tick: u64,
}

/// The gateway's request metrics.
#[derive(Debug)]
pub struct Metrics {
    max_routes: usize,
    state: Mutex<State>,
}

fn class_index(status: u16) -> usize {
    match status {
        100..=299 => 0,
        300..=399 => 1,
        400..=499 => 2,
        _ => 3,
    }
    .min(4)
}

const CLASSES: [&str; 4] = ["2xx", "3xx", "4xx", "5xx"];

/// Escapes a label value for the text format.
fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

impl Metrics {
    pub fn new(max_routes: usize) -> Metrics {
        Metrics {
            max_routes: max_routes.max(1),
            state: Mutex::new(State::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts one request. 1xx (an upgrade) counts as `2xx`.
    pub fn record(&self, route: &RouteLabels, status: u16, elapsed: Duration) {
        let mut st = self.lock();
        st.tick += 1;
        let tick = st.tick;
        if !st.routes.contains_key(route)
            && st.routes.len() >= self.max_routes
            && let Some(oldest) = st
                .routes
                .iter()
                .min_by_key(|(_, s)| s.seen)
                .map(|(k, _)| k.clone())
        {
            st.routes.remove(&oldest);
        }
        let s = st.routes.entry(route.clone()).or_default();
        s.seen = tick;
        s.by_class[class_index(status)] += 1;
        let secs = elapsed.as_secs_f64();
        for (i, le) in BUCKETS.iter().enumerate() {
            if secs <= *le {
                s.buckets[i] += 1;
            }
        }
        s.count += 1;
        s.sum += secs;
    }

    /// Everything in the Prometheus text exposition format.
    pub fn render(&self) -> String {
        let st = self.lock();
        let mut routes: Vec<(&RouteLabels, &Series)> = st.routes.iter().collect();
        routes.sort_by(|a, b| (&a.0.owner, &a.0.id).cmp(&(&b.0.owner, &b.0.id)));
        let mut out = String::new();
        let labels = |r: &RouteLabels| {
            format!(
                "quark_owner=\"{}\",quark_kind=\"{}\",quark_id=\"{}\",quark_name=\"{}\"",
                escape(&r.owner),
                r.kind,
                escape(&r.id),
                escape(&r.name)
            )
        };
        out.push_str("# HELP quark_gateway_requests_total Requests the gateway answered for a service or control, by status class.\n");
        out.push_str("# TYPE quark_gateway_requests_total counter\n");
        for (r, s) in &routes {
            let l = labels(r);
            for (i, class) in CLASSES.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "quark_gateway_requests_total{{{l},status_class=\"{class}\"}} {}",
                    s.by_class[i]
                );
            }
        }
        out.push_str("# HELP quark_gateway_request_duration_seconds Time until the response headers were sent.\n");
        out.push_str("# TYPE quark_gateway_request_duration_seconds histogram\n");
        for (r, s) in &routes {
            let l = labels(r);
            for (i, le) in BUCKETS.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "quark_gateway_request_duration_seconds_bucket{{{l},le=\"{le}\"}} {}",
                    s.buckets[i]
                );
            }
            let _ = writeln!(
                out,
                "quark_gateway_request_duration_seconds_bucket{{{l},le=\"+Inf\"}} {}",
                s.count
            );
            let _ = writeln!(
                out,
                "quark_gateway_request_duration_seconds_sum{{{l}}} {}",
                s.sum
            );
            let _ = writeln!(
                out,
                "quark_gateway_request_duration_seconds_count{{{l}}} {}",
                s.count
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(id: &str) -> RouteLabels {
        RouteLabels {
            owner: "ada".into(),
            kind: "service",
            id: id.into(),
            name: "demo \"x\"".into(),
        }
    }

    #[test]
    fn counts_classes_and_latency() {
        let m = Metrics::new(10);
        m.record(&route("s-1"), 200, Duration::from_millis(3));
        m.record(&route("s-1"), 502, Duration::from_millis(300));
        m.record(&route("s-1"), 101, Duration::from_millis(1));
        let text = m.render();
        assert!(text.contains(r#"quark_gateway_requests_total{quark_owner="ada",quark_kind="service",quark_id="s-1",quark_name="demo \"x\"",status_class="2xx"} 2"#), "{text}");
        assert!(text.contains(r#"status_class="5xx"} 1"#));
        assert!(text.contains(r#"le="0.005"} 2"#));
        assert!(text.contains(r#"le="+Inf"} 3"#));
        assert!(text.contains("quark_gateway_request_duration_seconds_count{"));
    }

    #[test]
    fn routes_are_capped() {
        let m = Metrics::new(3);
        for i in 0..10 {
            m.record(&route(&format!("s-{i}")), 200, Duration::ZERO);
        }
        let text = m.render();
        assert_eq!(text.matches("status_class=\"2xx\"").count(), 3);
        assert!(text.contains("s-9") && !text.contains("\"s-0\""));
    }
}
