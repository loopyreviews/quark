//! Tables and detail views of the API's types, for people at a terminal.
//!
//! Every function takes the value the API returned and gives text. Ids are always printed in
//! full: a person copies them into the next command.

use chrono::Utc;
use quark_model::*;
use serde_json::Value;

use crate::error::Result;
use crate::output::{
    Details, Style, Table, ago, bytes, cu, cu_rate, paint, parse, relative, short_duration,
    time_and_ago, window,
};

fn reason(state: &str, reason: Option<&str>) -> String {
    match reason {
        Some(r) if r != state => r.to_string(),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------

pub fn jobs(color: bool, v: &Value) -> Result<String> {
    let page: Page<Job> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "ID", "NAME", "STATE", "REASON", "PRIORITY", "WORKERS", "RATE", "USED", "AGE",
        ],
    );
    for j in &page.items {
        t.row(vec![
            j.id.clone(),
            j.spec.name.clone(),
            t.state(j.state.as_str()),
            reason(j.state.as_str(), j.reason.as_deref()),
            j.spec.priority.as_str().into(),
            j.spec.workers.to_string(),
            cu_rate(j.cu.rate),
            cu(j.cu.used),
            ago(Some(j.submitted_at)),
        ]);
    }
    Ok(finish(t, "No jobs.", page.next_cursor.as_deref(), color))
}

/// A list table, or a sentence when it is empty, with a note when items were left behind.
fn finish(t: Table, empty: &str, next: Option<&str>, color: bool) -> String {
    let mut s = if t.is_empty() {
        format!("{empty}\n")
    } else {
        t.render()
    };
    if let Some(c) = next {
        s.push_str(&paint(
            color,
            Style::Dim,
            &format!(
                "More items exist: pass --limit 0 for all, or --cursor {c} for the next page.\n"
            ),
        ));
    }
    s
}

pub fn job(color: bool, v: &Value) -> Result<String> {
    let j: Job = parse(v)?;
    let mut d = Details::new(color);
    d.add("id", &j.id);
    d.add("name", &j.spec.name);
    d.add("owner", &j.owner);
    let state = match j.state {
        s if s.is_terminal() || s.is_active() => paint(
            color,
            crate::output::state_style(s.as_str()).unwrap_or(Style::Bold),
            s.as_str(),
        ),
        s => paint(color, Style::Yellow, s.as_str()),
    };
    d.add(
        "state",
        format!("{state}{}", if j.held { " (held)" } else { "" }),
    );
    d.opt("reason", j.reason.clone());
    d.opt("message", j.message.clone());
    if let Some(q) = &j.queue {
        let mut s = format!("position {}", q.position);
        if let Some(at) = q.estimated_start {
            s.push_str(&format!(", expected to start {}", relative(at, Utc::now())));
        }
        if !q.waiting_on.is_empty() {
            s.push_str(&format!(", waiting on {}", q.waiting_on.join(", ")));
        }
        d.add("queue", s);
    }
    d.add(
        "image",
        j.image.clone().or(j.spec.image.clone()).unwrap_or_default(),
    );
    if !j.spec.command.is_empty() {
        d.add("command", j.spec.command.join(" "));
    }
    if !j.spec.args.is_empty() {
        d.add("args", j.spec.args.join(" "));
    }
    d.add(
        "resources",
        format!(
            "{} per worker × {} worker{}",
            j.spec.resources,
            j.spec.workers,
            if j.spec.workers == 1 { "" } else { "s" }
        ),
    );
    d.add("priority", j.spec.priority.as_str());
    d.add("max runtime", j.max_runtime.to_string());
    d.add(
        "compute",
        format!(
            "{} · {} used · {} reserved",
            cu_rate(j.cu.rate),
            cu(j.cu.used),
            cu(j.cu.reserved)
        ),
    );
    d.add("attempt", j.attempt.to_string());
    d.opt("exit code", j.exit_code.map(|c| c.to_string()));
    if !j.spec.after.is_empty() {
        d.add("after", j.spec.after.join(", "));
    }
    if !j.nodes.is_empty() {
        d.add("nodes", j.nodes.join(", "));
    }
    d.opt("pipeline", j.spec.pipeline.clone());
    d.add("submitted", time_and_ago(j.submitted_at));
    d.opt("started", j.started_at.map(time_and_ago));
    d.opt("finished", j.finished_at.map(time_and_ago));
    if let (Some(s), Some(f)) = (j.started_at, j.finished_at) {
        d.add(
            "ran for",
            short_duration((f - s).num_seconds().max(0) as u64),
        );
    }
    d.opt("url", j.url.clone());
    Ok(d.render())
}

pub fn events(color: bool, v: &Value) -> Result<String> {
    let evs: Vec<WorkloadEvent> = parse(v)?;
    let mut t = Table::new(color, &["TIME", "EVENT", "MESSAGE"]);
    for e in &evs {
        t.row(vec![
            e.at.format("%Y-%m-%d %H:%M:%S").to_string(),
            e.kind.clone(),
            e.message.clone(),
        ]);
    }
    Ok(finish(t, "No events yet.", None, color))
}

pub fn estimate(color: bool, v: &Value) -> Result<String> {
    let e: Estimate = parse(v)?;
    let mut d = Details::new(color);
    d.add("rate", cu_rate(e.rate));
    d.add(
        "most it can cost",
        format!("{} ({} at most)", cu(e.max_cost), e.max_runtime),
    );
    let fits = if !e.schedulable {
        paint(color, Style::Red, "no node can ever run it as specified")
    } else if e.fits_now {
        paint(color, Style::Green, "yes, it could start now")
    } else {
        paint(color, Style::Yellow, "not right now")
    };
    d.add("fits", fits);
    d.add(
        "start",
        match e.estimated_start {
            Some(at) => format!("{} ({} ahead)", relative(at, Utc::now()), e.queue_ahead),
            None if e.fits_now => "now".to_string(),
            None => format!("unknown ({} ahead)", e.queue_ahead),
        },
    );
    d.add("week after", window(&e.week));
    d.add("month after", window(&e.month));
    d.add(
        "within limits",
        if e.within_limits {
            paint(color, Style::Green, "yes")
        } else {
            paint(color, Style::Red, "no")
        },
    );
    let mut s = d.render();
    s.push_str(&list_section(
        color,
        "Violations",
        e.violations.iter().map(violation_line),
        Style::Red,
    ));
    s.push_str(&list_section(
        color,
        "Warnings",
        e.warnings.iter().cloned(),
        Style::Yellow,
    ));
    s.push_str(&list_section(
        color,
        "Suggestions",
        e.suggestions.iter().cloned(),
        Style::Cyan,
    ));
    Ok(s)
}

