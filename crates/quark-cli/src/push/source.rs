//! Reading an image from disk: a `docker save` / `podman save` archive, an OCI layout directory,
//! or an OCI archive, gzipped or not.
//!
//! Nothing is unpacked. A tar is indexed once (each member's offset and size), and blobs are read
//! straight out of it when they are uploaded. A gzipped archive is decompressed once to a
//! temporary file, since gzip cannot be read from the middle.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::{CliError, Result, io_error};

pub const OCI_INDEX: &str = "application/vnd.oci.image.index.v1+json";
pub const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
pub const OCI_CONFIG: &str = "application/vnd.oci.image.config.v1+json";
pub const OCI_LAYER_TAR: &str = "application/vnd.oci.image.layer.v1.tar";
pub const OCI_LAYER_GZIP: &str = "application/vnd.oci.image.layer.v1.tar+gzip";
pub const DOCKER_LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
pub const DOCKER_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// Where a blob's bytes are.
#[derive(Clone, Debug)]
pub enum Loc {
    /// A whole file.
    File(PathBuf),
    /// A member of a tar file: its data starts at `offset` and is `len` bytes long.
    Tar {
        path: PathBuf,
        offset: u64,
        len: u64,
    },
    /// Bytes built in memory (a manifest written for a legacy archive, a rewritten index).
    Memory(std::sync::Arc<Vec<u8>>),
}

impl Loc {
    /// The blob's size in bytes. (Named for what it measures; a blob is never asked if empty.)
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> Result<u64> {
        match self {
            Loc::File(p) => std::fs::metadata(p)
                .map(|m| m.len())
                .map_err(|e| io_error("read", p, e)),
            Loc::Tar { len, .. } => Ok(*len),
            Loc::Memory(b) => Ok(b.len() as u64),
        }
    }

    /// A reader positioned at `from` bytes into the blob.
    pub fn open_at(&self, from: u64) -> Result<Box<dyn Read + Send>> {
        match self {
            Loc::File(p) => {
                let mut f = File::open(p).map_err(|e| io_error("open", p, e))?;
                f.seek(SeekFrom::Start(from))
                    .map_err(|e| io_error("read", p, e))?;
                Ok(Box::new(f))
            }
            Loc::Tar { path, offset, len } => {
                let mut f = File::open(path).map_err(|e| io_error("open", path, e))?;
                f.seek(SeekFrom::Start(offset + from))
                    .map_err(|e| io_error("read", path, e))?;
                Ok(Box::new(f.take(len.saturating_sub(from))))
            }
            Loc::Memory(b) => {
                let start = (from as usize).min(b.len());
                Ok(Box::new(std::io::Cursor::new(b[start..].to_vec())))
            }
        }
    }

    pub fn read_all(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.open_at(0)?
            .read_to_end(&mut out)
            .map_err(|e| CliError::local(format!("Could not read the image: {e}.")))?;
        Ok(out)
    }

    /// The sha256 digest of the bytes, as `sha256:<hex>`.
    pub fn digest(&self) -> Result<String> {
        let mut r = self.open_at(0)?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = r
                .read(&mut buf)
                .map_err(|e| CliError::local(format!("Could not read the image: {e}.")))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(format!("sha256:{}", hex::encode(h.finalize())))
    }
}

/// The files of an archive or layout, by normalised path.
pub struct Files {
    entries: BTreeMap<String, Loc>,
    /// The decompressed copy of a gzipped archive, removed when this is dropped.
    _temp: Option<tempfile::TempPath>,
}

impl Files {
    pub fn get(&self, path: &str) -> Option<&Loc> {
        self.entries.get(&normalise(path))
    }

    /// A blob of an OCI layout by digest.
    pub fn blob(&self, digest: &str) -> Option<&Loc> {
        let (alg, hex) = digest.split_once(':')?;
        self.get(&format!("blobs/{alg}/{hex}"))
    }

