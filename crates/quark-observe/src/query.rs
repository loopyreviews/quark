use lrpar::Lexer;
use promql_parser::{
    label::{MatchOp, Matcher},
    parser::{self, Expr, VectorSelector, value::ValueType},
};
use quark_model::{Role, ids::validate_username};

/// Identity resolved by Quark from the session or authenticated Grafana user.
#[derive(Clone, Copy, Debug)]
pub struct Viewer<'a> {
    /// Quark login.
    pub username: &'a str,
    /// Current role from the server's store.
    pub role: Role,
}

/// Reasons a query could not be safely forwarded.
#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    /// Neither a valid principal nor an allowed endpoint.
    #[error("This identity or metrics route is unavailable. Check the login and API path.")]
    Denied,
    /// A request parameter or expression could not be interpreted.
    #[error("Check the Prometheus request. {0}")]
    Invalid(String),
    /// Unsafe syntax or failed round trip.
    #[error("Simplify the expression. It cannot be safely confined to this account.")]
    Unsupported,
}

fn parse(input: &str) -> Result<Expr, QueryError> {
    // Bound recursion before the parser can construct (or drop) a deep tree.
    if input.len() > 16 * 1024
        || parser::lexer(input)
            .map_err(QueryError::Invalid)?
            .iter()
            .take(257)
            .count()
            > 256
    {
        return Err(QueryError::Unsupported);
    }
    parser::parse(input).map_err(QueryError::Invalid)
}

fn restrict(selector: &mut VectorSelector, username: &str) -> Result<(), QueryError> {
    if !selector.matchers.or_matchers.is_empty() {
        return Err(QueryError::Unsupported);
    }
    let matchers = &mut selector.matchers.matchers;
    // Existing constraints must remain conjuncts, even if contradictory.
    let owner = Matcher::new(MatchOp::Equal, "quark_owner", username);
    if !matchers.contains(&owner) {
        matchers.push(owner);
    }
    // The parser's Display sorts matchers by their escaped spelling.
    matchers.sort_by_cached_key(ToString::to_string);
    Ok(())
}

fn visit(expr: &mut Expr, username: &str) -> Result<(), QueryError> {
    match expr {
        Expr::VectorSelector(v) => restrict(v, username)?,
        Expr::MatrixSelector(m) => restrict(&mut m.vs, username)?,
        Expr::Aggregate(a) => {
            if let Some(p) = &mut a.param {
                visit(p, username)?;
            }
            visit(&mut a.expr, username)?;
        }
        Expr::Unary(u) => visit(&mut u.expr, username)?,
        Expr::Binary(b) => {
            visit(&mut b.lhs, username)?;
            visit(&mut b.rhs, username)?;
        }
        Expr::Paren(p) => visit(&mut p.expr, username)?,
        Expr::Subquery(s) => visit(&mut s.expr, username)?,
        // info() can read other series implicitly, outside its argument tree.
        Expr::Call(c) if c.func.name != "info" => {
            for a in &mut c.args.args {
                visit(a, username)?
            }
        }
        Expr::NumberLiteral(_) | Expr::StringLiteral(_) => {}
        Expr::Call(_) | Expr::Extension(_) => return Err(QueryError::Unsupported),
    }
    Ok(())
}

/// Add an exact owner constraint to every selector. Refuse any expression
/// whose serialized tree differs from the intended one.
pub fn confine(query: &str, username: &str) -> Result<String, QueryError> {
    rewrite(query, username, false)
}

fn rewrite(query: &str, username: &str, selector_only: bool) -> Result<String, QueryError> {
    validate_username(username).map_err(|_| QueryError::Denied)?;
    // Guard against panics in third-party number and duration parsing.
    std::panic::catch_unwind(|| {
        let mut expr = parse(query)?;
        if selector_only
            && !matches!(&expr,Expr::VectorSelector(v) if v.at.is_none() && v.offset.is_none())
        {
            return Err(QueryError::Invalid(
                "Use a single selector in each match[].".into(),
            ));
        }
        visit(&mut expr, username)?;
        let text = expr.to_string();
        if parse(&text)? != expr {
            return Err(QueryError::Unsupported);
        }
        Ok(text)
    })
    .map_err(|_| QueryError::Unsupported)?
}

/// What a Grafana panel of latest values asks, once, as its dashboard's range ends: every series'
/// last value in the range. A workload's series end with it, so asking a job that is over what it
/// reports "now" finds nothing, while its final readings are still in the range.
///
/// A bare selector is read from its samples. Any other set of series is what reports as the
/// range ends, joined by the last value of each series that stopped before, taken along the
/// range. A query that is not a set of series (a number) has no history and is left as it is, and
/// so is one that does not parse: Prometheus says what is wrong with it better than this can.
pub(crate) fn latest_in_range(query: &str) -> String {
    std::panic::catch_unwind(|| {
        let expr = parse(query).ok()?;
        // The parser's own spelling: a comment or a stray space in the query cannot break the
        // expression built around it.
        let text = expr.to_string();
        if parse(&text).ok()? != expr {
            return None;
        }
        match &expr {
            Expr::VectorSelector(v) if v.at.is_none() && v.offset.is_none() => {
                Some(format!("last_over_time({text}[$__range])"))
            }
            e if e.value_type() == ValueType::Vector => Some(format!(
                "({text}) or last_over_time(({text})[$__range:$__interval])"
            )),
            _ => None,
        }
    })
    .ok()
    .flatten()
    .unwrap_or_else(|| query.to_owned())
}