fn violation_line(v: &Violation) -> String {
    if v.field.is_empty() {
        v.message.clone()
    } else {
        format!("{}: {}", v.field, v.message)
    }
}

fn list_section(
    color: bool,
    title: &str,
    items: impl Iterator<Item = String>,
    style: Style,
) -> String {
    let items: Vec<String> = items.collect();
    if items.is_empty() {
        return String::new();
    }
    let mut s = format!("\n{}\n", paint(color, style, title));
    for i in items {
        s.push_str(&format!("  - {i}\n"));
    }
    s
}

/// `estimate --compare`: one row per shape.
pub fn comparison(color: bool, v: &Value) -> Result<String> {
    let rows: Vec<Value> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "SHAPE",
            "RATE",
            "MOST",
            "START",
            "FITS NOW",
            "IN LIMITS",
            "VIOLATIONS",
        ],
    );
    for r in &rows {
        let shape = r["shape"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| {
                        if k == "max_runtime"
                            && let Some(seconds) = v.as_u64()
                        {
                            return format!("{k}={}", DurationSecs(seconds));
                        }
                        format!(
                            "{k}={}",
                            v.as_str().map(str::to_string).unwrap_or(v.to_string())
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        match serde_json::from_value::<Estimate>(r["estimate"].clone()) {
            Ok(e) => t.row(vec![
                shape,
                cu_rate(e.rate),
                cu(e.max_cost),
                match e.estimated_start {
                    Some(at) => relative(at, Utc::now()),
                    None if e.fits_now => "now".into(),
                    None if !e.schedulable => "never".into(),
                    None => "unknown".into(),
                },
                yes_no(color, e.fits_now),
                yes_no(color, e.within_limits),
                e.violations
                    .iter()
                    .map(|v| v.code.clone())
                    .collect::<Vec<_>>()
                    .join(","),
            ]),
            Err(_) => t.row(vec![
                shape,
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                r["error"]["message"]
                    .as_str()
                    .unwrap_or("failed")
                    .to_string(),
            ]),
        }
    }
    Ok(t.render())
}

fn yes_no(color: bool, b: bool) -> String {
    if b {
        paint(color, Style::Green, "yes")
    } else {
        paint(color, Style::Red, "no")
    }
}

pub fn queue(color: bool, v: &Value) -> Result<String> {
    let q: Queue = parse(v)?;
    let mut s = String::new();
    let mut t = Table::new(
        color,
        &[
            "ID", "NAME", "OWNER", "PRIORITY", "RATE", "STARTED", "NODES",
        ],
    );
    for j in &q.running {
        t.row(vec![
            j.id.clone(),
            j.spec.name.clone(),
            j.owner.clone(),
            j.spec.priority.as_str().into(),
            cu_rate(j.cu.rate),
            ago(j.started_at.or(j.admitted_at)),
            j.nodes.join(","),
        ]);
    }
    s.push_str(&paint(
        color,
        Style::Bold,
        &format!("Running ({})\n", q.running.len()),
    ));
    s.push_str(&if t.is_empty() {
        "Nothing is running.\n".to_string()
    } else {
        t.render()
    });
    let mut t = Table::new(
        color,
        &[
            "POS",
            "ID",
            "NAME",
            "OWNER",
            "PRIORITY",
            "REASON",
            "EXPECTED START",
            "WAITING",
        ],
    );
    for e in &q.waiting {
        let j = &e.job;
        t.row(vec![
            e.position.to_string(),
            j.id.clone(),
            j.spec.name.clone(),
            j.owner.clone(),
            j.spec.priority.as_str().into(),
            j.reason.clone().unwrap_or_default(),
            j.queue
                .as_ref()
                .and_then(|q| q.estimated_start)
                .map(|at| relative(at, Utc::now()))
                .unwrap_or_default(),
            ago(Some(j.submitted_at)).replace(" ago", ""),
        ]);
    }
    s.push_str(&paint(
        color,
        Style::Bold,
        &format!("\nWaiting ({})\n", q.waiting.len()),
    ));
    s.push_str(&if t.is_empty() {
        "Nothing is waiting.\n".to_string()
    } else {
        t.render()
    });
    Ok(s)
}

// ---------------------------------------------------------------------------------------------
// Services
// ---------------------------------------------------------------------------------------------

pub fn services(color: bool, v: &Value) -> Result<String> {
    let page: Page<Service> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "ID", "NAME", "STATE", "READY", "ACCESS", "RATE", "EXPIRES", "URL",
        ],
    );
    for s in &page.items {
        t.row(vec![
            s.id.clone(),
            s.spec.name.clone(),
            t.state(s.state.as_str()),
            format!("{}/{}", s.ready_replicas, s.spec.replicas),
            access(&s.spec.expose),
            cu_rate(s.cu.rate),
            if s.spec.persistent {
                "never".into()
            } else {
                s.expires_at
                    .map(|e| relative(e, Utc::now()))
                    .unwrap_or_default()
            },
            s.urls.first().map(|u| u.url.clone()).unwrap_or_default(),
        ]);
    }
    Ok(finish(
        t,
        "No services.",
        page.next_cursor.as_deref(),
        color,
    ))
}

fn access(e: &Expose) -> String {
    let mode = match &e.access {
        Access::Quark { users } if users.is_empty() => "quark".to_string(),
        Access::Quark { users } => format!("quark+{}", users.len()),
        Access::Password { .. } => "password".into(),
        Access::Open => "open".into(),
    };
    if e.public {
        format!("public, {mode}")
    } else {
        mode
    }
}

