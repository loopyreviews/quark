use super::*;
use crate::distribution::{DIGEST, Params, digest, name};
use axum::body::Body;
use futures::StreamExt;
use http::{HeaderMap, Method, header};
use sha2::{Digest, Sha256};
use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom},
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

// The offset is the durable acknowledgement. An interrupted write can leave
// an extra tail. A crash after the final rename can leave no staging file.
pub(crate) async fn recover(db: &SqlitePool, root: &Path) -> Result<()> {
    let rows: Vec<(String, i64)> = sqlx::query_as("SELECT id,offset FROM uploads")
        .fetch_all(db)
        .await?;
    for (id, offset) in rows {
        Uuid::try_parse(&id).map_err(|_| invalid())?;
        let path = root.join("uploads").join(&id);
        match fs::metadata(&path).await {
            Ok(meta) if meta.len() >= offset as u64 => {
                if meta.len() > offset as u64 {
                    let file = File::options().write(true).open(path).await?;
                    file.set_len(offset as u64).await?;
                    file.sync_all().await?;
                }
                continue;
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        sqlx::query("DELETE FROM uploads WHERE id=?")
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(())
}

pub(crate) struct Upload<'a> {
    pub method: Method,
    pub headers: &'a HeaderMap,
    pub params: &'a Params,
    pub body: Body,
}
fn missing() -> Error {
    reject(
        Status::NOT_FOUND,
        "BLOB_UNKNOWN",
        "Check the blob digest and repository.",
    )
}
fn expired() -> Error {
    reject(
        Status::NOT_FOUND,
        "BLOB_UPLOAD_UNKNOWN",
        "Start a new upload in this repository.",
    )
}
fn invalid() -> Error {
    reject(
        Status::BAD_REQUEST,
        "BLOB_UPLOAD_INVALID",
        "Retry the upload with the correct byte count.",
    )
}
fn quota_error(limit: u64, usage: u64) -> Error {
    denied(format!(
        "This push would exceed the storage limit of {limit} bytes. Current usage is {usage} bytes. Delete unused repositories or prune old tags and wait for collection, or ask an administrator to raise the quota."
    ))
}

async fn link(
    db: &mut SqliteConnection,
    repo: &str,
    d: &str,
    size: i64,
    limit: Option<u64>,
) -> Result<()> {
    if let Some(limit) = limit {
        let usage = owner_bytes(db, owner(repo)).await?;
        let charged: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM owner_blobs WHERE owner=? AND digest=?)",
        )
        .bind(owner(repo))
        .bind(d)
        .fetch_one(&mut *db)
        .await?;
        if !charged && usage.saturating_add(size as u64) > limit {
            return Err(quota_error(limit, usage));
        }
    }
    push_repo(db, repo).await?;
    sqlx::query(
        "INSERT INTO links(repo,digest,touched) VALUES(?,?,?)
         ON CONFLICT(repo,digest) DO UPDATE SET touched=excluded.touched",
    )
    .bind(repo)
    .bind(d)
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}
pub(crate) async fn owner_bytes(db: &mut SqliteConnection, user: &str) -> Result<u64> {
    let bytes: i64 =
        sqlx::query_scalar("SELECT COALESCE(sum(size),0) FROM owner_blobs WHERE owner=?")
            .bind(user)
            .fetch_one(db)
            .await?;
    Ok(bytes as u64)
}
fn created(repo: &str, d: &str) -> Result<Response> {
    Ok(Response::builder()
        .status(Status::CREATED)
        .header(DIGEST, d)
        .header(header::LOCATION, format!("/v2/{repo}/blobs/{d}"))
        .body(Body::empty())?)
}
fn progress(repo: &str, id: &str, len: u64, status: Status) -> Result<Response> {
    let mut resp = if status == Status::RANGE_NOT_SATISFIABLE {
        reject(
            status,
            "BLOB_UPLOAD_INVALID",
            "Resume at the next byte after the acknowledged range.",
        )
        .into_response()
    } else {
        status.into_response()
    };
    let headers = resp.headers_mut();
    for (key, value) in [
        ("docker-upload-uuid", id.to_owned()),
        ("location", format!("/v2/{repo}/blobs/uploads/{id}")),
        ("range", format!("0-{}", len.saturating_sub(1))),
    ] {
        headers.insert(key, value.parse().map_err(http::Error::from)?);
    }
    Ok(resp)
}
fn pair(value: &str) -> Option<(&str, &str)> {
    let (start, end) = value.split_once('-')?;
    (start.bytes().chain(end.bytes()).all(|b| b.is_ascii_digit())).then_some((start, end))
}
fn span(value: &str, offset: u64) -> Option<u64> {
    let (start, end) = pair(value)?;
    if start.parse::<u64>().ok()? != offset {
        return None;
    }
    end.parse::<u64>().ok()?.checked_sub(offset)?.checked_add(1)
}
fn range(value: &str, size: u64) -> Option<(u64, u64)> {
    let (start, end) = pair(value.strip_prefix("bytes=")?)?;
    let last = size.checked_sub(1)?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        return (suffix > 0).then_some((size.saturating_sub(suffix), last));
    }
    let start = start.parse().ok()?;
    let end = if end.is_empty() {
        last
    } else {
        last.min(end.parse().ok()?)
    };
    (start <= end).then_some((start, end))
}

