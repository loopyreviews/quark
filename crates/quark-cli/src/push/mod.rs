//! `quark image push`: an image from disk to a registry, with no Docker daemon in the path.
//!
//! The steps: read the source ([`source`]), check its platforms against the cluster's nodes,
//! make sure the registry has every blob (existing, mounted from another repository, or
//! uploaded in resumable chunks, [`registry`]), then put the manifests and, for a
//! multi-platform image, the index under the tag.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use quark_model::{ErrorCode, Me, ServerInfo, exit};
use serde_json::json;

use crate::Ctx;
use crate::cli::ImagePushArgs;
use crate::client::{Call, Client};
use crate::error::{CliError, Result};
use crate::output::{bytes, parse};

pub mod registry;
pub mod source;

use registry::{Auth, Outcome, Registry, short};

/// Where an image goes: an optional registry host, `owner/name` and a tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: Option<String>,
    pub repository: String,
    pub tag: String,
}

/// Parses `[host/]owner/name[:tag]`.
pub fn parse_target(raw: &str) -> Result<Target> {
    let bad = || {
        CliError::usage(format!("\"{raw}\" is not an image reference."))
            .hint("Write owner/name:tag, like ada/train:1; the tag defaults to latest.")
    };
    if raw.contains('@') {
        return Err(bad().hint("Push to a tag; the digest is worked out from the image."));
    }
    let (path, tag) = match raw.rsplit_once(':') {
        Some((p, t)) if !t.contains('/') => (p, t.to_string()),
        _ => (raw, "latest".to_string()),
    };
    let segs: Vec<&str> = path.split('/').collect();
    let (host, segs) = if segs.len() > 2
        && (segs[0].contains('.') || segs[0].contains(':') || segs[0] == "localhost")
    {
        (Some(segs[0].to_string()), &segs[1..])
    } else {
        (None, &segs[..])
    };
    if segs.len() != 2 {
        return Err(bad());
    }
    let component_ok = |s: &str| {
        !s.is_empty()
            && s.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            })
            && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
    };
    if !segs.iter().all(|s| component_ok(s)) {
        return Err(bad().hint("Repository names use lowercase letters, digits, '.', '_' and '-'."));
    }
    let tag_ok = tag.len() <= 128
        && tag
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !tag_ok {
        return Err(CliError::usage(format!("\"{tag}\" is not a valid tag."))
            .hint("Tags use letters, digits, '.', '_' and '-', up to 128 characters."));
    }
    Ok(Target {
        host,
        repository: segs.join("/"),
        tag,
    })
}

/// Normalises an architecture name the way Kubernetes and OCI spell it.
fn arch(a: &str) -> String {
    match a {
        "x86_64" | "x86-64" => "amd64".into(),
        "aarch64" => "arm64".into(),
        other => other.to_string(),
    }
}

