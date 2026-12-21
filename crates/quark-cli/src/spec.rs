//! Builds job and service specs from flags and files.
//!
//! The file (if any) is read as a JSON value; each flag that was given then overwrites its
//! field. Maps (`env`, `labels`) merge key by key, lists replace, and the command after `--`
//! replaces `command`. The result is decoded into the model's spec type, which refuses unknown
//! fields, and validated with the model's own rules before anything is sent.

use quark_model::{JobSpec, ServiceSpec, Violation};
use serde_json::{Map, Value, json};

use crate::cli::{AccessArg, AfterPolicyArg, JobSpecArgs, RuntimeArg, ServiceSpecArgs};
use crate::error::{CliError, Result};
use crate::input::{decode, key_value, read_document, read_env_file};

fn object(v: Value, what: &str) -> Result<Map<String, Value>> {
    match v {
        Value::Object(m) => Ok(m),
        Value::Null => Ok(Map::new()),
        _ => Err(CliError::usage(format!(
            "{what} must be a mapping of fields, like name: train."
        ))),
    }
}

fn base(file: Option<&str>) -> Result<Map<String, Value>> {
    match file {
        Some(f) => object(read_document(f)?, "The spec"),
        None => Ok(Map::new()),
    }
}

fn sub<'a>(m: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let entry = m
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("just made an object")
}

fn set(m: &mut Map<String, Value>, key: &str, v: Option<Value>) {
    if let Some(v) = v {
        m.insert(key.to_string(), v);
    }
}

fn strings(v: &[String]) -> Value {
    Value::Array(v.iter().cloned().map(Value::String).collect())
}

/// Merges `--env`, `--env-file` and `--label`-style pairs into a map field.
fn merge_pairs(m: &mut Map<String, Value>, key: &str, pairs: Vec<(String, String)>) {
    if pairs.is_empty() {
        return;
    }
    let target = sub(m, key);
    for (k, v) in pairs {
        target.insert(k, Value::String(v));
    }
}

fn env_pairs(env: &[String], files: &[std::path::PathBuf]) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    // Files first, so a flag on the same command line wins over a file.
    for f in files {
        out.extend(read_env_file(f)?);
    }
    for e in env {
        out.push(key_value(e, "--env")?);
    }
    Ok(out)
}

/// `NAME` or `NAME:ENV_VAR`.
fn secret_refs(raw: &[String]) -> Result<Value> {
    let mut out = Vec::new();
    for s in raw {
        let (name, env) = match s.split_once(':') {
            Some((n, e)) if !e.is_empty() => (n, Some(e)),
            Some((n, _)) => (n, None),
            None => (s.as_str(), None),
        };
        if name.is_empty() {
            return Err(CliError::usage(format!(
                "--secret takes NAME or NAME:ENV_VAR; \"{s}\" has no name."
            )));
        }
        let mut o = Map::new();
        o.insert("name".into(), json!(name));
        if let Some(e) = env {
            o.insert("env".into(), json!(e));
        }
        out.push(Value::Object(o));
    }
    Ok(Value::Array(out))
}

/// `NAME:/path`, `NAME:/path:10Gi`, `NAME:/path:ro`, `NAME:/path:10Gi:ro`.
pub fn volume_mounts(raw: &[String]) -> Result<Value> {
    let mut out = Vec::new();
    for s in raw {
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() < 2 || parts[0].is_empty() || parts[1].is_empty() {
            return Err(CliError::usage(format!(
                "--volume takes NAME:/path[:SIZE][:ro]; \"{s}\" is not that."
            )));
        }
        let mut o = Map::new();
        o.insert("name".into(), json!(parts[0]));
        o.insert("path".into(), json!(parts[1]));
        for extra in &parts[2..] {
            match *extra {
                "ro" => {
                    o.insert("read_only".into(), json!(true));
                }
                "rw" => {}
                size => {
                    let m: quark_model::Memory =
                        size.parse().map_err(|e: quark_model::QuantityError| {
                            CliError::usage(format!("--volume \"{s}\": {e}."))
                        })?;
                    o.insert("size".into(), json!(m.to_string()));
                }
            }
        }
        out.push(Value::Object(o));
    }
    Ok(Value::Array(out))
}

fn labels(raw: &[String]) -> Result<Vec<(String, String)>> {
    raw.iter().map(|l| key_value(l, "--label")).collect()
}