pub fn service(color: bool, v: &Value) -> Result<String> {
    let s: Service = parse(v)?;
    let mut d = Details::new(color);
    d.add("id", &s.id);
    d.add("name", &s.spec.name);
    d.add("owner", &s.owner);
    d.add(
        "state",
        paint(
            color,
            crate::output::state_style(s.state.as_str()).unwrap_or(Style::Bold),
            s.state.as_str(),
        ),
    );
    d.opt("reason", s.reason.clone());
    d.opt("message", s.message.clone());
    d.add(
        "replicas",
        format!("{}/{} ready", s.ready_replicas, s.spec.replicas),
    );
    d.add("image", &s.image);
    d.add("port", s.spec.port.to_string());
    d.add("resources", format!("{} per replica", s.spec.resources));
    d.add("access", access(&s.spec.expose));
    for u in &s.urls {
        d.add(
            if u.public {
                "public url"
            } else {
                "private url"
            },
            &u.url,
        );
    }
    d.add("internal", &s.internal_address);
    d.add(
        "lifetime",
        if s.spec.persistent {
            "persistent".to_string()
        } else {
            s.expires_at
                .map(|e| format!("expires {}", relative(e, Utc::now())))
                .unwrap_or_else(|| "temporary".into())
        },
    );
    d.add(
        "compute",
        format!("{} · {} used", cu_rate(s.cu.rate), cu(s.cu.used)),
    );
    if !s.nodes.is_empty() {
        d.add("nodes", s.nodes.join(", "));
    }
    d.opt("pipeline", s.spec.pipeline.clone());
    d.add("created", time_and_ago(s.created_at));
    d.opt("dashboard", s.url.clone());
    Ok(d.render())
}

pub fn urls(v: &Value, public: bool, private: bool) -> Result<Vec<String>> {
    let s: Service = parse(v)?;
    Ok(s.urls
        .into_iter()
        .filter(|u| (!public || u.public) && (!private || !u.public))
        .map(|u| u.url)
        .collect())
}

// ---------------------------------------------------------------------------------------------
// Manifests and pipelines
// ---------------------------------------------------------------------------------------------

pub fn plan(color: bool, v: &Value) -> Result<String> {
    let p: Plan = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "KIND",
            "NAME",
            "RATE",
            "MOST",
            "FITS NOW",
            "START",
            "VIOLATIONS",
        ],
    );
    for (kind, items) in [("job", &p.jobs), ("service", &p.services)] {
        for i in items {
            let e = &i.estimate;
            t.row(vec![
                kind.into(),
                i.name.clone(),
                cu_rate(e.rate),
                if kind == "job" {
                    cu(e.max_cost)
                } else {
                    String::new()
                },
                yes_no(color, e.fits_now),
                e.estimated_start
                    .map(|at| relative(at, Utc::now()))
                    .unwrap_or_else(|| {
                        if e.fits_now {
                            "now".into()
                        } else {
                            String::new()
                        }
                    }),
                e.violations.len().to_string(),
            ]);
        }
    }
    let mut s = t.render();
    // What the manifest would make besides jobs, and where each service and page would answer.
    let address = |urls: &Option<Vec<quark_model::ServiceUrl>>| match urls.as_deref() {
        None => String::new(),
        Some([]) => "none".to_string(),
        Some(urls) => urls
            .iter()
            .map(|u| {
                if u.public {
                    format!("{} (public)", u.url)
                } else {
                    u.url.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", "),
    };
    let mut pages = Table::new(color, &["KIND", "NAME", "ACTION", "ADDRESS"]);
    let mut any = false;
    for item in p.services.iter().filter(|i| i.urls.is_some()) {
        any = true;
        pages.row(vec![
            "service".into(),
            item.name.clone(),
            String::new(),
            address(&item.urls),
        ]);
    }
    for (kind, items) in [("dashboard", &p.dashboards), ("control", &p.controls)] {
        for item in items {
            any = true;
            pages.row(vec![
                kind.into(),
                item.name.clone(),
                match item.action {
                    quark_model::PlanAction::Create => "create".into(),
                    quark_model::PlanAction::Replace => "replace".into(),
                },
                address(&item.urls),
            ]);
        }
    }
    if any {
        s.push('\n');
        s.push_str(&pages.render());
    }
    s.push_str(&format!(
        "\nJobs can cost at most {}; services hold {} while they run.\n",
        cu(p.max_cost),
        cu_rate(p.service_rate)
    ));
    s.push_str(&if p.ok {
        paint(color, Style::Green, "Nothing stops this manifest.\n")
    } else {
        paint(color, Style::Red, "This manifest would be refused.\n")
    });
    s.push_str(&list_section(
        color,
        "Missing secrets",
        p.missing_secrets.iter().cloned(),
        Style::Red,
    ));
    s.push_str(&list_section(
        color,
        "Violations",
        p.violations.iter().map(violation_line),
        Style::Red,
    ));
    s.push_str(&list_section(
        color,
        "Warnings",
        p.warnings.iter().cloned(),
        Style::Yellow,
    ));
    Ok(s)
}

pub fn applied(color: bool, v: &Value) -> Result<String> {
    let a: Applied = parse(v)?;
    let mut t = Table::new(color, &["KIND", "ID", "NAME", "STATE"]);
    for j in &a.jobs {
        t.row(vec![
            "job".into(),
            j.id.clone(),
            j.spec.name.clone(),
            t.state(j.state.as_str()),
        ]);
    }
    for s in &a.services {
        t.row(vec![
            "service".into(),
            s.id.clone(),
            s.spec.name.clone(),
            t.state(s.state.as_str()),
        ]);
    }
    for d in &a.dashboards {
        t.row(vec![
            "dashboard".into(),
            d.id.clone(),
            d.spec.name.clone(),
            d.url.clone(),
        ]);
    }
    for c in &a.controls {
        t.row(vec![
            "control".into(),
            c.id.clone(),
            c.spec.name.clone(),
            c.urls.first().map(|u| u.url.clone()).unwrap_or_default(),
        ]);
    }
    let mut s = String::new();
    if let Some(p) = &a.pipeline {
        s.push_str(&format!(
            "Applied pipeline {}.\n",
            paint(color, Style::Bold, p)
        ));
    }
    s.push_str(&t.render());
    s.push_str(&format!(
        "\nJobs can cost at most {}.\n",
        cu(a.plan.max_cost)
    ));
    Ok(s)
}

pub fn pipelines(color: bool, v: &Value) -> Result<String> {
    let page: Page<Pipeline> = parse(v)?;
    let mut t = Table::new(
        color,
        &["NAME", "STATE", "JOBS", "SERVICES", "USED", "CREATED"],
    );
    for p in &page.items {
        t.row(vec![
            p.name.clone(),
            t.state(&p.state),
            p.jobs.len().to_string(),
            p.services.len().to_string(),
            cu(p.cu.used),
            ago(Some(p.created_at)),
        ]);
    }
    Ok(finish(
        t,
        "No pipelines.",
        page.next_cursor.as_deref(),
        color,
    ))
}

pub fn pipeline(color: bool, v: &Value) -> Result<String> {
    let p: Pipeline = parse(v)?;
    let mut d = Details::new(color);
    d.add("name", &p.name);
    d.add("owner", &p.owner);
    d.add(
        "state",
        paint(
            color,
            crate::output::state_style(&p.state).unwrap_or(Style::Bold),
            &p.state,
        ),
    );
    d.add(
        "compute",
        format!(
            "{} · {} used · {} reserved",
            cu_rate(p.cu.rate),
            cu(p.cu.used),
            cu(p.cu.reserved)
        ),
    );
    d.add("created", time_and_ago(p.created_at));
    let mut s = d.render();
    let mut t = Table::new(color, &["KIND", "ID", "NAME", "STATE", "REASON"]);
    for j in &p.jobs {
        t.row(vec![
            "job".into(),
            j.id.clone(),
            j.spec.name.clone(),
            t.state(j.state.as_str()),
            reason(j.state.as_str(), j.reason.as_deref()),
        ]);
    }
    for sv in &p.services {
        t.row(vec![
            "service".into(),
            sv.id.clone(),
            sv.spec.name.clone(),
            t.state(sv.state.as_str()),
            String::new(),
        ]);
    }
    for db in &p.dashboards {
        t.row(vec![
            "dashboard".into(),
            db.id.clone(),
            db.spec.name.clone(),
            String::new(),
            String::new(),
        ]);
    }
    for c in &p.controls {
        t.row(vec![
            "control".into(),
            c.id.clone(),
            c.spec.name.clone(),
            String::new(),
            String::new(),
        ]);
    }
    s.push('\n');
    s.push_str(&t.render());
    Ok(s)
}

// ---------------------------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------------------------

pub fn repositories(color: bool, v: &Value) -> Result<String> {
    let page: Page<Repository> = parse(v)?;
    let mut t = Table::new(color, &["REPOSITORY", "TAGS", "SIZE", "PUSHED", "PULLED"]);
    for r in &page.items {
        t.row(vec![
            r.name.clone(),
            r.tags.to_string(),
            bytes(r.size_bytes),
            ago(r.pushed_at),
            ago(r.pulled_at),
        ]);
    }
    Ok(finish(
        t,
        "No images yet. Push one with quark image push.",
        page.next_cursor.as_deref(),
        color,
    ))
}

pub fn repository(color: bool, v: &Value) -> Result<String> {
    let r: Repository = parse(v)?;
    let mut d = Details::new(color);
    d.add("repository", &r.name);
    d.add("owner", &r.owner);
    d.add("tags", r.tags.to_string());
    d.add("size", bytes(r.size_bytes));
    d.opt("pushed", r.pushed_at.map(time_and_ago));
    d.opt("pulled", r.pulled_at.map(time_and_ago));
    d.add(
        "retention",
        r.retention
            .as_ref()
            .map(retention_text)
            .unwrap_or_else(|| "the platform default".into()),
    );
    Ok(d.render())
}

pub fn retention_text(r: &Retention) -> String {
    let mut parts = Vec::new();
    if let Some(n) = r.keep_last {
        parts.push(format!("keep the newest {n}"));
    }
    if let Some(d) = r.keep_within {
        parts.push(format!("keep what was pushed or pulled within {d}"));
    }
    if !r.keep_tags.is_empty() {
        parts.push(format!("keep tags matching {}", r.keep_tags.join(", ")));
    }
    parts.push(format!("remove untagged images after {}", r.untagged_after));
    parts.join("; ")
}

pub fn tags(color: bool, v: &Value) -> Result<String> {
    let tags: Vec<ImageTag> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "REFERENCE",
            "DIGEST",
            "SIZE",
            "PLATFORMS",
            "PUSHED",
            "IN USE",
        ],
    );
    for tag in &tags {
        t.row(vec![
            tag.reference.clone(),
            tag.digest.clone(),
            bytes(tag.size_bytes),
            tag.platforms.join(","),
            ago(Some(tag.pushed_at)),
            tag.in_use.to_string(),
        ]);
    }
    Ok(finish(t, "No tags.", None, color))
}

