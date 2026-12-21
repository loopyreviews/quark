use crate::{DATASOURCE, DashboardError, Viewer, check_uid, dashboard, http_client};
use quark_model::{DashboardSpec, Role, ids::validate_username};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};

/// Replace this header at the authenticated Grafana reverse proxy.
pub const USER_HEADER: &str = "X-WEBAUTH-USER";
/// Set this to the value from grafana_role at the proxy.
pub const ROLE_HEADER: &str = "X-WEBAUTH-ROLE";
/// Authenticate datasource callbacks with this secret header before trusting X-Grafana-User.
pub const DATASOURCE_HEADER: &str = "X-Quark-Datasource";

/// Grafana environment, excluding credentials. Pass the public Quark base URL.
/// Only the loopback Quark proxy should be able to connect to this listener.
pub fn grafana_env(base: &str) -> Vec<(&'static str, String)> {
    let mut settings: Vec<_> = [
        ("GF_SERVER_HTTP_ADDR", "127.0.0.1"),
        ("GF_SERVER_SERVE_FROM_SUB_PATH", "true"),
        ("GF_AUTH_PROXY_ENABLED", "true"),
        ("GF_AUTH_PROXY_WHITELIST", "127.0.0.1"),
        ("GF_SECURITY_DISABLE_INITIAL_ADMIN_CREATION", "true"),
        ("GF_USERS_AUTO_ASSIGN_ORG_ROLE", "Viewer"),
        ("GF_USERS_ALLOW_SIGN_UP", "false"),
        ("GF_LOG_MODE", "console"),
        ("GF_AUTH_PROXY_HEADER_NAME", USER_HEADER),
        ("GF_AUTH_PROXY_HEADER_PROPERTY", "username"),
        ("GF_AUTH_PROXY_AUTO_SIGN_UP", "true"),
        ("GF_AUTH_PROXY_SYNC_TTL", "0"),
        ("GF_AUTH_PROXY_HEADERS", "Role:X-WEBAUTH-ROLE"),
        ("GF_AUTH_PROXY_ENABLE_LOGIN_TOKEN", "false"),
        ("GF_AUTH_DISABLE_LOGIN_FORM", "true"),
        ("GF_AUTH_BASIC_ENABLED", "false"),
        ("GF_AUTH_ANONYMOUS_ENABLED", "false"),
        ("GF_SECURITY_ALLOW_EMBEDDING", "true"),
        ("GF_USERS_DEFAULT_THEME", "light"),
        ("GF_DATAPROXY_SEND_USER_HEADER", "true"),
        ("GF_ANALYTICS_REPORTING_ENABLED", "false"),
        ("GF_ANALYTICS_CHECK_FOR_UPDATES", "false"),
        ("GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES", "false"),
        ("GF_PLUGINS_PREINSTALL_DISABLED", "true"),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.into()))
    .collect();
    settings.push((
        "GF_SERVER_ROOT_URL",
        format!("{}/grafana/", base.trim_end_matches('/')),
    ));
    settings
}

/// Quark edits dashboards on behalf of members. Only admins manage Grafana.
pub fn grafana_role(role: Role) -> &'static str {
    if role == Role::Admin {
        "Admin"
    } else {
        "Viewer"
    }
}