/// The spec as a JSON value with every flag applied, before decoding.
pub fn job_value(a: &JobSpecArgs) -> Result<Map<String, Value>> {
    let mut m = base(a.file.as_deref())?;
    set(&mut m, "name", a.name.clone().map(Value::String));
    set(&mut m, "image", a.image.clone().map(Value::String));
    if a.cpu.is_some() || a.memory.is_some() || a.gpu.is_some() {
        let r = sub(&mut m, "resources");
        set(r, "cpu", a.cpu.map(|c| json!(c.to_string())));
        set(r, "memory", a.memory.map(|c| json!(c.to_string())));
        set(r, "gpu", a.gpu.map(|g| json!(g)));
    }
    set(&mut m, "workers", a.workers.map(|w| json!(w)));
    set(
        &mut m,
        "max_runtime",
        a.max_runtime.map(|d| json!(d.secs())),
    );
    set(&mut m, "retries", a.retries.map(|r| json!(r)));
    set(&mut m, "priority", a.priority.map(|p| json!(p.as_str())));
    if !a.after.is_empty() {
        m.insert("after".into(), strings(&a.after));
    }
    set(
        &mut m,
        "after_policy",
        a.after_policy.map(|p| {
            json!(match p {
                AfterPolicyArg::Succeeded => "succeeded",
                AfterPolicyArg::Finished => "finished",
            })
        }),
    );
    set(
        &mut m,
        "runtime",
        a.runtime.map(|r| {
            json!(match r {
                RuntimeArg::Container => "container",
                RuntimeArg::Native => "native",
            })
        }),
    );
    set(&mut m, "node", a.node.clone().map(Value::String));
    set(&mut m, "pool", a.pool.clone().map(Value::String));
    set(
        &mut m,
        "working_dir",
        a.working_dir.clone().map(Value::String),
    );
    merge_pairs(&mut m, "env", env_pairs(&a.env, &a.env_file)?);
    if !a.secrets.is_empty() {
        m.insert("secrets".into(), secret_refs(&a.secrets)?);
    }
    if !a.volumes.is_empty() {
        m.insert("volumes".into(), volume_mounts(&a.volumes)?);
    }
    merge_pairs(&mut m, "labels", labels(&a.labels)?);
    if let Some(port) = a.metrics_port {
        let mm = sub(&mut m, "metrics");
        mm.insert("port".into(), json!(port));
        set(mm, "path", a.metrics_path.clone().map(Value::String));
        set(mm, "interval", a.metrics_interval.map(|d| json!(d.secs())));
    }
    if a.preemptible {
        m.insert("preemptible".into(), json!(true));
    }
    set(&mut m, "pipeline", a.pipeline.clone().map(Value::String));
    if !a.args.is_empty() {
        m.insert("args".into(), strings(&a.args));
    }
    if !a.command.is_empty() {
        m.insert("command".into(), strings(&a.command));
    }
    Ok(m)
}

/// Which flag sets a spec field, for hints.
fn flag_for(field: &str) -> Option<&'static str> {
    Some(match field.split(['.', '[']).next()? {
        "name" => "--name",
        "image" => "--image",
        "resources" => match field {
            "resources.cpu" => "--cpu",
            "resources.memory" => "--memory",
            _ => "--gpu",
        },
        "workers" => "--workers",
        "max_runtime" => "--max-runtime",
        "command" => "-- <command>",
        "env" => "--env",
        "secrets" => "--secret",
        "volumes" => "--volume",
        "labels" => "--label",
        "metrics" => "--metrics-port",
        "working_dir" => "--working-dir",
        "after" => "--after",
        "port" => "--port",
        "replicas" => "--replicas",
        "ttl" => "--ttl",
        "health" => "--health-path",
        "expose" => "--access / --hostname",
        "pipeline" => "--pipeline",
        _ => return None,
    })
}

/// A validation error for local spec problems, with a hint naming the flags to fix.
pub fn violations_error(violations: Vec<Violation>) -> CliError {
    let mut flags: Vec<&str> = violations
        .iter()
        .filter_map(|v| flag_for(&v.field))
        .collect();
    flags.dedup();
    let e = CliError::validation(violations);
    if flags.is_empty() {
        e
    } else {
        e.hint(format!(
            "Set them with {} (or in the -f file).",
            flags.join(", ")
        ))
    }
}

