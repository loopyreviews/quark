use prometheus::{
    CounterVec, GaugeVec, HistogramOpts, HistogramVec, IntCounterVec, Opts, Registry, TextEncoder,
};

// Keep names, help strings and the order of label values next to each handle.
macro_rules! metrics {
    ($($field:ident: $kind:ident, $help:literal, [$($label:literal),*];)*) => {
        /// Shared server instruments. Use get_metric_with_label_values for checked label counts.
        #[derive(Clone)]
        pub struct Metrics {
            registry: Registry,
            $(
                #[doc = $help]
                #[doc = concat!(" Labels in order: ", stringify!($($label),*), ".")]
                pub $field: $kind,
            )*
        }

        impl Metrics {
            /// Create an isolated registry, suitable for one server or one test.
            pub fn new() -> Result<Self, prometheus::Error> {
                let registry = Registry::new();
                $(
                    let $field = metrics!(@make $kind, concat!("quark_", stringify!($field)), $help, &[$($label),*])?;
                    registry.register(Box::new($field.clone()))?;
                )*
                Ok(Self {registry, $($field,)*})
            }

            /// Current /metrics response, including HELP and TYPE directives.
            pub fn render(&self) -> Result<String, prometheus::Error> {
                TextEncoder::new().encode_to_string(&self.registry.gather())
            }
        }
    };
    (@make HistogramVec, $name:expr, $help:expr, $labels:expr) => {
        HistogramVec::new(HistogramOpts::new($name,$help),$labels)
    };
    (@make $kind:ident, $name:expr, $help:expr, $labels:expr) => {
        $kind::new(Opts::new($name,$help),$labels)
    };
}

metrics! {
    queue_depth: GaugeVec, "Jobs awaiting admission.", ["priority","pool"];
    jobs: GaugeVec, "Jobs by state.", ["quark_owner","state"];
    owner_cu_rate: GaugeVec, "Admitted compute units per hour by owner.", ["quark_owner"];
    node_cu_rate: GaugeVec, "Admitted compute units per hour by node.", ["node"];
    cu_consumed_total: CounterVec, "Lifetime compute units from settled ledger intervals.", ["quark_owner"];
    cu_limit: GaugeVec, "Configured compute unit limit.", ["quark_owner","window"];
    workload_cu_used: GaugeVec, "Ledger units of an admitted workload across all runs.", ["quark_owner","quark_kind","quark_id","quark_name","quark_pipeline"];
    running_pods: GaugeVec, "Running containers by owner and node.", ["quark_owner","node"];
    scheduler_passes_total: IntCounterVec, "Scheduler passes.", [];
    scheduler_pass_duration_seconds: HistogramVec, "Scheduler pass latency in seconds.", [];
    cu_used: GaugeVec, "Compute units used in this week or month.", ["quark_owner","window"];
    node_resources: GaugeVec, "Node cores, bytes or GPUs by category (allocatable, allocated, free or reserve).", ["node","resource","category"];
    services: GaugeVec, "Services by state.", ["quark_owner","state"];
    registry_bytes: GaugeVec, "Total registry storage in bytes.", [];
    api_requests_total: IntCounterVec, "API requests by route template.", ["method","route","status"];
    api_request_duration_seconds: HistogramVec, "API request latency in seconds.", ["method","route"];
    pod_info: GaugeVec, "One for each admitted pod.", ["quark_owner","quark_kind","quark_id","quark_name","quark_pipeline","pod","node"];
    pod_limit: GaugeVec, "Pod limits in cores or bytes.", ["quark_owner","quark_kind","quark_id","quark_name","quark_pipeline","pod","resource"];
    pod_restarts: GaugeVec, "Current pod restart count.", ["quark_owner","quark_kind","quark_id","quark_name","quark_pipeline","pod"];
    gateway_requests_total: IntCounterVec, "Gateway responses by HTTP status.", ["quark_owner","quark_kind","quark_id","quark_name","quark_pipeline","status"];
    gateway_request_duration_seconds: HistogramVec, "Gateway request latency in seconds.", ["quark_owner","quark_kind","quark_id","quark_name","quark_pipeline"];
}

#[test]
fn independent_registries() {
    let m = Metrics::new().unwrap();
    m.registry_bytes.with_label_values::<&str>(&[]).set(8.);
    m.api_requests_total
        .with_label_values(&["GET", "/jobs", "200"])
        .inc();
    m.clone()
        .api_request_duration_seconds
        .with_label_values(&["GET", "/jobs"])
        .observe(0.2);
    let text = m.render().unwrap();
    for name in [
        "quark_registry_bytes 8",
        "# TYPE quark_api_requests_total counter",
        "quark_api_request_duration_seconds_bucket",
    ] {
        assert!(text.contains(name), "{text}");
    }
    assert!(!Metrics::new().unwrap().render().unwrap().contains("/jobs"));
}