pub fn registry_usage(color: bool, v: &Value) -> Result<String> {
    let u: RegistryUsage = parse(v)?;
    let mut d = Details::new(color);
    d.add("repositories", u.repositories.to_string());
    d.add("tags", u.tags.to_string());
    d.add("stored", bytes(u.stored_bytes));
    d.opt("free", u.free_bytes.map(bytes));
    if let Some(gc) = &u.last_gc {
        d.add(
            "last gc",
            format!(
                "{}, freed {}{}",
                relative(gc.finished_at, Utc::now()),
                bytes(gc.bytes_freed),
                gc.error
                    .as_deref()
                    .map(|e| format!(" (error: {e})"))
                    .unwrap_or_default()
            ),
        );
    }
    Ok(d.render())
}

pub fn gc_report(color: bool, v: &Value) -> Result<String> {
    let g: GcReport = parse(v)?;
    let mut d = Details::new(color);
    d.add(
        "took",
        short_duration((g.finished_at - g.started_at).num_seconds().max(0) as u64),
    );
    d.add("tags removed", g.tags_removed.to_string());
    d.add("manifests removed", g.manifests_removed.to_string());
    d.add("blobs removed", g.blobs_removed.to_string());
    d.add("freed", bytes(g.bytes_freed));
    d.opt("error", g.error.clone());
    Ok(d.render())
}

// ---------------------------------------------------------------------------------------------
// Secrets, volumes, dashboards, metrics, controls, integrations
// ---------------------------------------------------------------------------------------------

pub fn secrets(color: bool, v: &Value) -> Result<String> {
    let list: Vec<Secret> = parse(v)?;
    let mut t = Table::new(color, &["NAME", "UPDATED", "USED BY"]);
    for s in &list {
        t.row(vec![
            s.name.clone(),
            ago(Some(s.updated_at)),
            s.used_by.join(","),
        ]);
    }
    Ok(finish(t, "No secrets.", None, color))
}