fn require(m: &Map<String, Value>, field: &str, flag: &str, what: &str) -> Option<Violation> {
    if m.get(field).is_none_or(|v| v.is_null()) {
        Some(Violation::new(
            field,
            format!("{field}_required"),
            format!("{what} needs {flag}."),
        ))
    } else {
        None
    }
}

/// Decodes and validates a job spec value.
pub fn job_from_value(m: Map<String, Value>) -> Result<JobSpec> {
    let mut missing = Vec::new();
    missing.extend(require(&m, "name", "--name", "A job"));
    if m.get("resources").is_none() {
        missing.push(Violation::new(
            "resources",
            "resources_required",
            "A job needs --cpu and --memory per worker.",
        ));
    }
    if !missing.is_empty() {
        return Err(violations_error(missing));
    }
    let spec: JobSpec = decode(Value::Object(m), "The job spec")?;
    let v = spec.validate();
    if !v.is_empty() {
        return Err(violations_error(v));
    }
    Ok(spec)
}

/// A job spec from flags and an optional file.
pub fn job_spec(a: &JobSpecArgs) -> Result<JobSpec> {
    job_from_value(job_value(a)?)
}

/// The keys `--compare` accepts.
pub const COMPARE_KEYS: &[&str] = &[
    "cpu",
    "memory",
    "gpu",
    "workers",
    "max_runtime",
    "priority",
    "pool",
    "node",
];

/// Applies `cpu=4,memory=16Gi,workers=2` to a spec value. Returns the overrides as an object,
/// for showing which shape each row is.
pub fn apply_shape(m: &mut Map<String, Value>, shape: &str) -> Result<Map<String, Value>> {
    let mut applied = Map::new();
    for part in shape.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (k, v) = key_value(part, "--compare")?;
        let k = k.replace('-', "_");
        let bad = |e: String| CliError::usage(format!("--compare \"{shape}\": {e}."));
        let value = match k.as_str() {
            "cpu" => json!(
                v.parse::<quark_model::Cpu>()
                    .map_err(|e| bad(e.to_string()))?
                    .to_string()
            ),
            "memory" => json!(
                v.parse::<quark_model::Memory>()
                    .map_err(|e| bad(e.to_string()))?
                    .to_string()
            ),
            "gpu" | "workers" => json!(
                v.parse::<u32>()
                    .map_err(|_| bad(format!("{k} must be a whole number")))?
            ),
            "max_runtime" => json!(
                v.parse::<quark_model::DurationSecs>()
                    .map_err(|e| bad(e.to_string()))?
                    .secs()
            ),
            "priority" => json!(v.parse::<quark_model::Priority>().map_err(bad)?.as_str()),
            "pool" | "node" => json!(v),
            _ => {
                return Err(CliError::usage(format!(
                    "--compare does not know \"{k}\"; use {}.",
                    COMPARE_KEYS.join(", ")
                )));
            }
        };
        match k.as_str() {
            "cpu" | "memory" | "gpu" => {
                sub(m, "resources").insert(k.clone(), value.clone());
            }
            _ => {
                m.insert(k.clone(), value.clone());
            }
        }
        applied.insert(k, value);
    }
    if applied.is_empty() {
        return Err(CliError::usage(
            "--compare needs at least one override, like cpu=4,memory=16Gi.",
        ));
    }
    Ok(applied)
}

