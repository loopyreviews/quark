use crate::{QueryError, Upstream, Viewer, upstream};
use quark_model::{MetricQuery, MetricResult, MetricSeries};
use serde::Deserialize;
use std::time::Duration;

pub(crate) fn http_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(15))
        .build()
}

/// Errors returned by the typed metrics client.
#[derive(Debug, thiserror::Error)]
pub enum PromError {
    /// Local expression or endpoint rejection.
    #[error(transparent)]
    Confinement(#[from] QueryError),
    /// Invalid range or upstream query error.
    #[error("Check the metrics query. {0}")]
    BadQuery(String),
    /// Network or upstream failure.
    #[error("Prometheus is unavailable. Check the sidecar and retry.")]
    Unavailable,
    /// Invalid or unrepresentable data from Prometheus.
    #[error("Prometheus returned a result that cannot be shown. Query numeric samples.")]
    Unsupported,
}

/// Client for the local Prometheus sidecar.
#[derive(Clone)]
pub struct Prometheus {
    base: String,
    http: reqwest::Client,
}

fn request(viewer: Viewer<'_>, input: &MetricQuery) -> Result<Upstream, PromError> {
    let mut params = vec![("query".into(), input.query.clone())];
    let path = match (input.start, input.end, input.step) {
        (None, None, None) => "/api/v1/query",
        (Some(start), Some(end), step) => {
            let step = step.map_or(30, |s| s.secs());
            let span = (end - start).num_seconds();
            if start > end
                || end - start > chrono::Duration::days(365)
                || step == 0
                || step > 31_536_000
                || span as u64 / step >= 11000
            {
                return Err(PromError::BadQuery("Use ordered times at most a year apart, a positive step of at most one year and at most 11000 points per series.".into()));
            }
            params.extend([
                ("start".into(), start.to_rfc3339()),
                ("end".into(), end.to_rfc3339()),
                ("step".into(), step.to_string()),
            ]);
            "/api/v1/query_range"
        }
        _ => {
            return Err(PromError::BadQuery(
                "For a range supply start and end together. Omit step for an instant query.".into(),
            ));
        }
    };
    Ok(upstream(viewer, path, params)?)
}

impl Prometheus {
    /// Construct from QUARK_PROMETHEUS_URL.
    pub fn new(base: &str) -> Result<Self, reqwest::Error> {
        Ok(Self {
            base: base.trim_end_matches('/').into(),
            http: http_client()?,
        })
    }

    /// Whether the sidecar is currently accepting queries.
    pub async fn ready(&self) -> bool {
        self.http
            .get(format!("{}/-/ready", self.base))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    }

    /// Confine and run an instant or range query. Range step defaults to 30s.
    pub async fn query(
        &self,
        viewer: Viewer<'_>,
        input: &MetricQuery,
    ) -> Result<MetricResult, PromError> {
        let Upstream::Request { path, params } = request(viewer, input)? else {
            return Err(PromError::Unsupported);
        };
        let bytes = self.fetch(&path, &params).await?;
        decode(&bytes)
    }