impl Registry {
    pub(crate) async fn start(
        &self,
        repo: &str,
        actor: &str,
        headers: &HeaderMap,
        params: &Params,
        body: Body,
    ) -> Result<Response> {
        if let (Some(d), Some(from)) = (params.get("mount"), params.get("from")) {
            digest(d)?;
            if name(from).is_ok() {
                let limit = self.0.policy.quota(owner(repo)).await?;
                let mut tx = self.0.db.begin().await?;
                let size: Option<i64> = sqlx::query_scalar(
                    "SELECT size FROM links JOIN blobs USING(digest) WHERE repo=? AND digest=?",
                )
                .bind(from)
                .bind(d)
                .fetch_optional(&mut *tx)
                .await?;
                if let Some(size) = size {
                    link(&mut tx, repo, d, size, limit).await?;
                    tx.commit().await?;
                    return created(repo, d);
                }
            }
        }
        if let Some(d) = params.get("digest") {
            digest(d)?;
        }
        let id = Uuid::new_v4().to_string();
        let _lock = self.upload_lock(&id).lock().await;
        let file = File::create_new(self.upload_path(&id)).await?;
        file.sync_all().await?;
        File::open(self.0.root.join("uploads"))
            .await?
            .sync_all()
            .await?;
        sqlx::query("INSERT INTO uploads(id,repo,actor,touched) VALUES(?,?,?,?)")
            .bind(&id)
            .bind(repo)
            .bind(actor)
            .bind(now())
            .execute(&self.0.db)
            .await?;
        if let Some(d) = params.get("digest") {
            let result = self.append(repo, &id, 0, Some(d), headers, body).await;
            if result.is_err() {
                self.cancel(&id).await?;
            }
            result
        } else {
            progress(repo, &id, 0, Status::ACCEPTED)
        }
    }