/// The service spec value with every flag applied.
pub fn service_value(a: &ServiceSpecArgs) -> Result<Map<String, Value>> {
    let mut m = base(a.file.as_deref())?;
    set(&mut m, "name", a.name.clone().map(Value::String));
    set(&mut m, "image", a.image.clone().map(Value::String));
    set(&mut m, "port", a.port.map(|p| json!(p)));
    set(&mut m, "replicas", a.replicas.map(|r| json!(r)));
    if a.cpu.is_some() || a.memory.is_some() || a.gpu.is_some() {
        let r = sub(&mut m, "resources");
        set(r, "cpu", a.cpu.map(|c| json!(c.to_string())));
        set(r, "memory", a.memory.map(|c| json!(c.to_string())));
        set(r, "gpu", a.gpu.map(|g| json!(g)));
    }
    if a.persistent {
        m.insert("persistent".into(), json!(true));
        m.remove("ttl");
    }
    set(&mut m, "ttl", a.ttl.map(|d| json!(d.secs())));
    if a.public
        || a.hostname.is_some()
        || a.access.is_some()
        || !a.allow_users.is_empty()
        || a.password_secret.is_some()
    {
        let e = sub(&mut m, "expose");
        if a.public {
            e.insert("public".into(), json!(true));
        }
        set(e, "hostname", a.hostname.clone().map(Value::String));
        let access = access_value(a.access, &a.allow_users, a.password_secret.as_deref())?;
        if let Some(acc) = access {
            e.insert("access".into(), acc);
        }
    }
    set(
        &mut m,
        "health",
        a.health_path.clone().map(|p| json!({ "path": p })),
    );
    merge_pairs(&mut m, "env", env_pairs(&a.env, &a.env_file)?);
    if !a.secrets.is_empty() {
        m.insert("secrets".into(), secret_refs(&a.secrets)?);
    }
    if !a.volumes.is_empty() {
        m.insert("volumes".into(), volume_mounts(&a.volumes)?);
    }
    merge_pairs(&mut m, "labels", labels(&a.labels)?);
    if let Some(port) = a.metrics_port {
        let mm = sub(&mut m, "metrics");
        mm.insert("port".into(), json!(port));
        set(mm, "path", a.metrics_path.clone().map(Value::String));
        set(mm, "interval", a.metrics_interval.map(|d| json!(d.secs())));
    }
    set(&mut m, "node", a.node.clone().map(Value::String));
    set(&mut m, "pool", a.pool.clone().map(Value::String));
    set(&mut m, "pipeline", a.pipeline.clone().map(Value::String));
    if !a.args.is_empty() {
        m.insert("args".into(), strings(&a.args));
    }
    if !a.command.is_empty() {
        m.insert("command".into(), strings(&a.command));
    }
    Ok(m)
}

/// The `access` object from the access flags, or `None` when no access flag was given.
pub fn access_value(
    access: Option<AccessArg>,
    users: &[String],
    secret: Option<&str>,
) -> Result<Option<Value>> {
    let mode = match (access, secret, users.is_empty()) {
        (Some(a), _, _) => a,
        (None, Some(_), _) => AccessArg::Password,
        (None, None, false) => AccessArg::Quark,
        (None, None, true) => return Ok(None),
    };
    Ok(Some(match mode {
        AccessArg::Quark => {
            if secret.is_some() {
                return Err(CliError::usage(
                    "--password-secret only goes with --access password.",
                ));
            }
            if users.is_empty() {
                json!({"mode": "quark"})
            } else {
                json!({"mode": "quark", "users": users})
            }
        }
        AccessArg::Password => {
            if !users.is_empty() {
                return Err(CliError::usage(
                    "--allow-user only goes with --access quark.",
                ));
            }
            let Some(secret) = secret else {
                return Err(CliError::usage(
                    "--access password needs --password-secret <secret> (or --password-stdin on expose).",
                ));
            };
            json!({"mode": "password", "secret": secret})
        }
        AccessArg::Open => {
            if secret.is_some() || !users.is_empty() {
                return Err(CliError::usage(
                    "--access open takes no --allow-user or --password-secret.",
                ));
            }
            json!({"mode": "open"})
        }
    }))
}

/// Decodes and validates a service spec value.
pub fn service_from_value(m: Map<String, Value>) -> Result<ServiceSpec> {
    let mut missing = Vec::new();
    missing.extend(require(&m, "name", "--name", "A service"));
    missing.extend(require(&m, "image", "--image", "A service"));
    missing.extend(require(&m, "port", "--port", "A service"));
    if m.get("resources").is_none() {
        missing.push(Violation::new(
            "resources",
            "resources_required",
            "A service needs --cpu and --memory per replica.",
        ));
    }
    if !missing.is_empty() {
        return Err(violations_error(missing));
    }
    let spec: ServiceSpec = decode(Value::Object(m), "The service spec")?;
    let v = spec.validate();
    if !v.is_empty() {
        return Err(violations_error(v));
    }
    Ok(spec)
}

