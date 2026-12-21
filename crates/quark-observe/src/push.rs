use crate::Workload;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// Push limits apply before reserved labels are stripped.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Maximum bytes per request.
    pub body: usize,
    /// Live series per workload.
    pub series: usize,
    /// Labels per sample.
    pub labels: usize,
    /// Bytes per metric name, label name or decoded value.
    pub length: usize,
    /// Total bytes of rendered series keys across all workloads.
    pub bytes: usize,
    /// Maximum series count across all workloads.
    pub total: usize,
    /// Expiration since each series was last pushed.
    pub ttl: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            body: 1 << 20,
            series: 5000,
            labels: 32,
            length: 1024,
            bytes: 32 << 20,
            total: 100_000,
            ttl: Duration::from_secs(300),
        }
    }
}

/// Rejections leave all unexpired series unchanged.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PushError {
    /// Configured maximum exceeded.
    #[error("The {what} is {actual}. Reduce it to at most {limit}.")]
    Limit {
        /// Limit name and units.
        what: &'static str,
        /// Observed value.
        actual: usize,
        /// Inclusive maximum.
        limit: usize,
    },
    /// Invalid text exposition.
    #[error("Check metrics line {line}. {reason}")]
    Invalid {
        /// One-based input line.
        line: usize,
        /// Explanation.
        reason: &'static str,
    },
}

fn check(what: &'static str, actual: usize, limit: usize) -> Result<(), PushError> {
    if actual > limit {
        Err(PushError::Limit {
            what,
            actual,
            limit,
        })
    } else {
        Ok(())
    }
}

type Series = BTreeMap<String, (f64, Instant)>;

/// In-memory last values. Serialize push and end notifications with the
/// server's workload lifecycle check. Use a fresh store after a restart.
#[derive(Default)]
pub struct PushStore {
    limits: Limits,
    finishing: BTreeSet<String>,
    live: BTreeMap<String, Series>,
}