    /// Opens an archive file or a layout directory.
    pub fn open(path: &Path) -> Result<Files> {
        if path.is_dir() {
            let mut entries = BTreeMap::new();
            walk_dir(path, path, &mut entries)?;
            return Ok(Files {
                entries,
                _temp: None,
            });
        }
        let mut f = File::open(path).map_err(|e| io_error("open", path, e))?;
        let mut magic = [0u8; 2];
        let n = f.read(&mut magic).map_err(|e| io_error("read", path, e))?;
        if n == 2 && magic == [0x1f, 0x8b] {
            // Gzip cannot be read from the middle: decompress once into a temporary file.
            f.seek(SeekFrom::Start(0))
                .map_err(|e| io_error("read", path, e))?;
            let mut tmp = tempfile::NamedTempFile::new()
                .map_err(|e| CliError::local(format!("Could not create a temporary file: {e}.")))?;
            let mut gz = flate2::read::GzDecoder::new(std::io::BufReader::new(f));
            std::io::copy(&mut gz, tmp.as_file_mut()).map_err(|e| {
                CliError::usage(format!(
                    "{} is not a readable gzip archive: {e}.",
                    path.display()
                ))
            })?;
            let temp = tmp.into_temp_path();
            let entries = index_tar(&temp)?;
            return Ok(Files {
                entries,
                _temp: Some(temp),
            });
        }
        Ok(Files {
            entries: index_tar(path)?,
            _temp: None,
        })
    }
}

