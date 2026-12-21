use super::*;
use crate::distribution::{DIGEST, Params, digest};
use axum::body::{Body, to_bytes};
use futures::TryStreamExt;
use http::{HeaderMap, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::{BTreeMap, BTreeSet};

const IMAGE: &str = "application/vnd.oci.image.manifest.v1+json";
const INDEX: &str = "application/vnd.oci.image.index.v1+json";
const DOCKER: &str = "application/vnd.docker.distribution.manifest.v2+json";
const LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
const MAX: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    schema_version: u32,
    media_type: Option<String>,
    artifact_type: Option<String>,
    annotations: Option<BTreeMap<String, String>>,
    config: Option<Descriptor>,
    layers: Option<Vec<Descriptor>>,
    manifests: Option<Vec<Descriptor>>,
    subject: Option<Descriptor>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Descriptor {
    media_type: String,
    digest: String,
    size: i64,
    platform: Option<Platform>,
}
#[derive(Deserialize)]
struct Platform {
    os: String,
    architecture: String,
}

impl Platform {
    fn label(&self) -> Option<String> {
        [&self.os, &self.architecture]
            .iter()
            .all(|s| {
                !s.is_empty()
                    && s.as_str() != "unknown"
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            })
            .then(|| format!("{}/{}", self.os, self.architecture))
    }
}
fn invalid() -> Error {
    reject(
        Status::BAD_REQUEST,
        "MANIFEST_INVALID",
        "Supply a schema 2 image or index with valid descriptors and matching media type.",
    )
}
fn missing(d: &str) -> Error {
    reject(
        Status::BAD_REQUEST,
        "MANIFEST_BLOB_UNKNOWN",
        format!("Push {d} to this repository first."),
    )
}

impl Document {
    fn validate(&self, headers: &HeaderMap) -> Result<&'static str> {
        let header = headers.get(header::CONTENT_TYPE).map(|h| {
            h.to_str()
                .unwrap_or_default()
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
        });
        let media = header.or(self.media_type.as_deref()).ok_or_else(invalid)?;
        if self.schema_version != 2 || self.media_type.as_deref().is_some_and(|m| m != media) {
            return Err(invalid());
        }
        for desc in self
            .config
            .iter()
            .chain(self.layers.iter().flatten())
            .chain(self.manifests.iter().flatten())
            .chain(&self.subject)
        {
            if desc.size < 0 || !desc.media_type.contains('/') || digest(&desc.digest).is_err() {
                return Err(invalid());
            }
        }
        match (
            media,
            self.config.is_some(),
            self.layers.is_some(),
            self.manifests.is_some(),
        ) {
            (IMAGE, true, true, false) => Ok(IMAGE),
            (DOCKER, true, true, false) => Ok(DOCKER),
            (INDEX, false, false, true) => Ok(INDEX),
            (LIST, false, false, true) => Ok(LIST),
            _ => Err(invalid()),
        }
    }
}

fn accepts(headers: &HeaderMap, media: &str) -> bool {
    if !headers.contains_key(header::ACCEPT) {
        return true;
    }
    let mut best = None;
    for item in headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|h| h.split(','))
    {
        let mut parts = item.split(';');
        let specificity = match parts.next().unwrap_or_default().trim() {
            s if s.eq_ignore_ascii_case(media) => 2,
            s if s.eq_ignore_ascii_case("application/*") => 1,
            "*/*" => 0,
            _ => continue,
        };
        let allowed = parts
            .filter_map(|param| param.trim().split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case("q"))
            .is_none_or(|(_, q)| q.parse::<f32>().is_ok_and(|q| q > 0.0 && q <= 1.0));
        best = best.max(Some((specificity, allowed)));
    }
    best.is_some_and(|(_, allowed)| allowed)
}

pub(crate) async fn lookup(db: &mut SqliteConnection, repo: &str, r: &str) -> Result<String> {
    if r.contains(':') {
        return Ok(r.into());
    }
    sqlx::query_scalar("SELECT digest FROM tags WHERE repo=? AND tag=?")
        .bind(repo)
        .bind(r)
        .fetch_optional(db)
        .await?
        .ok_or_else(unknown_manifest)
}

