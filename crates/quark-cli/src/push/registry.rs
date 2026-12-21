//! The OCI distribution protocol, as much of it as pushing needs.
//!
//! Blobs go up in chunks (`POST` to open a session, `PATCH` per chunk, `PUT ?digest=` to close).
//! A failed chunk is retried after asking the registry how much it already has, and the session
//! address is saved after every chunk so a later run can pick the upload up where it stopped.

use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

use base64::Engine;
use reqwest::Method;
use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::source::Blob;
use crate::client::{RetryPolicy, retry_after};
use crate::config::{config_dir, write_private};
use crate::error::{CliError, Result};
use quark_model::ErrorCode;

/// How requests to the registry authenticate.
#[derive(Clone, Debug)]
pub enum Auth {
    None,
    Basic(String, String),
    Bearer(String),
}

/// A registry and one repository in it.
pub struct Registry {
    http: Http,
    /// `http(s)://host[:port]`, without `/v2`.
    pub base: url::Url,
    pub repo: String,
    auth: Auth,
    retry: RetryPolicy,
    pub chunk: u64,
    state: UploadState,
}

/// Open upload sessions, saved between runs: `<registry>/<repo>@<digest>` to session address.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UploadState {
    #[serde(default)]
    pub uploads: BTreeMap<String, String>,
}

impl UploadState {
    fn path() -> Result<std::path::PathBuf> {
        Ok(config_dir()?.join("push-state.json"))
    }

    pub fn load() -> UploadState {
        UploadState::path()
            .ok()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self) -> Result<()> {
        let body = serde_json::to_vec_pretty(self)
            .map_err(|e| CliError::local(format!("Could not encode the upload state: {e}.")))?;
        write_private(&UploadState::path()?, &body)
    }
}

/// What happened to one blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Existing,
    Mounted,
    /// Uploaded; the number is how many bytes an earlier attempt had already sent.
    Uploaded {
        resumed_from: u64,
    },
}

impl Registry {
    pub fn new(http: Http, base: url::Url, repo: String, auth: Auth, chunk: u64) -> Registry {
        Registry {
            http,
            base,
            repo,
            auth,
            retry: RetryPolicy::from_env(),
            chunk: chunk.max(64 * 1024),
            state: UploadState::load(),
        }
    }

    fn url(&self, path: &str) -> Result<url::Url> {
        self.base.join(path).map_err(|e| {
            CliError::local(format!(
                "Could not build a registry address from {path}: {e}."
            ))
        })
    }

    fn req(&self, method: Method, url: url::Url) -> RequestBuilder {
        let rb = self
            .http
            .request(method, url)
            .timeout(Duration::from_secs(300));
        match &self.auth {
            Auth::None => rb,
            Auth::Basic(u, p) => {
                let v = base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"));
                rb.header("Authorization", format!("Basic {v}"))
            }
            Auth::Bearer(t) => rb.bearer_auth(t),
        }
    }