pub fn secret(color: bool, v: &Value) -> Result<String> {
    let s: Secret = parse(v)?;
    Ok(format!(
        "Secret {} saved {}.\n",
        paint(color, Style::Bold, &s.name),
        relative(s.updated_at, Utc::now())
    ))
}

pub fn volumes(color: bool, v: &Value) -> Result<String> {
    let list: Vec<quark_model::Volume> = parse(v)?;
    let mut t = Table::new(color, &["NAME", "SIZE", "NODE", "USED BY", "CREATED"]);
    for vol in &list {
        t.row(vec![
            vol.name.clone(),
            vol.size.to_string(),
            vol.node.clone().unwrap_or_default(),
            vol.used_by.join(","),
            ago(Some(vol.created_at)),
        ]);
    }
    Ok(finish(
        t,
        "No volumes. A volume is created the first time a spec mounts it.",
        None,
        color,
    ))
}

pub fn dashboards(color: bool, v: &Value) -> Result<String> {
    let list: Vec<Dashboard> = parse(v)?;
    let mut t = Table::new(color, &["ID", "NAME", "TITLE", "CHARTS", "OWNER", "URL"]);
    for d in &list {
        t.row(vec![
            d.id.clone(),
            d.spec.name.clone(),
            d.spec.title.clone().unwrap_or_default(),
            d.spec.charts.len().to_string(),
            d.owner.clone(),
            d.url.clone(),
        ]);
    }
    Ok(finish(t, "No dashboards.", None, color))
}

pub fn dashboard(color: bool, v: &Value) -> Result<String> {
    let db: Dashboard = parse(v)?;
    let mut d = Details::new(color);
    d.add("id", &db.id);
    d.add("name", &db.spec.name);
    d.opt("title", db.spec.title.clone());
    d.add("owner", &db.owner);
    d.opt("job", db.spec.target.job.clone());
    d.opt("service", db.spec.target.service.clone());
    d.opt("pipeline", db.spec.target.pipeline.clone());
    d.add("url", &db.url);
    d.add("embed", &db.embed_path);
    let mut s = d.render();
    let mut t = Table::new(color, &["CHART", "KIND", "QUERY"]);
    for c in &db.spec.charts {
        t.row(vec![
            c.title.clone(),
            format!("{:?}", c.kind).to_lowercase(),
            c.query.clone(),
        ]);
    }
    s.push('\n');
    s.push_str(&t.render());
    Ok(s)
}

pub fn metric_result(color: bool, v: &Value) -> Result<String> {
    let r: MetricResult = parse(v)?;
    if r.series.is_empty() {
        return Ok("No series matched.\n".into());
    }
    let range = r.series.iter().any(|s| s.points.len() > 1);
    let mut t = if range {
        Table::new(color, &["SERIES", "POINTS", "FIRST", "LAST", "MIN", "MAX"])
    } else {
        Table::new(color, &["SERIES", "VALUE", "TIME"])
    };
    for s in &r.series {
        let labels = s
            .labels
            .iter()
            .map(|(k, v)| format!("{k}=\"{v}\""))
            .collect::<Vec<_>>()
            .join(",");
        let name = format!("{{{labels}}}");
        if range {
            let vals: Vec<f64> = s.points.iter().map(|p| p.1).collect();
            let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
            let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            t.row(vec![
                name,
                s.points.len().to_string(),
                vals.first().map(|v| num(*v)).unwrap_or_default(),
                vals.last().map(|v| num(*v)).unwrap_or_default(),
                num(min),
                num(max),
            ]);
        } else {
            let (ts, val) = s.points.first().copied().unwrap_or((0.0, f64::NAN));
            let at = chrono::DateTime::from_timestamp(ts as i64, 0)
                .map(|t| t.format("%H:%M:%S").to_string())
                .unwrap_or_default();
            t.row(vec![name, num(val), at]);
        }
    }
    Ok(t.render())
}

fn num(v: f64) -> String {
    if v.is_finite() && v == v.trunc() && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v:.4}")
    }
}

pub fn controls(color: bool, v: &Value) -> Result<String> {
    let list: Vec<Control> = parse(v)?;
    let mut t = Table::new(
        color,
        &["ID", "NAME", "TARGETS", "ACCESS", "EXPIRES", "URL"],
    );
    for c in &list {
        t.row(vec![
            c.id.clone(),
            c.spec.name.clone(),
            (c.spec.jobs.len() + c.spec.services.len()).to_string(),
            access(&c.spec.expose),
            c.expires_at
                .map(|e| relative(e, Utc::now()))
                .unwrap_or_else(|| "never".into()),
            c.urls.first().map(|u| u.url.clone()).unwrap_or_default(),
        ]);
    }
    Ok(finish(t, "No controls.", None, color))
}

pub fn control(color: bool, v: &Value) -> Result<String> {
    let c: Control = parse(v)?;
    let mut d = Details::new(color);
    d.add("id", &c.id);
    d.add("name", &c.spec.name);
    d.opt("title", c.spec.title.clone());
    d.add("jobs", c.spec.jobs.join(", "));
    d.add("services", c.spec.services.join(", "));
    d.add(
        "actions",
        if c.spec.actions.is_empty() {
            "all that apply".to_string()
        } else {
            c.spec
                .actions
                .iter()
                .map(|a| format!("{a:?}").to_lowercase())
                .collect::<Vec<_>>()
                .join(", ")
        },
    );
    d.add("access", access(&c.spec.expose));
    for u in &c.urls {
        d.add(
            if u.public {
                "public url"
            } else {
                "private url"
            },
            &u.url,
        );
    }
    d.opt("expires", c.expires_at.map(time_and_ago));
    d.add("created", time_and_ago(c.created_at));
    Ok(d.render())
}

pub fn integrations(color: bool, v: &Value) -> Result<String> {
    let list: Vec<Integration> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "ID",
            "NAME",
            "SCOPE",
            "DOMAIN",
            "STATUS",
            "HOSTNAMES",
            "MESSAGE",
        ],
    );
    for i in &list {
        let status = format!("{:?}", i.status).to_lowercase();
        t.row(vec![
            i.id.clone(),
            i.name.clone(),
            format!("{:?}", i.scope).to_lowercase(),
            i.domain.clone(),
            t.state(&status),
            i.hostnames.to_string(),
            i.message.clone().unwrap_or_default(),
        ]);
    }
    Ok(finish(t, "No integrations.", None, color))
}