    /// Forward only validated read endpoints and freshly encoded parameters.
    pub async fn datasource(
        &self,
        viewer: Viewer<'_>,
        path: &str,
        params: Vec<(String, String)>,
    ) -> Result<Vec<u8>, PromError> {
        match upstream(viewer, path, params)? {
            Upstream::EmptyMetadata => Ok(br#"{"status":"success","data":{}}"#.to_vec()),
            Upstream::Request { path, params } => self.fetch(&path, &params).await,
        }
    }

    async fn fetch(&self, path: &str, params: &[(String, String)]) -> Result<Vec<u8>, PromError> {
        // Label values, metadata and exemplars have GET-only routes.
        let url = format!("{}{path}", self.base);
        let request = if matches!(
            path,
            "/api/v1/query" | "/api/v1/query_range" | "/api/v1/series" | "/api/v1/labels"
        ) {
            self.http.post(url).form(params)
        } else {
            self.http.get(url).query(params)
        };
        let mut response = request.send().await.map_err(|_| PromError::Unavailable)?;
        let status = response.status();
        if status.is_server_error() {
            return Err(PromError::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| PromError::Unavailable)? {
            if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
                return Err(PromError::BadQuery(
                    "Narrow the query to return under 16 MiB.".into(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        if matches!(status.as_u16(), 400 | 422) {
            #[derive(Deserialize)]
            struct Failure {
                error: String,
            }
            let failure: Failure =
                serde_json::from_slice(&bytes).map_err(|_| PromError::Unavailable)?;
            return Err(PromError::BadQuery(failure.error));
        }
        if !status.is_success() {
            return Err(PromError::Unavailable);
        }
        Ok(bytes)
    }
}

type Point = (f64, String);
type Labels = std::collections::BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(tag = "resultType", content = "result", rename_all = "lowercase")]
enum Data {
    Vector(Vec<InstantSample>),
    Matrix(Vec<RangeSeries>),
    Scalar(Point),
}

#[derive(Deserialize)]
struct InstantSample {
    metric: Labels,
    value: Point,
}
#[derive(Deserialize)]
struct RangeSeries {
    metric: Labels,
    values: Vec<Point>,
    histograms: Option<serde::de::IgnoredAny>,
}

fn decode(bytes: &[u8]) -> Result<MetricResult, PromError> {
    #[derive(Deserialize)]
    struct Response {
        data: Data,
    }
    let response: Response = serde_json::from_slice(bytes).map_err(|_| PromError::Unsupported)?;
    let mut series = Vec::new();
    let mut add = |labels, values: Vec<Point>| -> Result<(), PromError> {
        let mut points = Vec::with_capacity(values.len());
        for (time, s) in values {
            let value = s.parse::<f64>().map_err(|_| PromError::Unsupported)?;
            // A sample that is not a number has no place in JSON, and it is how a query says
            // "nothing here": a share of nothing is 0/0. It is left out, as a gap in its series.
            if value.is_finite() {
                // Negative zero is zero to a reader, and prints as `-0`.
                points.push((time, value + 0.0));
            }
        }
        // A series with nothing left in it is not a result.
        if !points.is_empty() {
            series.push(MetricSeries { labels, points });
        }
        Ok(())
    };
    match response.data {
        Data::Scalar(v) => add(Labels::new(), vec![v])?,
        Data::Vector(samples) => {
            for s in samples {
                add(s.metric, vec![s.value])?
            }
        }
        Data::Matrix(ranges) => {
            for r in ranges {
                if r.histograms.is_some() {
                    return Err(PromError::Unsupported);
                }
                add(r.metric, r.values)?
            }
        }
    }
    Ok(MetricResult { series })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn samples() {
        for data in [
            r#"{"resultType":"vector","result":[{"metric":{},"value":[1,"2"]}]}"#,
            r#"{"resultType":"matrix","result":[{"metric":{},"values":[[1,"2"]]}]}"#,
            r#"{"resultType":"scalar","result":[1,"2"]}"#,
        ] {
            let r = decode(format!(r#"{{"data":{data}}}"#).as_bytes()).unwrap();
            assert_eq!(r.series[0].points, [(1., 2.)]);
        }
    }

    #[test]
    fn samples_that_are_not_numbers_are_gaps() {
        // One node has no GPUs, so its share of them is 0/0. The others still have theirs.
        let r = decode(
            br#"{"data":{"resultType":"matrix","result":[
                {"metric":{"node":"a"},"values":[[1,"0.5"],[2,"NaN"],[3,"0.75"]]},
                {"metric":{"node":"b"},"values":[[1,"NaN"],[2,"+Inf"],[3,"-Inf"]]},
                {"metric":{"node":"c"},"values":[[1,"-0"]]}]}}"#,
        )
        .unwrap();
        assert_eq!(r.series.len(), 2);
        assert_eq!(r.series[0].points, [(1., 0.5), (3., 0.75)]);
        assert_eq!(r.series[1].labels["node"], "c");
        assert!(r.series[1].points[0].1.is_sign_positive());
        let r = decode(br#"{"data":{"resultType":"scalar","result":[1,"NaN"]}}"#).unwrap();
        assert!(r.series.is_empty());
        // What is not a number at all is still refused.
        assert!(decode(br#"{"data":{"resultType":"scalar","result":[1,"many"]}}"#).is_err());
    }

    #[test]
    fn ranges() {
        let viewer = Viewer {
            username: "ada",
            role: quark_model::Role::Member,
        };
        let mut q: MetricQuery = serde_json::from_str(
            r#"{"query":"up","start":"2026-01-01T00:00:00Z","end":"2026-01-02T00:00:00Z"}"#,
        )
        .unwrap();
        assert!(request(viewer, &q).is_ok());
        for step in [0, 1, u64::MAX] {
            q.step = Some(quark_model::DurationSecs(step));
            assert!(request(viewer, &q).is_err());
        }
        q.step = None;
        std::mem::swap(&mut q.start, &mut q.end);
        assert!(request(viewer, &q).is_err());
        q.end = None;
        assert!(request(viewer, &q).is_err());
    }
}