impl Registry {
    async fn platforms(
        &self,
        db: &mut SqliteConnection,
        repo: &str,
        doc: &Document,
    ) -> Result<BTreeSet<String>> {
        let mut platforms = BTreeSet::new();
        for desc in doc.config.iter().chain(doc.layers.iter().flatten()) {
            let size: i64 = sqlx::query_scalar(
                "SELECT size FROM links JOIN blobs USING(digest) WHERE repo=? AND digest=?",
            )
            .bind(repo)
            .bind(&desc.digest)
            .fetch_optional(&mut *db)
            .await?
            .ok_or_else(|| missing(&desc.digest))?;
            if size != desc.size {
                return Err(invalid());
            }
        }
        if let Some(config) = &doc.config
            && config.size <= MAX as i64
        {
            let bytes = tokio::fs::read(self.blob_path(&config.digest)).await?;
            // Arbitrary artifacts, including attestations, need not have an image config.
            if let Ok(p) = serde_json::from_slice::<Platform>(&bytes)
                && let Some(label) = p.label()
            {
                platforms.insert(label);
            }
        }
        for desc in doc.manifests.iter().flatten() {
            let (media, size, labels): (String, i64, String) = sqlx::query_as(
                "SELECT media,length(body),platforms FROM manifests WHERE repo=? AND digest=?",
            )
            .bind(repo)
            .bind(&desc.digest)
            .fetch_optional(&mut *db)
            .await?
            .ok_or_else(|| missing(&desc.digest))?;
            if size != desc.size || media != desc.media_type {
                return Err(invalid());
            }
            if let Some(label) = desc.platform.as_ref().and_then(Platform::label) {
                platforms.insert(label);
            } else {
                platforms.extend(serde_json::from_str::<Vec<String>>(&labels)?);
            }
        }
        Ok(platforms)
    }