pub fn service_spec(a: &ServiceSpecArgs) -> Result<ServiceSpec> {
    service_from_value(service_value(a)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> JobSpecArgs {
        JobSpecArgs {
            name: Some("train".into()),
            image: Some("ada/train:1".into()),
            cpu: Some("2".parse().unwrap()),
            memory: Some("4Gi".parse().unwrap()),
            ..Default::default()
        }
    }

    #[test]
    fn flags_make_a_valid_spec() {
        let mut a = args();
        a.env = vec!["A=1".into()];
        a.secrets = vec!["hf-token".into(), "db:DB_URL".into()];
        a.volumes = vec!["data:/data:10Gi:ro".into()];
        a.command = vec!["python".into(), "train.py".into()];
        a.max_runtime = Some("2h".parse().unwrap());
        let s = job_spec(&a).unwrap();
        assert_eq!(s.resources.cpu.millis(), 2000);
        assert_eq!(s.env["A"], "1");
        assert_eq!(s.secrets[1].env.as_deref(), Some("DB_URL"));
        assert!(s.volumes[0].read_only);
        assert_eq!(s.volumes[0].size.unwrap().mib(), 10 * 1024);
        assert_eq!(s.command, vec!["python", "train.py"]);
        assert_eq!(s.max_runtime.unwrap().secs(), 7200);
    }

    #[test]
    fn files_are_overridden_by_flags() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("job.yaml");
        std::fs::write(
            &f,
            "name: base\nimage: ada/x:1\nresources: {cpu: 1, memory: 1Gi}\nenv: {A: file, B: file}\nafter: [j-0000000000]\n",
        )
        .unwrap();
        let a = JobSpecArgs {
            file: Some(f.display().to_string()),
            cpu: Some("4".parse().unwrap()),
            env: vec!["A=flag".into()],
            after: vec!["j-1111111111".into()],
            ..Default::default()
        };
        let s = job_spec(&a).unwrap();
        assert_eq!(s.name, "base");
        assert_eq!(s.resources.cpu.millis(), 4000);
        assert_eq!(s.resources.memory.mib(), 1024);
        assert_eq!(s.env["A"], "flag");
        assert_eq!(s.env["B"], "file");
        assert_eq!(s.after, vec!["j-1111111111"]);
    }

    #[test]
    fn missing_fields_name_their_flags() {
        let e = job_spec(&JobSpecArgs::default()).unwrap_err();
        assert_eq!(e.code, "validation_failed");
        assert!(e.hint.unwrap().contains("--name"));
        let mut a = args();
        a.memory = None;
        a.cpu = Some("2".parse().unwrap());
        let e = job_spec(&a).unwrap_err();
        assert_eq!(e.violations[0].field, "resources.memory");
        assert!(e.hint.unwrap().contains("--memory"));
    }

    #[test]
    fn unknown_fields_in_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("job.yaml");
        std::fs::write(
            &f,
            "name: a\nimage: b/c:1\nresources: {cpu: 1, memory: 1Gi}\nprivileged: true\n",
        )
        .unwrap();
        let e = job_spec(&JobSpecArgs {
            file: Some(f.display().to_string()),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(e.exit, 2);
        assert!(e.message.contains("privileged"), "{}", e.message);
    }

    #[test]
    fn shapes() {
        let mut m = job_value(&args()).unwrap();
        let applied = apply_shape(&mut m, "cpu=8, memory=32Gi,workers=2").unwrap();
        assert_eq!(applied.len(), 3);
        let s = job_from_value(m).unwrap();
        assert_eq!(s.resources.cpu.millis(), 8000);
        assert_eq!(s.workers, 2);
        assert!(apply_shape(&mut Map::new(), "colour=red").is_err());
        assert!(apply_shape(&mut Map::new(), "cpu=lots").is_err());
    }

    #[test]
    fn service_access() {
        let a = ServiceSpecArgs {
            name: Some("demo".into()),
            image: Some("ada/demo:1".into()),
            port: Some(8080),
            cpu: Some("1".parse().unwrap()),
            memory: Some("1Gi".parse().unwrap()),
            public: true,
            password_secret: Some("demo-pw".into()),
            ..Default::default()
        };
        let s = service_spec(&a).unwrap();
        assert!(s.expose.public);
        assert_eq!(
            s.expose.access,
            quark_model::Access::Password {
                secret: "demo-pw".into()
            }
        );
        assert!(access_value(Some(AccessArg::Password), &[], None).is_err());
        assert!(access_value(Some(AccessArg::Open), &["x".into()], None).is_err());
    }
}