pub fn integration(color: bool, v: &Value) -> Result<String> {
    let i: Integration = parse(v)?;
    let mut d = Details::new(color);
    d.add("id", &i.id);
    d.add("name", &i.name);
    d.add("kind", &i.kind);
    d.add("scope", format!("{:?}", i.scope).to_lowercase());
    d.opt("owner", i.owner.clone());
    d.opt("account", i.account_id.clone());
    d.opt("zone", i.zone.clone());
    d.add("domain", &i.domain);
    d.opt("tunnel", i.tunnel_id.clone());
    d.add(
        "connector",
        if i.connector {
            "run by Quark"
        } else {
            "not run by Quark"
        },
    );
    let status = format!("{:?}", i.status).to_lowercase();
    d.add(
        "status",
        paint(
            color,
            crate::output::state_style(&status).unwrap_or(Style::Bold),
            &status,
        ),
    );
    d.opt("message", i.message.clone());
    d.add("hostnames", i.hostnames.to_string());
    d.add("created", time_and_ago(i.created_at));
    Ok(d.render())
}

// ---------------------------------------------------------------------------------------------
// Nodes, capacity, usage
// ---------------------------------------------------------------------------------------------

pub fn nodes(color: bool, v: &Value) -> Result<String> {
    let list: Vec<Node> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "NAME",
            "READY",
            "SCHEDULABLE",
            "POOL",
            "ARCH",
            "FREE",
            "ALLOCATED",
            "RATE",
            "WORKLOADS",
        ],
    );
    for n in &list {
        t.row(vec![
            n.name.clone(),
            yes_no(color, n.ready),
            yes_no(color, n.schedulable),
            n.pool.clone(),
            n.info.arch.clone(),
            n.free.to_string(),
            n.allocated.to_string(),
            format!("{}/{}", n.rate, cu_rate(n.capacity_rate)),
            n.workloads.to_string(),
        ]);
    }
    Ok(finish(t, "No nodes.", None, color))
}

pub fn node(color: bool, v: &Value) -> Result<String> {
    let n: Node = parse(v)?;
    let mut d = Details::new(color);
    d.add("name", &n.name);
    d.add("ready", if n.ready { "yes" } else { "no" });
    d.add(
        "schedulable",
        if n.schedulable { "yes" } else { "no (drained)" },
    );
    d.add("pool", &n.pool);
    d.add(
        "runtimes",
        n.runtimes
            .iter()
            .map(|r| format!("{r:?}").to_lowercase())
            .collect::<Vec<_>>()
            .join(", "),
    );
    d.add("capacity", n.capacity.to_string());
    d.add("allocatable", n.allocatable.to_string());
    d.add("reserve", n.reserve.to_string());
    d.add("other", n.other.to_string());
    d.add("allocated", n.allocated.to_string());
    d.add("free", n.free.to_string());
    d.add(
        "rate",
        format!("{} of {}", cu_rate(n.rate), cu_rate(n.capacity_rate)),
    );
    if let Some(u) = n.usage {
        d.add("live use", format!("{} cpu, {}", u.cpu, u.memory));
    }
    d.add("workloads", n.workloads.to_string());
    d.add("os/arch", format!("{}/{}", n.info.os, n.info.arch));
    d.add("kubelet", &n.info.kubelet);
    d.add("last seen", time_and_ago(n.last_seen_at));
    Ok(d.render())
}

pub fn capacity(color: bool, v: &Value) -> Result<String> {
    let c: Capacity = parse(v)?;
    let mut d = Details::new(color);
    d.add("nodes", format!("{} ready of {}", c.nodes_ready, c.nodes));
    d.add("schedulable", c.schedulable.to_string());
    d.add("allocated", c.allocated.to_string());
    d.add("free", c.free.to_string());
    d.add("largest free", c.largest_free.to_string());
    d.add(
        "rate",
        format!("{} of {}", cu_rate(c.rate), cu_rate(c.capacity_rate)),
    );
    d.add(
        "jobs",
        format!("{} running, {} queued", c.running_jobs, c.queued_jobs),
    );
    d.add("services", c.services.to_string());
    d.add(
        "used",
        format!(
            "{} this week, {} this month",
            cu(c.week_used),
            cu(c.month_used)
        ),
    );
    Ok(d.render())
}

pub fn usage(color: bool, v: &Value) -> Result<String> {
    let u: UsageSummary = parse(v)?;
    let mut d = Details::new(color);
    d.add("rate now", cu_rate(u.rate));
    d.add("this week", window(&u.week));
    d.add("this month", window(&u.month));
    d.add("week resets", relative(u.week.end, Utc::now()));
    d.add("month resets", relative(u.month.end, Utc::now()));
    Ok(d.render())
}

pub fn user_usages(color: bool, v: &Value) -> Result<String> {
    let list: Vec<UserUsage> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "USER",
            "RATE",
            "WEEK",
            "WEEK LIMIT",
            "MONTH",
            "MONTH LIMIT",
            "RUNNING",
            "QUEUED",
            "SERVICES",
        ],
    );
    for u in &list {
        let lim = |l: Option<Cu>| l.map(|l| l.to_string()).unwrap_or_else(|| "none".into());
        t.row(vec![
            u.username.clone(),
            cu_rate(u.usage.rate),
            (u.usage.week.used + u.usage.week.reserved).to_string(),
            lim(u.usage.week.limit),
            (u.usage.month.used + u.usage.month.reserved).to_string(),
            lim(u.usage.month.limit),
            u.running_jobs.to_string(),
            u.queued_jobs.to_string(),
            u.services.to_string(),
        ]);
    }
    Ok(finish(t, "No users.", None, color))
}

pub fn node_usages(color: bool, v: &Value) -> Result<String> {
    let list: Vec<NodeUsage> = parse(v)?;
    let mut t = Table::new(color, &["NODE", "RATE", "CAPACITY", "WEEK", "MONTH"]);
    for n in &list {
        t.row(vec![
            n.node.clone(),
            cu_rate(n.rate),
            cu_rate(n.capacity_rate),
            cu(n.week),
            cu(n.month),
        ]);
    }
    Ok(finish(t, "No nodes.", None, color))
}