    pub(crate) async fn put(
        &self,
        repo: &str,
        r: &str,
        headers: &HeaderMap,
        body: Body,
    ) -> Result<Response> {
        let _guard = self.0.collection.read().await;
        let bytes = tokio::time::timeout(Duration::from_secs(60), to_bytes(body, MAX))
            .await
            .map_err(|_| invalid())?
            .map_err(|_| {
                reject(
                    Status::PAYLOAD_TOO_LARGE,
                    "MANIFEST_INVALID",
                    "Submit a manifest of at most 8 MiB.",
                )
            })?;
        let d = format!("sha256:{:x}", Sha256::digest(&bytes));
        if r.contains(':') && d != r {
            return Err(bad_digest());
        }
        let doc: Document = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let media = doc.validate(headers)?;
        let subject = doc.subject.as_ref().map(|s| s.digest.as_str());
        let artifact = doc
            .artifact_type
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| doc.config.as_ref().map(|c| c.media_type.as_str()));
        let mut tx = self.0.db.begin().await?;
        let platforms = self.platforms(&mut tx, repo, &doc).await?;
        push_repo(&mut tx, repo).await?;
        let at = now();
        sqlx::query(
            "INSERT INTO manifests(
                repo,digest,media,body,subject,artifact,annotations,platforms,touched
            )
            VALUES(?,?,?,?,?,?,?,?,?)
            ON CONFLICT(repo,digest) DO UPDATE SET touched=excluded.touched",
        )
        .bind(repo)
        .bind(&d)
        .bind(media)
        .bind(&bytes[..])
        .bind(subject)
        .bind(artifact)
        .bind(
            doc.annotations
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .bind(serde_json::to_string(&platforms)?)
        .bind(at)
        .execute(&mut *tx)
        .await?;
        for layer in doc.config.iter().chain(doc.layers.iter().flatten()) {
            sqlx::query("INSERT OR IGNORE INTO layers(repo,parent,blob) VALUES(?,?,?)")
                .bind(repo)
                .bind(&d)
                .bind(&layer.digest)
                .execute(&mut *tx)
                .await?;
        }
        for child in doc.manifests.iter().flatten() {
            sqlx::query("INSERT OR IGNORE INTO children(repo,parent,child) VALUES(?,?,?)")
                .bind(repo)
                .bind(&d)
                .bind(&child.digest)
                .execute(&mut *tx)
                .await?;
        }
        if r != d {
            super::management::touch_tag(&mut tx, repo, r).await?;
            sqlx::query(
                "INSERT INTO tags(repo,tag,digest,pushed) VALUES(?,?,?,?)
                ON CONFLICT(repo,tag) DO UPDATE SET
                    digest=excluded.digest,pushed=excluded.pushed,pulled=NULL",
            )
            .bind(repo)
            .bind(r)
            .bind(&d)
            .bind(at)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        let mut builder = Response::builder()
            .status(Status::CREATED)
            .header(DIGEST, &d)
            .header(header::LOCATION, format!("/v2/{repo}/manifests/{d}"));
        if let Some(subject) = subject {
            builder = builder.header("oci-subject", subject);
        }
        Ok(builder.body(Body::empty())?)
    }

    pub(crate) async fn manifest(
        &self,
        repo: &str,
        r: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let mut tx = self.0.db.begin().await?;
        let d = lookup(&mut tx, repo, r).await?;
        let (media, bytes): (String, Vec<u8>) =
            sqlx::query_as("SELECT media,body FROM manifests WHERE repo=? AND digest=?")
                .bind(repo)
                .bind(&d)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(unknown_manifest)?;
        if !accepts(headers, &media) {
            return Err(reject(
                Status::NOT_ACCEPTABLE,
                "MANIFEST_UNKNOWN",
                format!("Include {media} in Accept to fetch this manifest."),
            ));
        }
        let at = now();
        sqlx::query("UPDATE tags SET pulled=? WHERE repo=? AND digest=? AND (tag=? OR ?=digest)")
            .bind(at)
            .bind(repo)
            .bind(&d)
            .bind(r)
            .bind(r)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE repositories SET pulled=? WHERE name=?")
            .bind(at)
            .bind(repo)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE manifests SET touched=? WHERE repo=? AND digest=?")
            .bind(at)
            .bind(repo)
            .bind(&d)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Response::builder()
            .header(header::CONTENT_TYPE, media)
            .header(header::CONTENT_LENGTH, bytes.len())
            .header(DIGEST, d)
            .body(Body::from(bytes))?)
    }

    pub(crate) async fn referrers(&self, repo: &str, d: &str, params: &Params) -> Result<Response> {
        let filter = params.get("artifactType");
        let after = params.get("last").map(String::as_str).unwrap_or_default();
        if !after.is_empty() {
            digest(after)?;
        }
        let mut rows = sqlx::query(
            "SELECT digest,media,length(body) AS size,artifact,annotations FROM manifests
             WHERE repo=? AND subject=? AND (? IS NULL OR artifact=?) AND digest>?
             ORDER BY digest",
        )
        .bind(repo)
        .bind(d)
        .bind(filter)
        .bind(filter)
        .bind(after)
        .fetch(&self.0.db);
        let mut builder = Response::builder().header(header::CONTENT_TYPE, INDEX);
        if filter.is_some() {
            builder = builder.header("oci-filters-applied", "artifactType");
        }
        // Annotations can be nearly as large as a manifest. Stream rows into
        // a bounded page, always allowing at least one descriptor through.
        let mut page =
            format!(r#"{{"schemaVersion":2,"mediaType":"{INDEX}","manifests":["#).into_bytes();
        let mut last = String::new();
        while let Some(row) = rows.try_next().await? {
            let mut desc = json!({
                "digest":row.try_get::<String,_>("digest")?,
                "mediaType":row.try_get::<String,_>("media")?,
                "size":row.try_get::<i64,_>("size")?
            });
            if let Some(artifact) = row.try_get::<Option<String>, _>("artifact")? {
                desc["artifactType"] = artifact.into();
            }
            if let Some(annotations) = row.try_get::<Option<String>, _>("annotations")? {
                desc["annotations"] = serde_json::from_str(&annotations)?;
            }
            let bytes = serde_json::to_vec(&desc)?;
            if !last.is_empty() {
                if page.len() + bytes.len() + 3 > MAX {
                    let mut query = url::form_urlencoded::Serializer::new(String::new());
                    query.append_pair("last", &last);
                    if let Some(value) = filter {
                        query.append_pair("artifactType", value);
                    }
                    builder = builder.header(
                        header::LINK,
                        format!(
                            "</v2/{repo}/referrers/{d}?{}>; rel=\"next\"",
                            query.finish()
                        ),
                    );
                    break;
                }
                page.push(b',');
            }
            page.extend(bytes);
            last = row.try_get("digest")?;
        }
        page.extend(b"]}");
        Ok(builder.body(Body::from(page))?)
    }
}