/// Failure reconciling Grafana state.
#[derive(Debug, thiserror::Error)]
pub enum GrafanaError {
    /// Invalid dashboard or identifier.
    #[error(transparent)]
    Dashboard(#[from] DashboardError),
    /// Configuration, connection, timeout or response decoding failure.
    #[error("Check the Grafana sidecar and proxy configuration. {0}")]
    Transport(#[from] reqwest::Error),
    /// HTTP error response. Do not echo request bodies containing credentials.
    #[error("Grafana returned {0}. Check the proxy role and resource identifiers.")]
    Status(StatusCode),
    /// No usable user or dashboard in a success response.
    #[error("Check the Grafana proxy login and API response.")]
    InvalidResponse,
}

/// Local auth-proxy client. Supply Grafana's internal origin, without /grafana.
#[derive(Clone)]
pub struct Grafana {
    base: String,
    http: reqwest::Client,
}

fn checked(response: Response) -> Result<Response, GrafanaError> {
    if !response.status().is_success() {
        return Err(GrafanaError::Status(response.status()));
    }
    Ok(response)
}

impl Grafana {
    /// Construct from QUARK_GRAFANA_URL.
    pub fn new(base: &str) -> Result<Self, GrafanaError> {
        Ok(Self {
            base: format!("{}/grafana/api", base.trim_end_matches('/')),
            http: http_client()?,
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header(USER_HEADER, "admin")
            .header(ROLE_HEADER, "Admin")
    }

    /// Check Grafana and its database.
    pub async fn health(&self) -> Result<(), GrafanaError> {
        let body: Value = checked(self.request(Method::GET, "/health").send().await?)?
            .json()
            .await?;
        if body["database"] != "ok" {
            return Err(GrafanaError::InvalidResponse);
        }
        Ok(())
    }

    /// Provision or synchronize the proxy user. Returns the Grafana numeric ID.
    pub async fn ensure_user(&self, user: Viewer<'_>) -> Result<u64, GrafanaError> {
        validate_username(user.username).map_err(|e| DashboardError(e.to_string()))?;
        let role = grafana_role(user.role);
        let r = self
            .http
            .get(format!("{}/user", self.base))
            .header(USER_HEADER, user.username)
            .header(ROLE_HEADER, role)
            .send()
            .await?;
        let body: Value = checked(r)?.json().await?;
        if body["login"] != user.username {
            return Err(GrafanaError::InvalidResponse);
        }
        let id = body["id"].as_u64().ok_or(GrafanaError::InvalidResponse)?;
        checked(
            self.request(Method::PATCH, &format!("/org/users/{id}"))
                .json(&json!({"role":role}))
                .send()
                .await?,
        )?;
        Ok(id)
    }

    /// Ensure a stable folder and replace inherited viewer permissions with
    /// the owner. The platform folder is restricted to administrators.
    pub async fn ensure_folder(&self, owner: Viewer<'_>) -> Result<String, GrafanaError> {
        let user = if owner.username == "platform" {
            None
        } else {
            Some(self.ensure_user(owner).await?)
        };
        let uid = format!("quark-{}", owner.username);
        let path = format!("/folders/{uid}");
        let r = self.request(Method::GET, &path).send().await?;
        if r.status() == StatusCode::NOT_FOUND {
            let created = self
                .request(Method::POST, "/folders")
                .json(&json!({"uid":uid,"title":owner.username}))
                .send()
                .await?;
            if matches!(
                created.status(),
                StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED
            ) {
                checked(self.request(Method::GET, &path).send().await?)?;
            } else {
                checked(created)?;
            }
        } else {
            checked(r)?;
        }
        {
            let items = if let Some(id) = user {
                json!([{"userId":id,"permission":1}])
            } else {
                json!([{"role":"Admin","permission":4}])
            };
            checked(
                self.request(Method::POST, &format!("{path}/permissions"))
                    .json(&json!({"items":items}))
                    .send()
                    .await?,
            )?;
        }
        Ok(uid)
    }

    /// Reconcile an existing datasource as well as first provisioning, so
    /// changes to the internal address or datasource secret take effect.
    pub async fn ensure_datasource(&self, quark: &str, secret: &str) -> Result<(), GrafanaError> {
        if secret.is_empty() {
            return Err(DashboardError("Configure the datasource secret.".into()).into());
        }
        let body = json!({
            "uid":DATASOURCE,"name":"Quark","type":"prometheus","access":"proxy","isDefault":true,
            "url":format!("{}/internal/prom",quark.trim_end_matches('/')),
            "jsonData":{"httpMethod":"POST","httpHeaderName1":DATASOURCE_HEADER,"prometheusType":"Prometheus","prometheusVersion":"3.5.1","timeInterval":"15s"},
            "secureJsonData":{"httpHeaderValue1":secret}
        });
        let path = format!("/datasources/uid/{DATASOURCE}");
        let lookup = self.request(Method::GET, &path).send().await?;
        if lookup.status() == StatusCode::NOT_FOUND {
            let r = self
                .request(Method::POST, "/datasources")
                .json(&body)
                .send()
                .await?;
            if r.status() != StatusCode::CONFLICT {
                checked(r)?;
                return Ok(());
            }
        } else {
            checked(lookup)?;
        }
        checked(self.request(Method::PUT, &path).json(&body).send().await?)?;
        Ok(())
    }

    /// Create or update in an ensured folder. Returns the relative kiosk URL.
    pub async fn save(
        &self,
        folder: &str,
        uid: &str,
        spec: &DashboardSpec,
    ) -> Result<String, GrafanaError> {
        check_uid(folder)?;
        let model = dashboard(uid, spec)?;
        let r = self
            .request(Method::POST, "/dashboards/db")
            .json(&json!({
                "dashboard":model,"folderUid":folder,"overwrite":true
            }))
            .send()
            .await?;
        let body: Value = checked(r)?.json().await?;
        let url = body["url"].as_str().ok_or(GrafanaError::InvalidResponse)?;
        let path = url.strip_prefix("/grafana").unwrap_or(url);
        if !path.starts_with(&format!("/d/{uid}/")) {
            return Err(GrafanaError::InvalidResponse);
        }
        Ok(format!("/grafana{path}?kiosk"))
    }

    /// Return only dashboards tagged by the Quark renderer. Keep paging
    /// until Grafana returns fewer than the requested number.
    pub async fn managed(&self) -> Result<Vec<String>, GrafanaError> {
        let mut uids = Vec::new();
        for page in 1.. {
            let r = self
                .request(Method::GET, "/search")
                .query(&[
                    ("type", "dash-db"),
                    ("tag", "quark-managed"),
                    ("limit", "500"),
                    ("page", &page.to_string()),
                ])
                .send()
                .await?;
            let items: Vec<Value> = checked(r)?.json().await?;
            for item in &items {
                let uid = item["uid"].as_str().ok_or(GrafanaError::InvalidResponse)?;
                uids.push(uid.to_owned());
            }
            if items.len() < 500 {
                break;
            }
        }
        Ok(uids)
    }

    /// Skip writes when the folder and all fields owned by Quark agree.
    pub async fn ensure_dashboard(
        &self,
        folder: &str,
        uid: &str,
        spec: &DashboardSpec,
    ) -> Result<(), GrafanaError> {
        let model = dashboard(uid, spec)?;
        let r = self
            .request(Method::GET, &format!("/dashboards/uid/{uid}"))
            .send()
            .await?;
        if r.status() != StatusCode::NOT_FOUND {
            let stored: Value = checked(r)?.json().await?;
            if stored["meta"]["folderUid"] == folder
                && model
                    .as_object()
                    .is_some_and(|obj| obj.iter().all(|(k, v)| stored["dashboard"][k] == *v))
            {
                return Ok(());
            }
        }
        self.save(folder, uid, spec).await?;
        Ok(())
    }

    /// Delete by stable dashboard UID. Missing dashboards are already reconciled.
    pub async fn delete(&self, uid: &str) -> Result<(), GrafanaError> {
        check_uid(uid)?;
        let r = self
            .request(Method::DELETE, &format!("/dashboards/uid/{uid}"))
            .send()
            .await?;
        if r.status() != StatusCode::NOT_FOUND {
            checked(r)?;
        }
        Ok(())
    }
}

#[test]
fn proxy_settings() {
    let env: std::collections::BTreeMap<_, _> =
        grafana_env("https://example.com/").into_iter().collect();
    assert_eq!(env["GF_SERVER_ROOT_URL"], "https://example.com/grafana/");
    assert_eq!(env["GF_SERVER_HTTP_ADDR"], "127.0.0.1");
    assert_eq!(env["GF_AUTH_PROXY_HEADER_NAME"], USER_HEADER);
    assert_eq!(env["GF_AUTH_PROXY_HEADERS"], format!("Role:{ROLE_HEADER}"));
    assert_eq!(env["GF_DATAPROXY_SEND_USER_HEADER"], "true");
    assert_eq!(grafana_role(Role::Member), "Viewer");
    assert_eq!(grafana_role(Role::Viewer), "Viewer");
    assert_eq!(grafana_role(Role::Admin), "Admin");
}