    // A fixed number of locks bounds bookkeeping even for arbitrary client IDs.
    pub(crate) fn upload_lock(&self, id: &str) -> &Mutex<()> {
        let bucket = id
            .get(..2)
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .unwrap_or_default();
        &self.0.uploads[bucket as usize]
    }
    async fn cancel(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM uploads WHERE id=?")
            .bind(id)
            .execute(&self.0.db)
            .await?;
        remove(&self.upload_path(id)).await?;
        Ok(())
    }
    pub(crate) async fn session(
        &self,
        repo: &str,
        actor: &str,
        id: &str,
        req: Upload<'_>,
    ) -> Result<Response> {
        let _lock = self.upload_lock(id).lock().await;
        let offset: i64 =
            sqlx::query_scalar("SELECT offset FROM uploads WHERE id=? AND repo=? AND actor=?")
                .bind(id)
                .bind(repo)
                .bind(actor)
                .fetch_optional(&self.0.db)
                .await?
                .ok_or_else(expired)?;
        let offset = offset as u64;
        match req.method {
            Method::GET | Method::HEAD => progress(repo, id, offset, Status::NO_CONTENT),
            Method::DELETE => {
                self.cancel(id).await?;
                Ok(Status::NO_CONTENT.into_response())
            }
            Method::PATCH | Method::PUT => {
                let target = if req.method == Method::PUT {
                    let d = req.params.get("digest").ok_or_else(bad_digest)?;
                    digest(d)?;
                    Some(d.as_str())
                } else {
                    None
                };
                let result = self
                    .append(repo, id, offset, target, req.headers, req.body)
                    .await;
                if result.is_err() {
                    // Failed chunks and digest mismatches must not consume
                    // space outside the acknowledged session size.
                    let path = self.upload_path(id);
                    if let Ok(file) = File::options().write(true).open(path).await
                        && file.metadata().await?.len() > offset
                    {
                        file.set_len(offset).await?;
                    }
                }
                result
            }
            _ => Err(reject(
                Status::METHOD_NOT_ALLOWED,
                "UNSUPPORTED",
                "Check the upload method.",
            )),
        }
    }