/// Usage series are generic JSON: the API may group by kinds the model does not list yet.
pub fn usage_series(color: bool, v: &Value) -> Result<String> {
    let series = v["series"].as_array().cloned().unwrap_or_default();
    let mut t = Table::new(color, &["KEY", "TOTAL", "BUCKETS", "PEAK"]);
    for s in &series {
        let values: Vec<f64> = s["values"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        let peak = values.iter().copied().fold(0.0, f64::max);
        t.row(vec![
            s["key"].as_str().unwrap_or("").to_string(),
            format!("{} CU", Cu(s["total"].as_f64().unwrap_or(0.0))),
            values.len().to_string(),
            format!("{} CU", Cu(peak)),
        ]);
    }
    let step = v["step"].as_u64().unwrap_or(0);
    let mut s = format!(
        "From {} to {}, {} per bucket.\n",
        v["from"].as_str().unwrap_or("?"),
        v["to"].as_str().unwrap_or("?"),
        short_duration(step)
    );
    s.push_str(&finish(t, "No usage in this period.", None, color));
    Ok(s)
}

// ---------------------------------------------------------------------------------------------
// Users and accounts
// ---------------------------------------------------------------------------------------------

pub fn users(color: bool, v: &Value) -> Result<String> {
    let page: Page<User> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "USERNAME",
            "NAME",
            "ROLE",
            "STATUS",
            "OVERRIDES",
            "LAST SEEN",
        ],
    );
    for u in &page.items {
        let status = format!("{:?}", u.status).to_lowercase();
        t.row(vec![
            u.username.clone(),
            u.display_name.clone(),
            u.role.as_str().into(),
            t.state(&status),
            override_names(&u.overrides).len().to_string(),
            ago(u.last_seen_at),
        ]);
    }
    Ok(finish(t, "No users.", page.next_cursor.as_deref(), color))
}

pub fn directory(color: bool, v: &Value) -> Result<String> {
    let list: Vec<UserRef> = parse(v)?;
    let mut t = Table::new(color, &["USERNAME", "NAME", "ROLE"]);
    for u in &list {
        t.row(vec![
            u.username.clone(),
            u.display_name.clone(),
            u.role.as_str().into(),
        ]);
    }
    Ok(finish(t, "No users.", None, color))
}

fn override_names(p: &PolicyPatch) -> Vec<String> {
    match serde_json::to_value(p) {
        Ok(Value::Object(m)) => m.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

pub fn user(color: bool, v: &Value) -> Result<String> {
    let u: User = parse(v)?;
    let mut d = Details::new(color);
    d.add("username", &u.username);
    d.add("name", &u.display_name);
    d.opt("email", u.email.clone());
    d.add(
        "picture",
        if u.avatar_url.is_some() {
            "yes"
        } else {
            "none"
        },
    );
    d.add("role", u.role.as_str());
    d.add("status", format!("{:?}", u.status).to_lowercase());
    d.add("id", &u.id);
    d.add("created", time_and_ago(u.created_at));
    d.opt("last seen", u.last_seen_at.map(time_and_ago));
    let mut s = d.render();
    s.push('\n');
    s.push_str(&policy_table(color, &u.policy, &u.overrides));
    Ok(s)
}

/// The effective policy, one field per line, with overridden fields marked.
pub fn policy_table(color: bool, p: &Policy, overrides: &PolicyPatch) -> String {
    let over = override_names(overrides);
    let mut t = Table::new(color, &["FIELD", "VALUE", "SOURCE"]);
    if let Ok(Value::Object(m)) = serde_json::to_value(p) {
        for (k, v) in m {
            let value = match &v {
                Value::Null => "unlimited".to_string(),
                Value::String(s) => s.clone(),
                Value::Array(a) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(","),
                other => other.to_string(),
            };
            let value = if k == "max_runtime" || k == "max_temporary_ttl" {
                v.as_u64()
                    .map(|s| DurationSecs(s).to_string())
                    .unwrap_or(value)
            } else {
                value
            };
            let source = if over.contains(&k) {
                paint(color, Style::Yellow, "override")
            } else {
                "role".to_string()
            };
            t.row(vec![k, value, source]);
        }
    }
    t.render()
}

pub fn me(color: bool, v: &Value) -> Result<String> {
    me_rows(Details::new(color), v)
}

/// [`me`] with the server it is about, and the profile when the sign-in is a profile's: with
/// more than one server, who you are depends on where.
pub fn me_on(color: bool, v: &Value, server: &str, profile: Option<&str>) -> Result<String> {
    let mut d = Details::new(color);
    d.add("server", server);
    d.opt("profile", profile);
    me_rows(d, v)
}

fn me_rows(mut d: Details, v: &Value) -> Result<String> {
    let me: Me = parse(v)?;
    d.add(
        "user",
        format!("{} ({})", me.user.username, me.user.display_name),
    );
    d.add("role", me.user.role.as_str());
    d.add(
        "picture",
        if me.user.avatar_url.is_some() {
            "yes"
        } else {
            "none"
        },
    );
    if let Some(t) = &me.token {
        d.add(
            "token",
            format!(
                "{} ({}…, scopes {}){}",
                t.name,
                t.prefix,
                t.scopes
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
                t.expires_at
                    .map(|e| format!(", expires {}", relative(e, Utc::now())))
                    .unwrap_or_default()
            ),
        );
    }
    d.add("rate now", cu_rate(me.usage.rate));
    d.add("this week", window(&me.usage.week));
    d.add("this month", window(&me.usage.month));
    let p = &me.user.policy;
    d.add(
        "may",
        [
            (p.submit_jobs, "submit jobs"),
            (p.create_services, "create services"),
            (p.persistent_services, "keep services"),
            (p.public_services, "publish services"),
            (p.native_runtime, "run native jobs"),
            (p.push_images, "push images"),
            (p.preempt, "preempt"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, s)| *s)
        .collect::<Vec<_>>()
        .join(", "),
    );
    d.add(
        "limits",
        format!(
            "{} cpu, {}, {} gpu per worker; up to {} workers; priority up to {}; runtime up to {}",
            p.max_cpu,
            p.max_memory,
            p.max_gpu,
            p.max_workers,
            p.max_priority.as_str(),
            p.max_runtime
        ),
    );
    Ok(d.render())
}

pub fn tokens(color: bool, v: &Value) -> Result<String> {
    let page: Page<Token> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "ID",
            "NAME",
            "PREFIX",
            "SCOPES",
            "CREATED",
            "EXPIRES",
            "LAST USED",
        ],
    );
    for tok in &page.items {
        t.row(vec![
            tok.id.clone(),
            tok.name.clone(),
            tok.prefix.clone(),
            tok.scopes
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(","),
            ago(Some(tok.created_at)),
            tok.expires_at
                .map(|e| relative(e, Utc::now()))
                .unwrap_or_else(|| "never".into()),
            ago(tok.last_used_at),
        ]);
    }
    Ok(finish(t, "No tokens.", page.next_cursor.as_deref(), color))
}