/// Only forward the returned path and pairs, never the original URI or body.
#[derive(Debug, PartialEq, Eq)]
pub enum Upstream {
    /// Fresh request to the trusted Prometheus base URL.
    Request {
        /// Full path beginning with /api/v1/.
        path: String,
        /// Decoded pairs to re-encode once, preserving repeated match[].
        params: Vec<(String, String)>,
    },
    /// Return {"status":"success","data":{}} locally. The global metadata
    /// endpoint has no tenant matcher support.
    EmptyMetadata,
}

/// Translate a datasource request. Combine decoded GET and form parameters
/// before calling this function. Pass the path after /internal/prom.
pub fn upstream(
    viewer: Viewer<'_>,
    path: &str,
    mut params: Vec<(String, String)>,
) -> Result<Upstream, QueryError> {
    let endpoint = path.strip_prefix("/api/v1/").ok_or(QueryError::Denied)?;
    let query = match endpoint {
        "query" | "query_range" | "query_exemplars" => true,
        "labels" | "series" | "metadata" => false,
        _ if endpoint
            .strip_prefix("label/")
            .and_then(|s| s.strip_suffix("/values"))
            .is_some_and(|n| {
                !n.is_empty()
                    && !n.as_bytes()[0].is_ascii_digit()
                    && n.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
            }) =>
        {
            false
        }
        _ => return Err(QueryError::Denied),
    };
    if viewer.role != Role::Admin {
        validate_username(viewer.username).map_err(|_| QueryError::Denied)?;
        if endpoint == "metadata" {
            return Ok(Upstream::EmptyMetadata);
        }
        let field = if query { "query" } else { "match[]" };
        let count = params.iter().filter(|(k, _)| k == field).count();
        if query && count != 1 {
            return Err(QueryError::Invalid("Provide exactly one query.".into()));
        }
        if count > 64 {
            return Err(QueryError::Unsupported);
        }
        for (key, value) in &mut params {
            if key == field {
                *value = rewrite(value, viewer.username, !query)?;
            } else if !matches!(
                key.as_str(),
                "time"
                    | "start"
                    | "end"
                    | "step"
                    | "timeout"
                    | "limit"
                    | "stats"
                    | "lookback_delta"
            ) {
                return Err(QueryError::Invalid(format!(
                    "Unsupported parameter {key:?}."
                )));
            }
        }
        if count == 0 {
            params.push((
                field.into(),
                format!("{{quark_owner=\"{}\"}}", viewer.username),
            ))
        }
    }
    Ok(Upstream::Request {
        path: path.into(),
        params,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confined_trees() {
        for (q, want) in [
            ("up", "up{OWNER}"),
            (
                "count by (pod) (x or y)",
                "count by(pod) (x{OWNER} or y{OWNER})",
            ),
            (r#"absent(x{quark_owner="ada"})"#, "absent(x{OWNER})"),
            (
                "(a > bool 3) * on(pod) group_right(zone) b",
                "(a{OWNER} > bool 3) * on(pod) group_right(zone) b{OWNER}",
            ),
            (
                "absent_over_time(x[10m]) unless y",
                "absent_over_time(x{OWNER}[10m]) unless y{OWNER}",
            ),
            (
                r#"x{quark_owner=~".*",zone!~"a|b"}"#,
                r#"x{OWNER,quark_owner=~".*",zone!~"a|b"}"#,
            ),
            (
                r#"x{quark_owner="grace"}"#,
                r#"x{OWNER,quark_owner="grace"}"#,
            ),
            (
                r#"{__name__=~"x.+",a!="b"}"#,
                r#"{__name__=~"x.+",a!="b",OWNER}"#,
            ),
            (
                "sum by (pod) (rate(x[5m])) / ignoring(zone) group_left(node) avg without(instance) (y)",
                "sum by(pod) (rate(x{OWNER}[5m])) / ignoring(zone) group_left(node) avg without(instance) (y{OWNER})",
            ),
            (
                "topk(scalar(n), x) and on(pod) y",
                "topk(scalar(n{OWNER}),x{OWNER}) and on(pod) y{OWNER}",
            ),
            (
                "max_over_time((x + y)[30m:1m] @ end() offset 1h)",
                "max_over_time((x{OWNER} + y{OWNER})[30m:1m] @ end() offset 1h)",
            ),
            (
                "absent(x offset -5m @ 1234)",
                "absent(x{OWNER} @ 1234 offset -5m)",
            ),
            ("-rate(a[5m] @ start())", "-rate(a{OWNER}[5m] @ start())"),
            (
                r#"label_replace(x,"a","$1","b","(.*)")"#,
                r#"label_replace(x{OWNER},"a","$1","b","(.*)")"#,
            ),
            (
                r#"a{note="\"} or other #"}"#,
                r#"a{note="\"} or other #",OWNER}"#,
            ),
            ("x # or y", "x{OWNER}"),
            ("vector(2)", "vector(2)"),
            // What the dashboard page asks for a latest value once its work is over.
            (
                r#"last_over_time(train_loss{quark_id="j-1"}[21600s])"#,
                r#"last_over_time(train_loss{quark_id="j-1",OWNER}[21600s])"#,
            ),
            (
                "last_over_time((sum(rate(x[1m])))[21600s:15s])",
                "last_over_time((sum(rate(x{OWNER}[1m])))[21600s:15s])",
            ),
        ] {
            let got = confine(q, "ada").unwrap_or_else(|e| panic!("{q} {e}"));
            assert_eq!(
                parse(&got).unwrap(),
                parse(&want.replace("OWNER", r#"quark_owner="ada""#)).unwrap(),
                "{q}"
            );
        }
    }
    #[test]
    fn latest_values() {
        for (q, want) in [
            (
                r#"train_step{quark_id="j-1"}"#,
                r#"last_over_time(train_step{quark_id="j-1"}[$__range])"#,
            ),
            ("  up # how many\n", "last_over_time(up[$__range])"),
            (
                "sum(rate(x[1m]))",
                "(sum(rate(x[1m]))) or last_over_time((sum(rate(x[1m])))[$__range:$__interval])",
            ),
            // A selector that looks elsewhere in time is not read from the range's samples.
            (
                "up offset 5m",
                "(up offset 5m) or last_over_time((up offset 5m)[$__range:$__interval])",
            ),
            (
                "a or b",
                "(a or b) or last_over_time((a or b)[$__range:$__interval])",
            ),
            // Not a set of series, or not PromQL: left for Prometheus to answer.
            ("1 + 1", "1 + 1"),
            ("scalar(x)", "scalar(x)"),
            ("x[5m]", "x[5m]"),
            ("sum(", "sum("),
            ("", ""),
        ] {
            let got = latest_in_range(q);
            assert_eq!(got, want, "{q}");
            if got != q {
                // What Grafana sends once it has filled in the range is still confined, in every
                // selector.
                let sent = got
                    .replace("$__range", "300s")
                    .replace("$__interval", "15s");
                let confined = confine(&sent, "ada").unwrap_or_else(|e| panic!("{sent} {e}"));
                assert_eq!(
                    confined.matches(r#"quark_owner="ada""#).count(),
                    confined.matches('{').count(),
                    "{confined}"
                );
            }
        }
    }

    #[test]
    fn fail_closed() {
        for q in [
            "",
            "{",
            "x{a=\"b\" or c=\"d\"}",
            "info(x)",
            "up;other",
            "x{a=\"",
            "{foo=~\"[\"}",
            &"(".repeat(5000),
            &"x+".repeat(10000),
        ] {
            assert!(confine(q, "ada").is_err(), "{q}");
        }
        assert!(confine("up", "\"} or x").is_err());
    }

    #[test]
    fn routes() {
        let v = Viewer {
            username: "ada",
            role: Role::Viewer,
        };
        let admin = Viewer {
            role: Role::Admin,
            ..v
        };
        for route in ["series", "labels", "label/__name__/values"] {
            let path = format!("/api/v1/{route}");
            for n in 0..=2 {
                let Upstream::Request { params, .. } =
                    upstream(v, &path, vec![("match[]".into(), "x".into()); n]).unwrap()
                else {
                    panic!()
                };
                assert_eq!(params.len(), n.max(1));
                assert!(
                    params
                        .iter()
                        .all(|(_, q)| q.contains("quark_owner=\"ada\""))
                );
            }
        }
        for route in ["query", "query_range", "query_exemplars"] {
            let path = format!("/api/v1/{route}");
            let p = vec![("query".into(), "x".into())];
            assert!(upstream(v, &path, [p.clone(), p.clone()].concat()).is_err());
            assert_eq!(
                upstream(admin, &path, p.clone()).unwrap(),
                Upstream::Request { path, params: p }
            );
        }
        for path in [
            "/api/v1/targets",
            "/api/v1/label/../values",
            "/api/v1/query?query=x",
            "/-/quit",
        ] {
            assert!(upstream(admin, path, vec![]).is_err());
        }
        assert_eq!(
            upstream(v, "/api/v1/metadata", vec![]).unwrap(),
            Upstream::EmptyMetadata
        );
        assert!(
            upstream(
                v,
                "/api/v1/series",
                vec![("match[]".into(), "x or y".into())]
            )
            .is_err()
        );
    }
}