impl PushStore {
    /// Create an empty store with explicit resource limits.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    /// Accept a complete batch from the authenticated workload. Timestamps
    /// and exemplars are validated but never replayed at scrape time.
    pub fn push(
        &mut self,
        workload: &Workload,
        body: &[u8],
        now: Instant,
    ) -> Result<usize, PushError> {
        check("body size in bytes", body.len(), self.limits.body)?;
        let input = std::str::from_utf8(body).map_err(|e| PushError::Invalid {
            line: 1 + body[..e.valid_up_to()]
                .iter()
                .filter(|b| **b == b'\n')
                .count(),
            reason: "Send UTF-8 text.",
        })?;
        let mut batch = BTreeMap::new();
        let mut metadata = BTreeSet::new();
        let mut types = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut eof = false;
        for (i, line) in input.lines().enumerate() {
            let mut p = Parser {
                rest: line,
                line: i + 1,
                limits: &self.limits,
            };
            p.space();
            if p.rest.is_empty() {
                continue;
            }
            if eof || line.contains('\0') {
                return Err(p.invalid("Unexpected data or NUL byte."));
            }
            if p.take("#") {
                p.space();
                let directive = p.word();
                p.space();
                match directive {
                    "EOF" if p.rest.is_empty() => {
                        eof = true;
                        continue;
                    }
                    "EOF" => return Err(p.invalid("Expected the end of the exposition.")),
                    "HELP" | "TYPE" | "UNIT" => {
                        let name = p.name(true)?;
                        if !metadata.insert((name, directive)) || seen.contains(name) {
                            return Err(p.invalid("Place each directive once before its samples."));
                        }
                        p.separator()?;
                        match directive {
                            "TYPE"
                                if !matches!(
                                    p.rest.trim_end(),
                                    "counter"
                                        | "gauge"
                                        | "histogram"
                                        | "summary"
                                        | "untyped"
                                        | "unknown"
                                        | "info"
                                        | "stateset"
                                        | "gaugehistogram"
                                ) =>
                            {
                                return Err(p.invalid("Unknown metric type."));
                            }
                            "TYPE" => {
                                let kind = p.rest.trim_end();
                                let suffixes: &[&str] = match kind {
                                    "histogram" => &["_bucket", "_count", "_sum"],
                                    "gaugehistogram" => &["_bucket", "_gcount", "_gsum"],
                                    "summary" => &["_count", "_sum"],
                                    "counter" => &["_total"],
                                    _ => &[],
                                };
                                if suffixes
                                    .iter()
                                    .any(|suffix| seen.contains(format!("{name}{suffix}").as_str()))
                                {
                                    return Err(
                                        p.invalid("Place TYPE before the first family sample.")
                                    );
                                }
                                types.insert(name, kind);
                            }
                            "HELP" => {
                                let mut chars = p.rest.chars();
                                while let Some(c) = chars.next() {
                                    if c == '\\' && !matches!(chars.next(), Some('\\' | 'n')) {
                                        return Err(p.invalid("Invalid HELP escape."));
                                    }
                                }
                            }
                            "UNIT" => {
                                p.name(false)?;
                                p.end()?;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                continue;
            }
            let name = p.name(true)?;
            seen.insert(name);
            let spaced = p.space();
            let mut labels = if p.take("{") {
                let labels = p.labels()?;
                p.separator()?;
                labels
            } else if spaced {
                BTreeMap::new()
            } else {
                return Err(p.invalid("Separate the sample and value with whitespace."));
            };
            let value = p.number()?;
            p.check_family(&types, name, &labels, value)?;
            p.space();
            if !p.rest.is_empty() && !p.rest.starts_with('#') {
                p.timestamp()?;
                p.space();
            }
            if p.take("#") {
                p.space();
                if !p.take("{") || p.labels()?.is_empty() {
                    return Err(p.invalid("Expected exemplar labels."));
                }
                p.separator()?;
                p.number()?;
                p.space();
                if !p.rest.is_empty() {
                    p.timestamp()?;
                }
            }
            p.end()?;
            labels.retain(|k, v| {
                !v.is_empty() && !k.starts_with("quark_") && k != "job" && k != "instance"
            });
            labels.extend(workload.labels());
            let mut key = format!("{name}{{");
            for (i, (k, v)) in labels.iter().enumerate() {
                if i > 0 {
                    key.push(',')
                }
                key.push_str(k);
                key.push_str("=\"");
                for c in v.chars() {
                    match c {
                        '\n' => key.push_str("\\n"),
                        '"' => key.push_str("\\\""),
                        '\\' => key.push_str("\\\\"),
                        _ => key.push(c),
                    }
                }
                key.push('"');
            }
            key.push('}');
            if batch.insert(key, (value, now)).is_some() {
                return Err(p.invalid("A series occurs twice in this push."));
            }
            check("workload series count", batch.len(), self.limits.series)?;
        }
        self.expire(now);
        let current = self.live.get(&workload.id);
        let mut total: usize = self.live.values().map(Series::len).sum();
        let mut bytes: usize = self
            .live
            .values()
            .flat_map(Series::keys)
            .map(String::len)
            .sum();
        let mut count = current.map_or(0, Series::len);
        for key in batch.keys() {
            if current.is_none_or(|s| !s.contains_key(key)) {
                count += 1;
                total += 1;
                bytes += key.len();
            }
        }
        check("workload series count", count, self.limits.series)?;
        check("total series count", total, self.limits.total)?;
        check("total series key size in bytes", bytes, self.limits.bytes)?;
        let accepted = batch.len();
        if accepted > 0 {
            self.live
                .entry(workload.id.clone())
                .or_default()
                .extend(batch);
        }
        Ok(accepted)
    }

    /// Preserve an ending workload for one final scrape, subject to the usual TTL.
    pub fn finish(&mut self, id: &str, now: Instant) {
        self.expire(now);
        if let Some(series) = self.live.get_mut(id) {
            for (_, time) in series.values_mut() {
                *time = now;
            }
            self.finishing.insert(id.to_owned());
        }
    }

    /// Remove all samples when the workload ends. Safe to repeat.
    pub fn end(&mut self, id: &str) {
        self.finishing.remove(id);
        self.live.remove(id);
    }

    fn expire(&mut self, now: Instant) {
        self.live.retain(|_, series| {
            series.retain(|_, (_, at)| now.saturating_duration_since(*at) < self.limits.ttl);
            !series.is_empty()
        });
        self.finishing.retain(|id| self.live.contains_key(id));
    }

    /// Text 0.0.4 body for the trusted pushed scrape. Metadata is local to
    /// each push and cannot safely describe another workload's metric family.
    pub fn render(&mut self, now: Instant) -> String {
        self.expire(now);
        let mut out = String::new();
        for (key, (value, _)) in self.live.values().flatten() {
            out.push_str(key);
            out.push(' ');
            if value.is_infinite() {
                out.push_str(if value.is_sign_positive() {
                    "+Inf"
                } else {
                    "-Inf"
                })
            } else {
                out.push_str(&value.to_string())
            }
            out.push('\n');
        }
        for id in std::mem::take(&mut self.finishing) {
            self.live.remove(&id);
        }
        out
    }
}

struct Parser<'a> {
    rest: &'a str,
    line: usize,
    limits: &'a Limits,
}
impl<'a> Parser<'a> {
    fn invalid(&self, reason: &'static str) -> PushError {
        PushError::Invalid {
            line: self.line,
            reason,
        }
    }
    fn take(&mut self, s: &str) -> bool {
        if let Some(t) = self.rest.strip_prefix(s) {
            self.rest = t;
            true
        } else {
            false
        }
    }
    fn space(&mut self) -> bool {
        let len = self.rest.len();
        self.rest = self.rest.trim_start_matches([' ', '\t']);
        len != self.rest.len()
    }
    fn separator(&mut self) -> Result<(), PushError> {
        if self.space() {
            Ok(())
        } else {
            Err(self.invalid("Expected whitespace."))
        }
    }
    fn end(&mut self) -> Result<(), PushError> {
        self.space();
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(self.invalid("Unexpected trailing text."))
        }
    }
    fn word(&mut self) -> &'a str {
        let end = self.rest.find([' ', '\t']).unwrap_or(self.rest.len());
        let (value, rest) = self.rest.split_at(end);
        self.rest = rest;
        value
    }
    fn name(&mut self, metric: bool) -> Result<&'a str, PushError> {
        let len = self
            .rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || metric && *b == b':')
            .count();
        let (name, rest) = self.rest.split_at(len);
        if len == 0 || name.as_bytes()[0].is_ascii_digit() || (!metric && name.starts_with("__")) {
            return Err(self.invalid("Invalid metric or reserved label name."));
        }
        check("name length in bytes", len, self.limits.length)?;
        self.rest = rest;
        Ok(name)
    }
    fn labels(&mut self) -> Result<BTreeMap<String, String>, PushError> {
        let mut labels = BTreeMap::new();
        loop {
            self.space();
            if self.take("}") {
                return Ok(labels);
            }
            let name = self.name(false)?;
            self.space();
            if !self.take("=") {
                return Err(self.invalid("Expected '=' after the label name."));
            }
            self.space();
            if !self.take("\"") {
                return Err(self.invalid("Quote each label value."));
            }
            let mut val = String::new();
            loop {
                let Some(c) = self.rest.chars().next() else {
                    return Err(self.invalid("Unterminated label value."));
                };
                self.rest = &self.rest[c.len_utf8()..];
                match c {
                    '"' => break,
                    '\\' if self.take("n") => val.push('\n'),
                    '\\' if self.take("\\") => val.push('\\'),
                    '\\' if self.take("\"") => val.push('"'),
                    '\\' => return Err(self.invalid("Invalid label escape.")),
                    _ => val.push(c),
                }
            }
            check("label value length in bytes", val.len(), self.limits.length)?;
            if labels.insert(name.into(), val).is_some() {
                return Err(self.invalid("Duplicate label name."));
            }
            check("label count", labels.len(), self.limits.labels)?;
            self.space();
            if self.take("}") {
                return Ok(labels);
            }
            if !self.take(",") {
                return Err(self.invalid("Separate labels with commas."));
            }
        }
    }
    fn number(&mut self) -> Result<f64, PushError> {
        let s = self.word();
        match s {
            "NaN" => Ok(f64::NAN),
            "+Inf" | "Inf" => Ok(f64::INFINITY),
            "-Inf" => Ok(f64::NEG_INFINITY),
            _ => s
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or_else(|| self.invalid("Expected a number, NaN, +Inf or -Inf.")),
        }
    }
    // Families may be pushed incrementally. Check each declared component
    // without requiring all buckets and quantiles in every request.
    fn check_family(
        &self,
        types: &BTreeMap<&str, &str>,
        name: &str,
        labels: &BTreeMap<String, String>,
        value: f64,
    ) -> Result<(), PushError> {
        match types.get(name).copied() {
            Some("summary") => {
                if !labels
                    .get("quantile")
                    .and_then(|q| q.parse::<f64>().ok())
                    .is_some_and(|q| (0.0..=1.0).contains(&q))
                {
                    return Err(self.invalid("A summary needs a quantile between 0 and 1."));
                }
            }
            Some("histogram" | "gaugehistogram") => {
                return Err(self.invalid("Use histogram bucket, count or sum samples."));
            }
            Some(_) => {}
            None => {
                if let Some((family, suffix)) = name.rsplit_once('_') {
                    let kind = types.get(family).copied();
                    let histogram = matches!(kind, Some("histogram" | "gaugehistogram"));
                    if histogram
                        && suffix == "bucket"
                        && !labels
                            .get("le")
                            .and_then(|s| s.parse::<f64>().ok())
                            .is_some_and(|v| !v.is_nan())
                    {
                        return Err(self.invalid("A histogram bucket needs a numeric le label."));
                    }
                    if ((histogram && matches!(suffix, "bucket" | "count" | "gcount"))
                        || (kind == Some("summary") && suffix == "count"))
                        && (!value.is_finite() || value < 0.)
                    {
                        return Err(self.invalid("Counts must be finite and nonnegative."));
                    }
                }
            }
        }
        Ok(())
    }

    fn timestamp(&mut self) -> Result<(), PushError> {
        let s = self.word();
        if s.parse::<i64>().is_ok()
            || (s.contains(['.', 'e', 'E'])
                && s.parse::<f64>()
                    .is_ok_and(|v| v.is_finite() && v.abs() < i64::MAX as f64))
        {
            Ok(())
        } else {
            Err(self.invalid("Invalid timestamp."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> Workload {
        Workload {
            owner: "ada".into(),
            id: "j-0123456789".into(),
            name: "train".into(),
            pipeline: None,
        }
    }

    #[test]
    fn exposition() {
        let now = Instant::now();
        let mut store = PushStore::default();
        let body = r#"# HELP seconds Time\nspent
# TYPE seconds histogram
seconds_bucket{le="1",quark_owner="grace",quark_extra="oops",job="forged"} 1 123
seconds_bucket{le="+Inf"} 2 # {trace_id="abc"} 1.2 123.4
seconds_count 2
seconds_sum 3.1
# TYPE size summary
size{quantile=".95",note="a\\b\"\nc",} 2e-5
size_sum +Inf
size_count 2
missing NaN
m:x -Inf
# EOF
"#;
        assert_eq!(store.push(&job(), body.as_bytes(), now).unwrap(), 9);
        let text = store.render(now);
        assert_eq!(text.matches("quark_owner=\"ada\"").count(), 9);
        for bad in ["forged", "grace", "oops", " 123", "trace_id"] {
            assert!(!text.contains(bad))
        }
        assert!(text.contains(r#"note="a\\b\"\nc""#));
        assert_eq!(store.push(&job(), text.as_bytes(), now).unwrap(), 9);
        assert_eq!(store.render(now), text);
    }
    #[test]
    fn invalid_batches_are_atomic() {
        let now = Instant::now();
        let mut s = PushStore::default();
        for bad in [
            "x",
            "2m 1",
            "x 1 1 1",
            "x 1 NaN",
            "x 1e9999",
            "x 1e",
            "x{}3",
            "x{a=1} 3",
            "x{a=\"\\q\"} 3",
            "x{__name__=\"y\"} 1",
            "x{a=\"1\",a=\"2\"} 2",
            "x{a=\"v\" 2",
            "x{a=\"v\"b=\"v\"} 2",
            "# HELP x \\q",
            "# TYPE x wrong",
            "# TYPE x histogram\nx_bucket 1",
            "# TYPE x histogram\nx_bucket{le=\"NaN\"} 1",
            "# TYPE x histogram\nx_count -1",
            "x_bucket{le=\"1\"} 1\n# TYPE x histogram",
            "# TYPE x summary\nx{quantile=\"1.1\"} 3",
            "# TYPE x gauge\n# TYPE x counter",
            "# EOF\nx 1",
            "x 1\nx 2",
            "x 1 # {} 0",
            "x 1\0",
            "m{a=\"unterminated",
        ] {
            assert!(
                s.push(&job(), format!("good 1\n{bad}").as_bytes(), now)
                    .is_err(),
                "{bad}"
            );
            assert!(s.render(now).is_empty());
        }
        assert!(s.push(&job(), &[255], now).is_err());
    }
    #[test]
    fn global_limits_and_restarts() {
        let now = Instant::now();
        let mut s = PushStore::new(Limits {
            total: 1,
            ..Limits::default()
        });
        let mut other = job();
        other.id = "s-0123456789".into();
        s.push(&job(), b"x 1", now).unwrap();
        assert!(matches!(
            s.push(&other, b"x 1", now),
            Err(PushError::Limit {
                actual: 2,
                limit: 1,
                ..
            })
        ));
        s.end(&job().id);
        s.end(&job().id);
        s.push(&other, b"x 1", now).unwrap();
        assert!(s.render(now).contains("service"));
        let mut fresh = PushStore::new(Limits {
            bytes: 2,
            ..Limits::default()
        });
        assert_eq!(fresh.render(now), "");
        assert!(matches!(
            fresh.push(&other, b"x 1", now),
            Err(PushError::Limit { limit: 2, .. })
        ));
    }

    #[test]
    fn limits_and_expiration() {
        let now = Instant::now();
        let mut s = PushStore::new(Limits {
            series: 2,
            body: 30,
            labels: 1,
            length: 4,
            ..Limits::default()
        });
        s.push(&job(), b"x 1\ny 2", now).unwrap();
        for bad in [
            "z 1",
            "x{a=\"1\",b=\"2\"} 1",
            "x{a=\"12345\"} 1",
            "longname 1",
            "x 1 # this line exceeds the limit",
        ] {
            assert!(
                matches!(s.push(&job(),bad.as_bytes(),now),Err(PushError::Limit{actual,limit,..}) if actual>limit)
            );
        }
        s.push(&job(), b"x 3", now + Duration::from_secs(1))
            .unwrap();
        let text = s.render(now + Duration::from_secs(300));
        assert_eq!(text.lines().count(), 1);
        assert!(text.ends_with(" 3\n"));
        s.end(&job().id);
        assert_eq!(s.render(now), "");
    }
}