/// Refuses an image none of whose platforms any node can run.
pub fn check_platforms(platforms: &[String], node_arches: &BTreeSet<String>) -> Result<()> {
    if node_arches.is_empty() {
        return Ok(());
    }
    let runnable = platforms.iter().any(|p| {
        let mut parts = p.split('/');
        let os = parts.next().unwrap_or("");
        let a = arch(parts.next().unwrap_or(""));
        os == "linux" && node_arches.contains(&a)
    });
    if runnable {
        return Ok(());
    }
    let want = node_arches
        .iter()
        .map(|a| format!("linux/{a}"))
        .collect::<Vec<_>>()
        .join(",");
    Err(CliError::api(
        ErrorCode::Unschedulable,
        format!(
            "The image is built for {}, but the cluster's nodes are {}: no node could run it.",
            platforms.join(", "),
            node_arches.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
    )
    .hint(format!("Build it for the cluster with docker buildx build --platform {want} ..., or pass --force to push it anyway.")))
}

pub fn run(ctx: &Ctx, a: ImagePushArgs) -> Result<i32> {
    let target = parse_target(&a.reference)?;
    let chunk = a.chunk_size.map(|m| m.bytes()).unwrap_or(16 << 20);

    // Read the source first: a damaged archive should fail before anything is sent.
    let spool;
    let (path, want) = match (&a.from, &a.docker) {
        (Some(p), _) => (p.clone(), None),
        (None, Some(image)) => {
            spool = docker_save(ctx, image)?;
            (spool.to_path_buf(), Some(image.as_str()))
        }
        (None, None) => {
            return Err(CliError::usage(
                "Say what to push with --from PATH or --docker IMAGE.",
            ));
        }
    };
    let files = source::Files::open(&path)?;
    let plan = source::load(&files, want)?;
    if !plan.skipped.is_empty() {
        ctx.out.note(&format!(
            "Left out (not in the source): {}.",
            plan.skipped.join(", ")
        ));
    }

    // Where to push and as whom. Quark's token only ever goes to Quark's own registry.
    let resolved = ctx.resolved().ok();
    let api = match &resolved {
        Some(r) if r.token.is_some() => Some(Client::new(
            &r.server,
            r.token.clone(),
            ctx.agent().map(str::to_string),
        )?),
        _ => None,
    };
    // A registry-only credential can inspect the target architectures without
    // needing access to node records. Never forward it to a different origin.
    let info = match &api {
        Some(c) if a.registry.is_none() || !a.force => Some(parse::<ServerInfo>(&c.get("/info")?)?),
        _ => None,
    };
    let (base, auth, own) = match &a.registry {
        Some(reg) => {
            let url = url::Url::parse(&crate::config::normalise_server(reg)?).map_err(|e| {
                CliError::usage(format!("\"{reg}\" is not a registry address: {e}."))
            })?;
            let same = resolved
                .as_ref()
                .and_then(|r| url::Url::parse(&r.server).ok())
                .is_some_and(|s| s.origin() == url.origin());
            let auth = match (&api, same) {
                (Some(c), true) => {
                    quark_auth(c, resolved.as_ref().and_then(|r| r.username.clone()))?
                }
                _ => Auth::None,
            };
            (url, auth, same)
        }
        None => {
            let c = api.as_ref().ok_or_else(|| {
                CliError::unauthenticated("Pushing to Quark's registry needs you signed in.")
                    .hint("Run quark auth login, or set QUARK_TOKEN.")
            })?;
            if let Some(info) = &info {
                if !info.features.registry {
                    return Err(CliError::api(
                        ErrorCode::NotConfigured,
                        "This server has no image registry.",
                    )
                    .hint(
                        "Check quark version --json or use --registry to select another registry.",
                    ));
                }
                if let Some(host) = &target.host
                    && *host != info.registry.push_host
                {
                    return Err(CliError::usage(format!(
                        "{host} is not this server's registry ({}).",
                        info.registry.push_host
                    ))
                    .hint("Leave the host out, or pass --registry to push somewhere else."));
                }
            }
            let url = url::Url::parse(&c.base)
                .map_err(|e| CliError::local(format!("The server address is not valid: {e}.")))?;
            (
                url,
                quark_auth(c, resolved.as_ref().and_then(|r| r.username.clone()))?,
                true,
            )
        }
    };

    if !a.force {
        match &info {
            Some(i) => {
                let arches = i.registry.architectures.iter().map(|a| arch(a)).collect();
                check_platforms(&plan.platforms(), &arches)?;
            }
            None => ctx.out.note("No Quark server is configured, so the image's platforms were not checked against any nodes."),
        }
    }

    // Mount candidates: what the caller named, then their other repositories.
    let mut mounts: Vec<String> = a.mount_from.clone();
    if own
        && let Some(c) = &api
        && let Ok(v) = c.list(
            Call::get("/images").query_opt("user", target.repository.split('/').next()),
            Some(20),
            None,
        )
    {
        for item in v["items"].as_array().into_iter().flatten() {
            if let Some(name) = item["name"].as_str()
                && name != target.repository
                && !mounts.iter().any(|m| m == name)
            {
                mounts.push(name.to_string());
            }
        }
    }
    mounts.truncate(10);

    let mut reg = Registry::new(
        crate::client::http_client()?,
        base,
        target.repository.clone(),
        auth,
        chunk,
    );
    reg.ping()?;

    let mut seen = BTreeSet::new();
    let blobs: Vec<&source::Blob> = plan
        .images
        .iter()
        .flat_map(|i| std::iter::once(&i.config).chain(i.layers.iter()))
        .filter(|b| seen.insert(b.digest.clone()))
        .collect();
    let total: u64 = blobs.iter().map(|b| b.size).sum();
    let (mut uploaded, mut mounted, mut existing, mut resumed) = (0u32, 0u32, 0u32, 0u64);
    let mut done_bytes = 0u64;
    let tty = ctx.out.chatty();
    for (i, blob) in blobs.iter().enumerate() {
        let label = format!("[{}/{}] {}", i + 1, blobs.len(), short(&blob.digest));
        let mut last_draw = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let mut draw = |sent: u64| {
            if tty && last_draw.elapsed().as_millis() >= 100 {
                last_draw = std::time::Instant::now();
                let mut err = std::io::stderr().lock();
                let _ = write!(
                    err,
                    "\r\x1b[2K{label}  {} / {}  (total {} / {})",
                    bytes(sent),
                    bytes(blob.size),
                    bytes(done_bytes + sent),
                    bytes(total)
                );
                let _ = err.flush();
            }
        };
        let outcome = reg.push_blob(blob, &mounts, &mut draw)?;
        done_bytes += blob.size;
        let what = match outcome {
            Outcome::Existing => {
                existing += 1;
                "already there".to_string()
            }
            Outcome::Mounted => {
                mounted += 1;
                "mounted".to_string()
            }
            Outcome::Uploaded { resumed_from } => {
                uploaded += 1;
                resumed += resumed_from;
                if resumed_from > 0 {
                    format!(
                        "uploaded {} (resumed at {})",
                        bytes(blob.size),
                        bytes(resumed_from)
                    )
                } else {
                    format!("uploaded {}", bytes(blob.size))
                }
            }
        };
        if tty {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "\r\x1b[2K{label}  {what}");
        }
    }

    // Manifests: each platform's by digest under an index, or the one manifest under the tag.
    let (digest, media_type) = match &plan.index {
        Some((media, body)) => {
            for img in &plan.images {
                reg.put_manifest(&img.digest, &img.media_type, &img.manifest)?;
            }
            (reg.put_manifest(&target.tag, media, body)?, media.clone())
        }
        None => {
            let img = &plan.images[0];
            (
                reg.put_manifest(&target.tag, &img.media_type, &img.manifest)?,
                img.media_type.clone(),
            )
        }
    };
    let reference = format!("{}:{}", target.repository, target.tag);
    let v = json!({
        "reference": reference,
        "repository": target.repository,
        "tag": target.tag,
        "digest": digest,
        "media_type": media_type,
        "platforms": plan.platforms(),
        "skipped_platforms": plan.skipped,
        "size_bytes": total,
        "blobs": {"uploaded": uploaded, "mounted": mounted, "existing": existing},
        "resumed_bytes": resumed,
    });
    ctx.out.emit(&v, |_| {
        Ok(format!(
            "Pushed {reference} ({}) for {}: {} uploaded, {} mounted, {} already there.\nDigest {digest}\n",
            bytes(total),
            plan.platforms().join(", "),
            uploaded,
            mounted,
            existing
        ))
    })?;
    Ok(exit::OK)
}