    /// Sends a request built by `build`, retrying connection failures and transient answers.
    fn send(&self, what: &str, build: impl Fn() -> Result<RequestBuilder>) -> Result<Response> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match build()?.send() {
                Ok(r)
                    if r.status().is_success()
                        || r.status().as_u16() == 404
                        || r.status().is_redirection() =>
                {
                    return Ok(r);
                }
                Ok(r) => {
                    let status = r.status().as_u16();
                    let headers = r.headers().clone();
                    if attempt <= self.retry.retries
                        && matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
                    {
                        std::thread::sleep(
                            retry_after(&headers)
                                .unwrap_or_else(|| self.retry.delay(attempt))
                                .min(self.retry.max_retry_after),
                        );
                        continue;
                    }
                    return Err(self.error(what, r));
                }
                Err(e) if attempt <= self.retry.retries => {
                    let _ = e;
                    std::thread::sleep(self.retry.delay(attempt));
                }
                Err(e) => {
                    return Err(CliError::unavailable(format!(
                        "Could not reach the registry at {} to {what}: {e}.",
                        self.base
                    ))
                    .hint("Run the same push again: uploads resume where they stopped."));
                }
            }
        }
    }

    fn error(&self, what: &str, r: Response) -> CliError {
        let status = r.status().as_u16();
        let body = r.text().unwrap_or_default();
        // Registries answer {"errors":[{"code","message"}]}.
        let detail = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["errors"][0]["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| body.trim().chars().take(200).collect());
        let msg = format!(
            "The registry refused to {what} (status {status}{}).",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        );
        match status {
            401 => CliError::unauthenticated(msg).hint("Check the token; pushing needs the registry scope (quark auth login --scope registry)."),
            403 if detail.contains("limit") => CliError::api(ErrorCode::QuotaExceeded,msg).hint("Free space by removing unused images or ask an administrator to raise the quota."),
            403 => CliError::api(ErrorCode::Forbidden, msg).hint("You can push to your own namespace only (<you>/<name>), and your policy must allow pushing."),
            413 => CliError::api(ErrorCode::InvalidRequest, msg).hint("A proxy such as Cloudflare may limit request size. Retry quark image push with --chunk-size 16Mi or use the registry’s private address."),
            400 | 422 => CliError::api(ErrorCode::InvalidRequest, msg),
            _ => CliError::unavailable(msg),
        }
    }

    /// Checks the registry speaks the protocol and accepts the credential.
    pub fn ping(&self) -> Result<()> {
        let r = self.send("answer", || Ok(self.req(Method::GET, self.url("/v2/")?)))?;
        if r.status().as_u16() == 404 {
            // Not a passing failure: asking again gets the same answer.
            return Err(CliError::not_found(format!(
                "{} does not serve a registry at /v2/.",
                self.base
            ))
            .hint(
                "This server runs without a registry, or images go elsewhere: quark version --json shows .server.registry. Ask an admin.",
            ));
        }
        Ok(())
    }

    pub fn has_blob(&self, digest: &str) -> Result<bool> {
        let url = self.url(&format!("/v2/{}/blobs/{digest}", self.repo))?;
        let r = self.send("check a blob", || Ok(self.req(Method::HEAD, url.clone())))?;
        Ok(r.status().is_success())
    }

    /// Asks the registry to link a blob from another repository. Returns `None` when it was
    /// mounted, or the upload session the registry opened instead.
    fn try_mount(&self, digest: &str, from: &str) -> Result<Option<url::Url>> {
        let mut url = self.url(&format!("/v2/{}/blobs/uploads/", self.repo))?;
        url.query_pairs_mut()
            .append_pair("mount", digest)
            .append_pair("from", from);
        let r = self.send("mount a blob", || {
            Ok(self
                .req(Method::POST, url.clone())
                .header("Content-Length", "0"))
        })?;
        match r.status().as_u16() {
            201 => Ok(None),
            202 => Ok(Some(self.location(&r)?)),
            _ => Err(self.error("mount a blob", r)),
        }
    }

    fn start_upload(&self) -> Result<url::Url> {
        let url = self.url(&format!("/v2/{}/blobs/uploads/", self.repo))?;
        let r = self.send("start an upload", || {
            Ok(self
                .req(Method::POST, url.clone())
                .header("Content-Length", "0"))
        })?;
        if r.status().as_u16() != 202 {
            return Err(self.error("start an upload", r));
        }
        self.location(&r)
    }

    fn location(&self, r: &Response) -> Result<url::Url> {
        let loc = r
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                CliError::unavailable(
                    "The registry opened an upload without saying where (no Location header).",
                )
            })?;
        // Locations may be absolute or relative to the registry.
        r.url().join(loc).map_err(|e| {
            CliError::unavailable(format!(
                "The registry gave an upload address that is not valid: {e}."
            ))
        })
    }

    /// How many bytes an open session holds, or `None` if the registry no longer knows it.
    fn session_offset(&self, session: &url::Url) -> Result<Option<u64>> {
        let r = self.send("check an upload", || {
            Ok(self.req(Method::GET, session.clone()))
        })?;
        if !r.status().is_success() {
            return Ok(None);
        }
        Ok(Some(held(&r).unwrap_or(0)))
    }

    fn state_key(&self, digest: &str) -> String {
        format!("{}{}@{digest}", self.base, self.repo)
    }

    /// Makes sure the registry has a blob: already there, mounted from `mounts`, or uploaded.
    pub fn push_blob(
        &mut self,
        blob: &Blob,
        mounts: &[String],
        progress: &mut dyn FnMut(u64),
    ) -> Result<Outcome> {
        if self.has_blob(&blob.digest)? {
            progress(blob.size);
            return Ok(Outcome::Existing);
        }
        let key = self.state_key(&blob.digest);
        let mut session = None;
        let mut resumed_from = 0;
        if let Some(saved) = self.state.uploads.get(&key).cloned()
            && let Ok(url) = url::Url::parse(&saved)
            && let Ok(Some(offset)) = self.session_offset(&url)
        {
            resumed_from = offset.min(blob.size);
            session = Some(url);
        }
        if session.is_none() {
            for from in mounts.iter().filter(|m| **m != self.repo) {
                match self.try_mount(&blob.digest, from) {
                    Ok(None) => {
                        progress(blob.size);
                        return Ok(Outcome::Mounted);
                    }
                    // The registry could not mount but opened an upload: use it.
                    Ok(Some(url)) => {
                        session = Some(url);
                        break;
                    }
                    Err(_) => continue,
                }
            }
        }
        let session = match session {
            Some(s) => s,
            None => self.start_upload()?,
        };
        self.upload(blob, &key, session, resumed_from, progress)?;
        Ok(Outcome::Uploaded { resumed_from })
    }

    fn remember(&mut self, key: &str, session: &url::Url) {
        self.state
            .uploads
            .insert(key.to_string(), session.to_string());
        // Saving the state is what makes a later run resume; failing to save only loses that.
        let _ = self.state.save();
    }

    fn forget(&mut self, key: &str) {
        if self.state.uploads.remove(key).is_some() {
            let _ = self.state.save();
        }
    }

    fn upload(
        &mut self,
        blob: &Blob,
        key: &str,
        mut session: url::Url,
        mut offset: u64,
        progress: &mut dyn FnMut(u64),
    ) -> Result<()> {
        self.remember(key, &session);
        progress(offset);
        let mut failures = 0;
        while offset < blob.size {
            let len = self.chunk.min(blob.size - offset);
            let mut buf = vec![0u8; len as usize];
            blob.loc
                .open_at(offset)?
                .read_exact(&mut buf)
                .map_err(|e| {
                    CliError::local(format!("Could not read the image at byte {offset}: {e}."))
                })?;
            let range = format!("{}-{}", offset, offset + len - 1);
            let sent = self
                .req(Method::PATCH, session.clone())
                .header("Content-Type", "application/octet-stream")
                .header("Content-Range", range)
                .header("Content-Length", len.to_string())
                .body(buf)
                .send();
            match sent {
                Ok(r) if r.status().as_u16() == 202 => {
                    session = self.location(&r).unwrap_or(session);
                    offset = held(&r).unwrap_or(offset + len);
                    failures = 0;
                    self.remember(key, &session);
                    progress(offset);
                }
                Ok(r)
                    if r.status().as_u16() == 416
                        || r.status().is_server_error()
                        || r.status().as_u16() == 429 =>
                {
                    failures += 1;
                    if failures > self.retry.retries {
                        return Err(self.error("take a chunk", r));
                    }
                    std::thread::sleep(self.retry.delay(failures));
                    offset = self.resync(&session, key, offset)?;
                }
                Ok(r) => {
                    if r.status().as_u16() == 404 {
                        self.forget(key);
                    }
                    return Err(self.error("take a chunk", r));
                }
                Err(e) => {
                    failures += 1;
                    if failures > self.retry.retries {
                        return Err(CliError::unavailable(format!(
                            "The upload of {} broke off at byte {offset}: {e}.",
                            short(&blob.digest)
                        ))
                        .hint(
                            "Run the same push again: it resumes from where the registry stopped.",
                        ));
                    }
                    std::thread::sleep(self.retry.delay(failures));
                    offset = self.resync(&session, key, offset)?;
                }
            }
        }
        // Closing the session with the digest makes the registry verify every byte.
        let mut done = session.clone();
        done.query_pairs_mut().append_pair("digest", &blob.digest);
        let r = self.send("finish an upload", || {
            Ok(self
                .req(Method::PUT, done.clone())
                .header("Content-Length", "0"))
        })?;
        if r.status().as_u16() != 201 && !r.status().is_success() {
            let e = self.error("finish an upload", r);
            self.forget(key);
            return Err(if e.code == ErrorCode::InvalidRequest.as_str() {
                CliError::usage(format!(
                    "The registry says {} does not match its bytes; the source is damaged.",
                    short(&blob.digest)
                ))
                .hint("Save the image again and push the new archive.")
            } else {
                e
            });
        }
        self.forget(key);
        Ok(())
    }

    /// After a failed chunk, asks the registry how much it has, so the next chunk starts there.
    fn resync(&mut self, session: &url::Url, key: &str, offset: u64) -> Result<u64> {
        match self.session_offset(session)? {
            Some(have) => Ok(have),
            None => {
                self.forget(key);
                Err(CliError::unavailable(format!(
                    "The registry dropped the upload session at byte {offset}."
                ))
                .hint("Run the same push again; it starts this blob over."))
            }
        }
    }

    /// Puts a manifest or an index under a tag or a digest and returns the registry's digest.
    pub fn put_manifest(&self, reference: &str, media_type: &str, body: &[u8]) -> Result<String> {
        let url = self.url(&format!("/v2/{}/manifests/{reference}", self.repo))?;
        let r = self.send("take the manifest", || {
            Ok(self
                .req(Method::PUT, url.clone())
                .header("Content-Type", media_type)
                .body(body.to_vec()))
        })?;
        if !r.status().is_success() {
            return Err(self.error("take the manifest", r));
        }
        let ours = format!("sha256:{}", hex::encode(Sha256::digest(body)));
        let theirs = r
            .headers()
            .get("docker-content-digest")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        match theirs {
            Some(d) if d != ours => Err(CliError::unavailable(format!(
                "The registry stored the manifest as {d}, but its bytes hash to {ours}."
            ))),
            _ => Ok(ours),
        }
    }
}

/// How many bytes a session holds, from its `Range: 0-<last byte>` header. An empty session
/// says `0--1` (some registries `0-0` with no data), which is zero.
fn held(r: &Response) -> Option<u64> {
    let v = r.headers().get("range")?.to_str().ok()?;
    held_from(v)
}

fn held_from(v: &str) -> Option<u64> {
    let v = v.trim().trim_start_matches("bytes=");
    let (_, end) = v.split_once('-')?;
    let end: i64 = end.trim().parse().ok()?;
    Some((end + 1).max(0) as u64)
}

/// The first twelve hex digits of a digest, for people.
pub fn short(digest: &str) -> &str {
    let hex = digest.split_once(':').map(|(_, h)| h).unwrap_or(digest);
    hex.get(..12).unwrap_or(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(held_from("0-1048575"), Some(1_048_576));
        assert_eq!(held_from("0--1"), Some(0));
        assert_eq!(held_from("bytes=0-9"), Some(10));
        assert_eq!(held_from("junk"), None);
        assert_eq!(short("sha256:0123456789abcdef"), "0123456789ab");
    }
}
