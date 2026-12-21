use super::*;
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    routing::any,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderValue, Method, header};
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::{collections::HashMap, sync::LazyLock};

pub(crate) type Params = HashMap<String, String>;
const VERSION: &str = "docker-distribution-api-version";
pub(crate) const DIGEST: &str = "docker-content-digest";

pub(crate) fn name(repo: &str) -> Result<()> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^[a-z0-9]+(?:(?:\.|__?|-+)[a-z0-9]+)*(?:/[a-z0-9]+(?:(?:\.|__?|-+)[a-z0-9]+)*)+$",
        )
        .unwrap()
    });
    if repo.len() > 255 || !NAME.is_match(repo) {
        return Err(reject(
            Status::BAD_REQUEST,
            "NAME_INVALID",
            "Use an owner and a lowercase repository path, such as ada/train.",
        ));
    }
    Ok(())
}
pub(crate) fn digest(value: &str) -> Result<()> {
    if value.len() == 71
        && value.strip_prefix("sha256:").is_some_and(|s| {
            s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
    {
        Ok(())
    } else {
        Err(bad_digest())
    }
}
pub(crate) fn tag(value: &str) -> Result<()> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[a-zA-Z0-9_][a-zA-Z0-9._-]{0,127}$").unwrap());
    TAG.is_match(value).then_some(()).ok_or_else(|| {
        reject(
            Status::BAD_REQUEST,
            "MANIFEST_INVALID",
            "Supply a valid tag of at most 128 characters.",
        )
    })
}
pub(crate) fn reference(value: &str) -> Result<()> {
    if value.contains(':') {
        digest(value)
    } else {
        tag(value)
    }
}
fn challenge() -> Error {
    reject(
        Status::UNAUTHORIZED,
        "UNAUTHORIZED",
        "Sign in with a valid registry credential.",
    )
}
fn credentials(value: &HeaderValue) -> Option<Credentials> {
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("basic") {
        let decoded = String::from_utf8(STANDARD.decode(token.trim()).ok()?).ok()?;
        let (user, pass) = decoded.split_once(':')?;
        Some(Credentials::Basic {
            username: user.into(),
            password: pass.into(),
        })
    } else if scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty() {
        Some(Credentials::Bearer(token.trim().into()))
    } else {
        None
    }
}

async fn handle(State(reg): State<Registry>, req: Request) -> Response {
    // Keep each upload's lock until its last file write and metadata change
    // finish, even when hyper drops the handler on a disconnect.
    let result = if matches!(*req.method(), Method::PUT | Method::POST | Method::PATCH) {
        tokio::spawn(async move {
            let _permit = reg.0.transfers.try_acquire().map_err(|_| {
                reject(
                    Status::TOO_MANY_REQUESTS,
                    "TOOMANYREQUESTS",
                    "The registry is busy. Retry in one second.",
                )
            })?;
            reg.dispatch(req).await
        })
        .await
        .unwrap_or(Err(Error::Unavailable))
    } else {
        reg.dispatch(req).await
    };
    let mut response = result.unwrap_or_else(IntoResponse::into_response);
    response
        .headers_mut()
        .insert(VERSION, HeaderValue::from_static("registry/2.0"));
    response
}

impl Registry {
    /// Merge at the root of the host router. Leave these routes exempt from
    /// JSON request limits, response compression and cookie authentication.
    pub fn router(&self) -> Router {
        Router::new()
            .route("/v2", any(handle))
            .route("/v2/", any(handle))
            .route("/v2/{*path}", any(handle))
            .with_state(self.clone())
    }

    async fn dispatch(&self, req: Request) -> Result<Response> {
        let (parts, body) = req.into_parts();
        let headers = &parts.headers;
        let method = parts.method;
        let read = matches!(method, Method::GET | Method::HEAD);
        let identity = match headers.get(header::AUTHORIZATION) {
            Some(value) => Some(
                self.0
                    .auth
                    .authenticate(credentials(value).ok_or_else(challenge)?)
                    .await?
                    .ok_or_else(challenge)?,
            ),
            None if self.0.config.anonymous_pull && read => None,
            None => return Err(challenge()),
        };
        let path = parts.uri.path().strip_prefix("/v2/").unwrap_or_default();
        let params: Params =
            url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let unsupported = || {
            reject(
                Status::METHOD_NOT_ALLOWED,
                "UNSUPPORTED",
                "Check the method for this registry operation.",
            )
        };
        if path.is_empty() {
            return if read {
                Ok(Json(json!({})).into_response())
            } else {
                Err(unsupported())
            };
        }
        if path == "_catalog" {
            if !identity.as_ref().ok_or_else(challenge)?.admin {
                return Err(denied("Only administrators can list the registry catalog."));
            }
            if !read {
                return Err(unsupported());
            }
            return self.list(None, &params).await;
        }

        // Work backwards so path components called "manifests" or "blobs"
        // are legal even inside a multi-component repository.
        let unknown = || {
            reject(
                Status::NOT_FOUND,
                "UNSUPPORTED",
                "Check the registry endpoint path.",
            )
        };
        let (prefix, tail) = path
            .trim_end_matches('/')
            .rsplit_once('/')
            .ok_or_else(unknown)?;
        let tail = percent_decode_str(tail)
            .decode_utf8()
            .map_err(|_| unknown())?;
        let (repo, kind) = if let Some(repo) = prefix.strip_suffix("/blobs/uploads") {
            (repo, "session")
        } else {
            prefix.rsplit_once('/').ok_or_else(unknown)?
        };
        name(repo)?;
        let actor = if !read || kind == "session" {
            let actor = identity.as_ref().ok_or_else(challenge)?;
            if method == Method::DELETE && kind != "session" {
                if !actor.delete {
                    return Err(denied("Deleting published content requires write access."));
                }
            } else if !actor.push {
                return Err(denied(
                    "This credential can only pull images. Ask an administrator for push access.",
                ));
            }
            if !actor.admin && actor.username != owner(repo) {
                return Err(denied(
                    "Only the owner or an administrator can modify this repository.",
                ));
            }
            actor.username.as_str()
        } else {
            ""
        };
        let reference = tail.as_ref();
        let response = match (kind, reference, method.clone()) {
            ("tags", "list", Method::GET | Method::HEAD) => self.list(Some(repo), &params).await,
            ("blobs", "uploads", Method::POST) => {
                self.start(repo, actor, headers, &params, body).await
            }
            ("session", id, method) => {
                self.session(
                    repo,
                    actor,
                    id,
                    super::blobs::Upload {
                        method,
                        headers,
                        params: &params,
                        body,
                    },
                )
                .await
            }
            ("blobs", d, method) => {
                digest(d)?;
                match method {
                    Method::GET | Method::HEAD => {
                        self.blob(repo, d, headers, method == Method::HEAD).await
                    }
                    Method::DELETE => {
                        self.delete_blob(repo, d).await?;
                        Ok(Status::ACCEPTED.into_response())
                    }
                    _ => Err(unsupported()),
                }
            }
            ("manifests", r, method) => {
                if read && !r.contains(':') {
                    tag(r).map_err(|_| unknown_manifest())?
                } else {
                    self::reference(r)?;
                }
                match method {
                    Method::GET | Method::HEAD => self.manifest(repo, r, headers).await,
                    Method::PUT => self.put(repo, r, headers, body).await,
                    Method::DELETE => {
                        if r.contains(':') {
                            self.delete_digest(repo, r).await?
                        } else {
                            self.delete_tag(repo, r).await?
                        }
                        Ok(Status::ACCEPTED.into_response())
                    }
                    _ => Err(unsupported()),
                }
            }
            ("referrers", d, Method::GET | Method::HEAD) => {
                digest(d)?;
                self.referrers(repo, d, &params).await
            }
            _ => Err(unsupported()),
        }?;
        // Audit published content, not every chunk of a resumable upload.
        if !read
            && (kind == "manifests"
                || response.status() == Status::CREATED
                || (kind == "blobs" && method == Method::DELETE))
            && let Some(actor) = identity
        {
            self.0.auth.changed(&actor, repo, path, &method).await;
        }
        Ok(response)
    }

    async fn list(&self, repo: Option<&str>, params: &Params) -> Result<Response> {
        let n = params
            .get("n")
            .map(|v| v.parse::<u32>())
            .transpose()
            .map_err(|_| {
                reject(
                    Status::BAD_REQUEST,
                    "UNSUPPORTED",
                    "Use a nonnegative page size.",
                )
            })?
            .unwrap_or(1000)
            .min(10000);
        let last = params.get("last").map(String::as_str).unwrap_or("");
        let mut db = self.0.db.acquire().await?;
        let mut entries: Vec<String> = if let Some(repo) = repo {
            if !last.is_empty() {
                tag(last)?;
            }
            super::management::exists(&mut db, repo).await?;
            sqlx::query_scalar(
                "SELECT tag FROM tags WHERE repo=? AND (tag COLLATE NOCASE,tag)>(?,?)
                 ORDER BY tag COLLATE NOCASE,tag LIMIT ?",
            )
            .bind(repo)
            .bind(last)
            .bind(last)
            .bind(n + 1)
            .fetch_all(&mut *db)
            .await?
        } else {
            sqlx::query_scalar("SELECT name FROM repositories WHERE name>? ORDER BY name LIMIT ?")
                .bind(last)
                .bind(n + 1)
                .fetch_all(&mut *db)
                .await?
        };
        let mut builder = Response::builder().header(header::CONTENT_TYPE, "application/json");
        if entries.len() > n as usize && n != 0 {
            let path = repo.map_or("_catalog".into(), |r| format!("{r}/tags/list"));
            builder = builder.header(
                header::LINK,
                format!(
                    "</v2/{path}?n={n}&last={}>; rel=\"next\"",
                    entries[n as usize - 1]
                ),
            );
        }
        entries.truncate(n as usize);
        let value = match repo {
            Some(r) => json!({"name":r,"tags":entries}),
            None => json!({"repositories":entries}),
        };
        Ok(builder.body(Body::from(serde_json::to_vec(&value)?))?)
    }
}