pub fn invite(color: bool, v: &Value) -> Result<String> {
    let i: Invite = parse(v)?;
    let mut d = Details::new(color);
    d.add("user", &i.username);
    if i.kind == InviteKind::Reset {
        d.add("for", "a new password");
    }
    d.opt("link", i.url.clone());
    d.add("expires", time_and_ago(i.expires_at));
    if let Some(e) = &i.email {
        d.add("email", delivery(color, e));
    }
    Ok(d.render())
}

/// How an invite's email went, in a few words.
pub fn delivery(color: bool, d: &Delivery) -> String {
    match d {
        Delivery::Sent { to } => format!("{} to {to}", paint(color, Style::Green, "sent")),
        Delivery::Failed { to, error } => format!(
            "{} to {to}: {error} (send the link yourself)",
            paint(color, Style::Red, "failed")
        ),
        Delivery::Off => "not sent: this server does not send email".into(),
        Delivery::NoAddress => "not sent: no email address".into(),
        Delivery::Skipped => "not sent (--no-email)".into(),
    }
}

pub fn created_user(color: bool, v: &Value) -> Result<String> {
    let c: CreatedUser = parse(v)?;
    let mut s = format!(
        "Created {} ({}).\n",
        paint(color, Style::Bold, &c.user.username),
        c.user.role.as_str()
    );
    if let Some(url) = &c.invite_url {
        s.push_str(&format!("Invite link (valid 7 days, shown once): {url}\n"));
    }
    if let Some(e) = &c.invite_email {
        s.push_str(&format!("Email: {}\n", delivery(color, e)));
    }
    Ok(s)
}

pub fn mail_settings(color: bool, v: &Value) -> Result<String> {
    let m: MailSettings = parse(v)?;
    let mut d = Details::new(color);
    d.add(
        "email",
        match m.source {
            MailSource::Off => paint(color, Style::Dim, "off"),
            MailSource::Environment => format!(
                "{} (set by the server's environment; read-only)",
                paint(color, Style::Green, "on")
            ),
            MailSource::Settings => paint(color, Style::Green, "on"),
        },
    );
    d.opt("via", m.via.clone());
    d.opt("from", m.from.clone());
    if let Some(ses) = &m.ses {
        d.add("region", &ses.region);
        d.add("access key id", &ses.access_key_id);
        d.add("port", ses.port.to_string());
    }
    if let Some(smtp) = &m.smtp {
        d.add("host", format!("{}:{}", smtp.host, smtp.port));
        d.add(
            "security",
            match smtp.security {
                SmtpSecurity::Tls => "TLS",
                SmtpSecurity::Starttls => "STARTTLS",
                SmtpSecurity::None => "none",
            },
        );
        if !smtp.username.is_empty() {
            d.add("username", &smtp.username);
        }
    }
    if m.source == MailSource::Settings {
        d.add("secret", if m.has_secret { "saved" } else { "none" });
    }
    if let (Some(by), Some(at)) = (&m.updated_by, m.updated_at) {
        d.add("updated", format!("{} by {by}", time_and_ago(at)));
    }
    Ok(d.render())
}

pub fn mail_test(color: bool, v: &Value) -> Result<String> {
    let t: MailTest = parse(v)?;
    Ok(format!(
        "{} a test email to {} through {}.\n",
        paint(color, Style::Green, "Sent"),
        t.to,
        t.via
    ))
}

pub fn audit(color: bool, v: &Value) -> Result<String> {
    let page: Page<AuditEvent> = parse(v)?;
    let mut t = Table::new(
        color,
        &[
            "TIME", "ACTOR", "AGENT", "ACTION", "TARGET", "OUTCOME", "SUMMARY",
        ],
    );
    for e in &page.items {
        let outcome = format!("{:?}", e.outcome).to_lowercase();
        t.row(vec![
            e.at.format("%Y-%m-%d %H:%M:%S").to_string(),
            e.actor.clone(),
            e.agent.clone().unwrap_or_default(),
            e.action.clone(),
            e.target.clone().unwrap_or_default(),
            t.state(if outcome == "ok" { "ok" } else { &outcome }),
            e.summary.clone(),
        ]);
    }
    Ok(finish(t, "No entries.", page.next_cursor.as_deref(), color))
}

pub fn info(color: bool, v: &Value) -> Result<String> {
    let i: ServerInfo = parse(v)?;
    let mut d = Details::new(color);
    d.add("server", format!("{} {}", i.name, i.version));
    d.add("address", &i.base_url);
    if i.features.registry && !i.registry.push_host.is_empty() {
        d.add(
            "registry",
            format!(
                "{}{}",
                i.registry.push_host,
                if i.registry.insecure {
                    " (plain HTTP)"
                } else {
                    ""
                }
            ),
        );
    }
    d.add(
        "setup required",
        if i.setup_required { "yes" } else { "no" },
    );
    let f = i.features;
    d.add(
        "features",
        [
            (f.registry, "registry"),
            (f.metrics, "metrics"),
            (f.grafana, "grafana"),
            (f.public_services, "public services"),
            (f.native_runtime, "native runtime"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, s)| *s)
        .collect::<Vec<_>>()
        .join(", "),
    );
    Ok(d.render())
}

/// Anything else: as YAML, which reads well for nested documents like settings.
pub fn yaml(_color: bool, v: &Value) -> Result<String> {
    Ok(crate::output::to_yaml(v))
}