/// The credential for Quark's registry: Basic with the username when it is known, since that is
/// what registries expect; Bearer otherwise.
fn quark_auth(c: &Client, username: Option<String>) -> Result<Auth> {
    let Some(token) = c.token().map(str::to_string) else {
        return Ok(Auth::None);
    };
    let username = match username {
        Some(u) => Some(u),
        None => c
            .get("/auth/me")
            .ok()
            .and_then(|v| parse::<Me>(&v).ok())
            .map(|m| m.user.username),
    };
    Ok(match username {
        Some(u) => Auth::Basic(u, token),
        None => Auth::Bearer(token),
    })
}

/// Runs `docker save` into a temporary file. The archive's table of contents comes last, and the
/// platform check must run before any upload, so it cannot be streamed straight through.
fn docker_save(ctx: &Ctx, image: &str) -> Result<tempfile::TempPath> {
    if image.starts_with('-') {
        return Err(CliError::usage(format!(
            "\"{image}\" is not an image name."
        )));
    }
    let tmp = tempfile::Builder::new()
        .prefix("quark-push-")
        .suffix(".tar")
        .tempfile()
        .map_err(|e| CliError::local(format!("Could not create a temporary file: {e}.")))?
        .into_temp_path();
    ctx.out.note(&format!("Saving {image} from Docker..."));
    let out = Command::new("docker")
        .arg("save")
        .arg("-o")
        .arg(PathBuf::from(&*tmp))
        .arg(image)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| {
            CliError::local(format!("Could not run docker: {e}.")).hint(
                "Install Docker, or save the image another way (podman save) and pass --from.",
            )
        })?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let e = CliError::local(format!("docker save {image} failed: {msg}"));
        return Err(
            if msg.contains("No such image")
                || msg.contains("not found")
                || msg.contains("reference does not exist")
            {
                CliError::not_found(format!("Docker has no image {image}."))
                    .hint("List local images with docker images.")
            } else {
                e
            },
        );
    }
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert_eq!(
            parse_target("ada/train:1").unwrap(),
            Target {
                host: None,
                repository: "ada/train".into(),
                tag: "1".into()
            }
        );
        assert_eq!(parse_target("ada/train").unwrap().tag, "latest");
        let t = parse_target("localhost:5000/ada/train:v2").unwrap();
        assert_eq!(t.host.as_deref(), Some("localhost:5000"));
        assert_eq!(t.repository, "ada/train");
        assert!(parse_target("train:1").is_err());
        assert!(parse_target("ada/Train:1").is_err());
        assert!(parse_target("ada/train:-x").is_err());
        assert!(parse_target("ada/train@sha256:00").is_err());
    }

    #[test]
    fn platform_check() {
        let amd: BTreeSet<String> = ["amd64".to_string()].into();
        assert!(check_platforms(&["linux/amd64".into()], &amd).is_ok());
        assert!(check_platforms(&["linux/arm64".into(), "linux/amd64".into()], &amd).is_ok());
        let e = check_platforms(&["linux/arm64".into()], &amd).unwrap_err();
        assert_eq!(e.exit, exit::USAGE);
        assert!(e.hint.unwrap().contains("--platform linux/amd64"));
        assert!(check_platforms(&["linux/arm64".into()], &BTreeSet::new()).is_ok());
        assert_eq!(arch("x86_64"), "amd64");
    }
}