fn normalise(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn walk_dir(root: &Path, dir: &Path, out: &mut BTreeMap<String, Loc>) -> Result<()> {
    for entry in std::fs::read_dir(dir).map_err(|e| io_error("read", dir, e))? {
        let entry = entry.map_err(|e| io_error("read", dir, e))?;
        let path = entry.path();
        if path.is_dir() {
            walk_dir(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("/");
            out.insert(rel, Loc::File(path));
        }
    }
    Ok(())
}

/// Lists a tar's members with where their data is. Hard and symbolic links (docker save links
/// repeated layers) point at the member they name.
fn index_tar(path: &Path) -> Result<BTreeMap<String, Loc>> {
    let f = File::open(path).map_err(|e| io_error("open", path, e))?;
    let mut archive = tar::Archive::new(std::io::BufReader::new(f));
    let mut entries = BTreeMap::new();
    let mut links: Vec<(String, String)> = Vec::new();
    let not_tar = |e: std::io::Error| {
        CliError::usage(format!("{} is not an image archive: {e}.", path.display()))
            .hint("Give a docker save or podman save archive, an OCI layout directory, or an OCI archive.")
    };
    for entry in archive.entries().map_err(not_tar)? {
        let entry = entry.map_err(not_tar)?;
        let name = normalise(&entry.path().map_err(not_tar)?.to_string_lossy());
        let kind = entry.header().entry_type();
        if kind.is_file() {
            entries.insert(
                name,
                Loc::Tar {
                    path: path.to_path_buf(),
                    offset: entry.raw_file_position(),
                    len: entry.size(),
                },
            );
        } else if (kind.is_symlink() || kind.is_hard_link())
            && let Ok(Some(target)) = entry.link_name()
        {
            let target = target.to_string_lossy().to_string();
            let resolved = if kind.is_symlink() {
                let dir = name.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                normalise(&format!("{dir}/{target}"))
            } else {
                normalise(&target)
            };
            links.push((name, resolved));
        }
    }
    for (name, target) in links {
        if let Some(loc) = entries.get(&target).cloned() {
            entries.insert(name, loc);
        }
    }
    if entries.is_empty() {
        return Err(CliError::usage(format!(
            "{} is empty or not a tar archive.",
            path.display()
        )));
    }
    Ok(entries)
}

/// A blob to push.
#[derive(Clone, Debug)]
pub struct Blob {
    pub digest: String,
    pub size: u64,
    pub loc: Loc,
}

/// One single-platform image: its manifest and the blobs it references.
#[derive(Clone, Debug)]
pub struct Image {
    pub platform: String,
    pub media_type: String,
    pub manifest: Vec<u8>,
    pub digest: String,
    pub config: Blob,
    pub layers: Vec<Blob>,
}

/// What to push: one image, or several under an index.
#[derive(Clone, Debug)]
pub struct Push {
    pub images: Vec<Image>,
    /// The index for a multi-platform image: media type and bytes.
    pub index: Option<(String, Vec<u8>)>,
    /// Platforms left out because their blobs are not in the source (docker save with the
    /// containerd store keeps only the local platform's content) or that are attestations.
    pub skipped: Vec<String>,
}

impl Push {
    pub fn platforms(&self) -> Vec<String> {
        self.images.iter().map(|i| i.platform.clone()).collect()
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn json_of(loc: &Loc, what: &str) -> Result<Value> {
    let bytes = loc.read_all()?;
    serde_json::from_slice(&bytes)
        .map_err(|e| CliError::usage(format!("The image's {what} is not valid JSON: {e}.")))
}

fn platform_of(config: &Value) -> String {
    let os = config["os"].as_str().unwrap_or("unknown");
    let arch = config["architecture"].as_str().unwrap_or("unknown");
    match config["variant"].as_str() {
        Some(v) if !v.is_empty() => format!("{os}/{arch}/{v}"),
        _ => format!("{os}/{arch}"),
    }
}

/// Reads what to push from the files. `want` picks an image when the source holds several
/// (matched against the names they were saved under).
pub fn load(files: &Files, want: Option<&str>) -> Result<Push> {
    if let Some(index) = files.get("index.json") {
        return load_oci(files, index, want);
    }
    if let Some(m) = files.get("manifest.json") {
        return load_docker(files, m, want);
    }
    Err(CliError::usage("The source has neither index.json (OCI) nor manifest.json (docker save).")
        .hint("Give a docker save or podman save archive, an OCI layout directory, or an OCI archive."))
}

fn names_of(desc: &Value) -> Vec<String> {
    let a = &desc["annotations"];
    [
        "io.containerd.image.name",
        "org.opencontainers.image.ref.name",
    ]
    .iter()
    .filter_map(|k| a[*k].as_str().map(str::to_string))
    .collect()
}

/// True when `name` (as saved) is the image `want` names: `train:latest` matches
/// `docker.io/library/train:latest`, and `latest` matches a bare ref name.
fn name_matches(name: &str, want: &str) -> bool {
    let want_full = if want.contains(':') || want.contains('@') {
        want.to_string()
    } else {
        format!("{want}:latest")
    };
    name == want
        || name == want_full
        || name.ends_with(&format!("/{want_full}"))
        || name.ends_with(&format!("/library/{want_full}"))
}

fn load_oci(files: &Files, index: &Loc, want: Option<&str>) -> Result<Push> {
    let top = json_of(index, "index.json")?;
    let descs = top["manifests"].as_array().cloned().unwrap_or_default();
    if descs.is_empty() {
        return Err(CliError::usage("The image's index.json lists no images."));
    }
    let chosen = if descs.len() == 1 {
        descs[0].clone()
    } else {
        let matching: Vec<&Value> = match want {
            Some(w) => descs
                .iter()
                .filter(|d| names_of(d).iter().any(|n| name_matches(n, w)))
                .collect(),
            None => Vec::new(),
        };
        match matching.as_slice() {
            [one] => (*one).clone(),
            _ => {
                // Several entries can also be the platforms of one image, written straight into
                // index.json by some tools: treat them as an index.
                if descs.iter().all(|d| d["platform"].is_object()) {
                    return resolve_index(files, &top, None);
                }
                let names: Vec<String> = descs.iter().flat_map(names_of).collect();
                return Err(CliError::usage(
                    "The source holds several images; say which one to push.",
                )
                .hint(format!(
                    "Images in it: {}. Pass --docker with that name.",
                    if names.is_empty() {
                        "unnamed".into()
                    } else {
                        names.join(", ")
                    }
                )));
            }
        }
    };
    resolve_descriptor(files, &chosen)
}

fn resolve_descriptor(files: &Files, desc: &Value) -> Result<Push> {
    let digest = desc["digest"]
        .as_str()
        .ok_or_else(|| CliError::usage("An image entry has no digest."))?;
    let loc = files.blob(digest).ok_or_else(|| {
        CliError::usage(format!(
            "The source does not contain {digest}, which its index names."
        ))
    })?;
    let bytes = loc.read_all()?;
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|e| CliError::usage(format!("The manifest {digest} is not valid JSON: {e}.")))?;
    let media = desc["mediaType"]
        .as_str()
        .or_else(|| v["mediaType"].as_str())
        .unwrap_or(OCI_MANIFEST)
        .to_string();
    if media == OCI_INDEX || media == DOCKER_LIST || v["manifests"].is_array() {
        return resolve_index(files, &v, Some((media, bytes)));
    }
    let image = image_from_manifest(
        files,
        &v,
        media,
        bytes,
        desc["platform"].as_object().map(|p| {
            let os = p.get("os").and_then(Value::as_str).unwrap_or("unknown");
            let arch = p
                .get("architecture")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            match p.get("variant").and_then(Value::as_str) {
                Some(var) => format!("{os}/{arch}/{var}"),
                None => format!("{os}/{arch}"),
            }
        }),
    )?;
    Ok(Push {
        images: vec![image],
        index: None,
        skipped: Vec::new(),
    })
}

fn resolve_index(
    files: &Files,
    index: &Value,
    original: Option<(String, Vec<u8>)>,
) -> Result<Push> {
    let children = index["manifests"].as_array().cloned().unwrap_or_default();
    let mut images = Vec::new();
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    for child in &children {
        let p = &child["platform"];
        let platform = match p["variant"].as_str() {
            Some(v) => format!(
                "{}/{}/{}",
                p["os"].as_str().unwrap_or("unknown"),
                p["architecture"].as_str().unwrap_or("unknown"),
                v
            ),
            None => format!(
                "{}/{}",
                p["os"].as_str().unwrap_or("unknown"),
                p["architecture"].as_str().unwrap_or("unknown")
            ),
        };
        let attestation = child["annotations"]["vnd.docker.reference.type"].as_str()
            == Some("attestation-manifest")
            || platform.starts_with("unknown/");
        let Some(digest) = child["digest"].as_str() else {
            continue;
        };
        let resolved = files.blob(digest).and_then(|loc| {
            let bytes = loc.read_all().ok()?;
            let v: Value = serde_json::from_slice(&bytes).ok()?;
            let media = child["mediaType"]
                .as_str()
                .or_else(|| v["mediaType"].as_str())
                .unwrap_or(OCI_MANIFEST)
                .to_string();
            image_from_manifest(files, &v, media, bytes, Some(platform.clone())).ok()
        });
        match resolved {
            Some(img) if !attestation => {
                images.push(img);
                kept.push(child.clone());
            }
            _ => skipped.push(if attestation {
                format!("{platform} (attestation)")
            } else {
                platform
            }),
        }
    }
    if images.is_empty() {
        return Err(CliError::usage("None of the image's platforms has all its layers in the source.")
            .hint("Save the image again; with Docker's containerd store, pull the platform first (docker pull --platform ...)."));
    }
    if images.len() == 1 {
        // One platform left: push its manifest alone, as a plain single-platform image.
        return Ok(Push {
            images,
            index: None,
            skipped,
        });
    }
    let index = match original {
        Some(orig) if skipped.is_empty() => orig,
        _ => {
            // Some children were left out, so the index must be written again without them.
            let mut v = index.clone();
            v["manifests"] = Value::Array(kept);
            if v.get("mediaType").is_none() {
                v["mediaType"] = json!(OCI_INDEX);
            }
            if v.get("schemaVersion").is_none() {
                v["schemaVersion"] = json!(2);
            }
            let media = v["mediaType"].as_str().unwrap_or(OCI_INDEX).to_string();
            let bytes = serde_json::to_vec(&v)
                .map_err(|e| CliError::local(format!("Could not write the index: {e}.")))?;
            (media, bytes)
        }
    };
    Ok(Push {
        images,
        index: Some(index),
        skipped,
    })
}

fn image_from_manifest(
    files: &Files,
    v: &Value,
    media_type: String,
    bytes: Vec<u8>,
    platform: Option<String>,
) -> Result<Image> {
    let blob = |d: &Value| -> Result<Blob> {
        let digest = d["digest"]
            .as_str()
            .ok_or_else(|| CliError::usage("A manifest entry has no digest."))?
            .to_string();
        let loc = files
            .blob(&digest)
            .ok_or_else(|| {
                CliError::usage(format!("The source does not contain the blob {digest}."))
            })?
            .clone();
        let size = d["size"].as_u64().map_or_else(|| loc.len(), Ok)?;
        Ok(Blob { digest, size, loc })
    };
    let config = blob(&v["config"])?;
    let layers = v["layers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(blob)
        .collect::<Result<Vec<_>>>()?;
    let platform = match platform {
        Some(p) if !p.starts_with("unknown/") => p,
        _ => platform_of(&json_of(&config.loc, "configuration")?),
    };
    Ok(Image {
        platform,
        media_type,
        digest: sha256(&bytes),
        manifest: bytes,
        config,
        layers,
    })
}

/// The `manifest.json` of the classic `docker save` format: config and layer files by path.
fn load_docker(files: &Files, manifest: &Loc, want: Option<&str>) -> Result<Push> {
    let list = json_of(manifest, "manifest.json")?;
    let entries = list.as_array().cloned().unwrap_or_default();
    let entry = match entries.len() {
        0 => {
            return Err(CliError::usage(
                "The archive's manifest.json lists no images.",
            ));
        }
        1 => entries[0].clone(),
        _ => {
            let matching: Vec<&Value> = match want {
                Some(w) => entries
                    .iter()
                    .filter(|e| {
                        e["RepoTags"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|t| t.as_str().is_some_and(|t| name_matches(t, w)))
                    })
                    .collect(),
                None => Vec::new(),
            };
            match matching.as_slice() {
                [one] => (*one).clone(),
                _ => {
                    let tags: Vec<String> = entries
                        .iter()
                        .flat_map(|e| e["RepoTags"].as_array().cloned().unwrap_or_default())
                        .filter_map(|t| t.as_str().map(str::to_string))
                        .collect();
                    return Err(CliError::usage(
                        "The archive holds several images; say which one to push.",
                    )
                    .hint(format!(
                        "Images in it: {}. Pass --docker with that name.",
                        tags.join(", ")
                    )));
                }
            }
        }
    };
    let file_blob = |path: &str| -> Result<Blob> {
        let loc = files
            .get(path)
            .ok_or_else(|| CliError::usage(format!("The archive does not contain {path}.")))?
            .clone();
        // Docker 25 and later store files as blobs/sha256/<hex>: the name is the digest.
        let digest = match normalise(path).strip_prefix("blobs/sha256/") {
            Some(hex) if hex.len() == 64 => format!("sha256:{hex}"),
            _ => loc.digest()?,
        };
        Ok(Blob {
            digest,
            size: loc.len()?,
            loc,
        })
    };
    let config_path = entry["Config"]
        .as_str()
        .ok_or_else(|| CliError::usage("The archive's manifest.json has no Config."))?;
    let config = file_blob(config_path)?;
    let config_json = json_of(&config.loc, "configuration")?;
    let mut layers = Vec::new();
    let mut descriptors = Vec::new();
    for l in entry["Layers"].as_array().cloned().unwrap_or_default() {
        let path = l
            .as_str()
            .ok_or_else(|| CliError::usage("A layer in manifest.json is not a path."))?;
        let blob = file_blob(path)?;
        // Layers are pushed as they are: a gzip layer stays gzip, a plain tar stays a tar.
        let mut magic = [0u8; 2];
        let gz = blob.loc.open_at(0)?.read_exact(&mut magic).is_ok() && magic == [0x1f, 0x8b];
        descriptors.push(json!({"mediaType": if gz { OCI_LAYER_GZIP } else { OCI_LAYER_TAR }, "digest": blob.digest, "size": blob.size}));
        layers.push(blob);
    }
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": OCI_MANIFEST,
        "config": {"mediaType": OCI_CONFIG, "digest": config.digest, "size": config.size},
        "layers": descriptors,
    });
    let bytes = serde_json::to_vec(&manifest)
        .map_err(|e| CliError::local(format!("Could not write the manifest: {e}.")))?;
    let image = Image {
        platform: platform_of(&config_json),
        media_type: OCI_MANIFEST.into(),
        digest: sha256(&bytes),
        manifest: bytes,
        config,
        layers,
    };
    Ok(Push {
        images: vec![image],
        index: None,
        skipped: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_with(files: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let mut b = tar::Builder::new(tmp.reopen().unwrap());
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.finish().unwrap();
        tmp
    }

    #[test]
    fn legacy_docker_archive() {
        let config =
            br#"{"architecture":"arm64","os":"linux","rootfs":{"type":"layers","diff_ids":[]}}"#;
        let layer = b"not really a tar but bytes are bytes";
        let manifest =
            br#"[{"Config":"abc.json","RepoTags":["train:latest"],"Layers":["l1/layer.tar"]}]"#;
        let tmp = tar_with(&[
            ("manifest.json", manifest),
            ("abc.json", config),
            ("l1/layer.tar", layer),
        ]);
        let files = Files::open(tmp.path()).unwrap();
        let push = load(&files, None).unwrap();
        assert_eq!(push.platforms(), vec!["linux/arm64"]);
        let img = &push.images[0];
        assert_eq!(img.layers[0].digest, sha256(layer));
        assert_eq!(img.layers[0].loc.read_all().unwrap(), layer);
        assert_eq!(img.config.digest, sha256(config));
        let m: Value = serde_json::from_slice(&img.manifest).unwrap();
        assert_eq!(m["layers"][0]["mediaType"], OCI_LAYER_TAR);
        assert_eq!(img.digest, sha256(&img.manifest));
    }

    #[test]
    fn bad_sources() {
        let tmp = tar_with(&[("hello.txt", b"hi")]);
        let e = load(&Files::open(tmp.path()).unwrap(), None).unwrap_err();
        assert_eq!(e.exit, quark_model::exit::USAGE);
        let junk = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(junk.path(), b"").unwrap();
        assert!(Files::open(junk.path()).is_err());
    }

    #[test]
    fn names() {
        assert!(name_matches("docker.io/library/train:latest", "train"));
        assert!(name_matches("train:1", "train:1"));
        assert!(!name_matches("train:1", "train"));
        assert_eq!(normalise("./a/../b//c"), "b/c");
    }
}