    async fn append(
        &self,
        repo: &str,
        id: &str,
        offset: u64,
        target: Option<&str>,
        headers: &HeaderMap,
        body: Body,
    ) -> Result<Response> {
        let expected = if let Some(v) = headers.get(header::CONTENT_RANGE) {
            let Some(len) = v.to_str().ok().and_then(|v| span(v, offset)) else {
                return progress(repo, id, offset, Status::RANGE_NOT_SATISFIABLE);
            };
            Some(len)
        } else {
            None
        };
        let declared = headers
            .get(header::CONTENT_LENGTH)
            .map(|v| {
                v.to_str()
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or_else(invalid)
            })
            .transpose()?;
        let limit = self.0.policy.quota(owner(repo)).await?;
        let path = self.upload_path(id);
        let mut file = File::options().write(true).open(&path).await?;
        // Discard any unacknowledged tail left by a disconnect or crash.
        if file.metadata().await?.len() < offset {
            return Err(expired());
        }
        file.set_len(offset).await?;
        file.seek(SeekFrom::Start(offset)).await?;
        let received = async {
            let mut stream = body.into_data_stream();
            let mut len = offset;
            while let Some(chunk) = tokio::time::timeout(Duration::from_secs(120), stream.next())
                .await
                .map_err(|_| invalid())?
            {
                let bytes = chunk.map_err(|_| invalid())?;
                len = len.checked_add(bytes.len() as u64).ok_or_else(invalid)?;
                if len > i64::MAX as u64 || expected.is_some_and(|n| len - offset > n) {
                    return Err(invalid());
                }
                if let Some(limit) = limit
                    && len > limit
                {
                    return Err(quota_error(limit, self.owner_usage(owner(repo)).await?));
                }
                file.write_all(&bytes).await?;
            }
            if [expected, declared]
                .into_iter()
                .flatten()
                .any(|n| n != len - offset)
            {
                return Err(invalid());
            }
            Ok(len)
        }
        .await;
        // Tokio may still have a write in flight when reading a later frame
        // fails. Join it before rolling back the session's uncommitted tail.
        file.flush().await?;
        let len = received?;
        file.sync_all().await?;
        drop(file);
        let Some(d) = target else {
            let mut tx = self.0.db.begin().await?;
            // Bound staged content independently from published content.
            // Until the digest is verified we cannot know whether it deduplicates.
            if let Some(limit) = limit {
                let staged: i64 = sqlx::query_scalar(
                    "SELECT coalesce(sum(offset),0) FROM uploads WHERE id<>? AND repo GLOB ?",
                )
                .bind(id)
                .bind(format!("{}/*", owner(repo)))
                .fetch_one(&mut *tx)
                .await?;
                if (staged as u64).saturating_add(len) > limit {
                    return Err(denied(format!(
                        "The staging limit is {limit} bytes. Other pending uploads use {staged} bytes. Finish or cancel an upload first."
                    )));
                }
            }
            sqlx::query("UPDATE uploads SET offset=?, touched=? WHERE id=?")
                .bind(len as i64)
                .bind(now())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return progress(repo, id, len, Status::ACCEPTED);
        };
        let mut file = File::open(&path).await?;
        let mut hash = Sha256::new();
        let mut buf = vec![0; 256 * 1024];
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        if format!("sha256:{:x}", hash.finalize()) != d {
            return Err(bad_digest());
        }
        // Hold the writer through the atomic rename and metadata commit. A crash
        // can leave an unlinked complete object, never a partially visible one.
        let mut tx = self.0.db.begin().await?;
        sqlx::query(
            "INSERT INTO blobs(digest,size,created) VALUES(?,?,?)
         ON CONFLICT(digest) DO NOTHING",
        )
        .bind(d)
        .bind(len as i64)
        .bind(now())
        .execute(&mut *tx)
        .await?;
        link(&mut tx, repo, d, len as i64, limit).await?;
        fs::rename(path, self.blob_path(d)).await?;
        for dir in ["blobs", "uploads"] {
            File::open(self.0.root.join(dir)).await?.sync_all().await?;
        }
        sqlx::query("DELETE FROM uploads WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        created(repo, d)
    }

    pub(crate) async fn blob(
        &self,
        repo: &str,
        d: &str,
        headers: &HeaderMap,
        head: bool,
    ) -> Result<Response> {
        let mut tx = self.0.db.begin().await?;
        let size: i64 = sqlx::query_scalar(
            "SELECT size FROM links JOIN blobs USING(digest) WHERE repo=? AND digest=?",
        )
        .bind(repo)
        .bind(d)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(missing)?;
        let size = size as u64;
        let mut file = File::open(self.blob_path(d)).await?;
        if file.metadata().await?.len() != size {
            return Err(missing());
        }
        let mut builder = Response::builder()
            .header(DIGEST, d)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::ACCEPT_RANGES, "bytes");
        let mut count = size;
        if !head
            && let Some(value) = headers
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .filter(|v| v.starts_with("bytes=") && !v.contains(','))
        {
            let Some((start, end)) = range(value, size) else {
                let mut resp = reject(
                    Status::RANGE_NOT_SATISFIABLE,
                    "SIZE_INVALID",
                    "Request a range within this blob.",
                )
                .into_response();
                resp.headers_mut().insert(
                    header::CONTENT_RANGE,
                    format!("bytes */{size}")
                        .parse()
                        .map_err(http::Error::from)?,
                );
                return Ok(resp);
            };
            builder = builder
                .status(Status::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
            file.seek(SeekFrom::Start(start)).await?;
            count = end - start + 1;
        }
        let at = now();
        sqlx::query("UPDATE links SET touched=? WHERE repo=? AND digest=?")
            .bind(at)
            .bind(repo)
            .bind(d)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE repositories SET pulled=? WHERE name=?")
            .bind(at)
            .bind(repo)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let body = if head {
            Body::empty()
        } else {
            Body::from_stream(ReaderStream::with_capacity(file.take(count), 128 * 1024))
        };
        Ok(builder.header(header::CONTENT_LENGTH, count).body(body)?)
    }

    pub(crate) async fn delete_blob(&self, repo: &str, d: &str) -> Result<()> {
        let mut tx = self.0.db.begin().await?;
        let used: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM layers WHERE repo=? AND blob=?)")
                .bind(repo)
                .bind(d)
                .fetch_one(&mut *tx)
                .await?;
        if used {
            return Err(reject(
                Status::METHOD_NOT_ALLOWED,
                "UNSUPPORTED",
                "Delete the manifests referencing this blob first.",
            ));
        }
        if sqlx::query("DELETE FROM links WHERE repo=? AND digest=?")
            .bind(repo)
            .bind(d)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            == 0
        {
            return Err(missing());
        }
        tx.commit().await?;
        Ok(())
    }
}
pub(crate) async fn remove(path: &Path) -> Result<bool> {
    match fs::remove_file(path).await {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
