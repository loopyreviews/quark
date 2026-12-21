//! Resolve only Quark shorthand. The submitted spec remains the display value.
use super::{Images, failure, policy::credential, registry};
use crate::{
    AppState,
    seams::{ImageResolver, PullCredential, ResolvedImage, has_registry_host},
    work::snapshot::node_of,
};
use async_trait::async_trait;
use http::StatusCode;
use quark_model::{ApiError, Node, Resources, Runtime, Violation, VolumeMount};
use quark_registry::Error;
use quark_sched::Snapshot;
use quark_store::UserRow;
use std::collections::BTreeSet;

pub(super) fn local(image: &str) -> bool {
    image
        .split_once('/')
        .is_some_and(|(first, _)| !has_registry_host(first))
}

fn arch(node: &Node) -> Option<String> {
    let name = if node.info.arch.is_empty() {
        node.labels.get("kubernetes.io/arch")?
    } else {
        &node.info.arch
    };
    match name.as_str() {
        "" => None,
        "x86_64" => Some("amd64".into()),
        "aarch64" => Some("arm64".into()),
        _ => Some(name.clone()),
    }
}

fn eligible(n: &Node) -> bool {
    n.ready && n.schedulable && n.runtimes.contains(&Runtime::Container)
}

pub(crate) async fn architectures(
    state: &AppState,
    owner: Option<&UserRow>,
) -> Result<Vec<String>, ApiError> {
    let Some(user) = owner else {
        return Ok(Vec::new());
    };
    let policy = state.policy_of(user);
    let reserve = state.settings().defaults.node_reserve;
    let nodes = state
        .store
        .nodes()
        .await
        .map_err(|_| failure(Error::Unavailable))?;
    Ok(nodes
        .iter()
        .filter(|n| n.gone_at.is_none() && policy.allows_pool(&n.pool))
        .map(|n| node_of(n, reserve))
        .filter(eligible)
        .filter_map(|n| arch(&n))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

/// Match scheduler eligibility before subtracting temporary pod allocations.
pub(crate) fn candidates(
    snap: &Snapshot,
    owner: &UserRow,
    node: &Option<String>,
    pool: &Option<String>,
    resources: Resources,
    volumes: &[VolumeMount],
) -> Vec<String> {
    let Some(account) = snap.owners.get(&owner.username) else {
        return vec![];
    };
    let bound = snap.volume_nodes.get(&owner.username);
    snap.nodes
        .iter()
        .filter(|n| {
            eligible(n)
                && account.policy.allows_pool(&n.pool)
                && node.as_ref().is_none_or(|name| name == &n.name)
                && pool.as_ref().is_none_or(|p| p == &n.pool)
                && volumes.iter().all(|v| {
                    bound
                        .and_then(|b| b.get(&v.name))
                        .is_none_or(|name| name == &n.name)
                })
                && resources.fits_in(
                    &n.allocatable
                        .saturating_sub(&n.reserve)
                        .saturating_sub(&n.other),
                )
        })
        .filter_map(arch)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn invalid(code: &str, message: String) -> ApiError {
    ApiError::validation(vec![Violation::new("image", code, message)])
}

#[async_trait]
impl ImageResolver for Images {
    async fn resolve(
        &self,
        state: &AppState,
        owner: &UserRow,
        image: &str,
    ) -> Result<ResolvedImage, ApiError> {
        let arches = if local(image) {
            architectures(state, Some(owner)).await?
        } else {
            vec![]
        };
        self.resolve_for(state, owner, image, &arches).await
    }

    async fn resolve_for(
        &self,
        state: &AppState,
        _owner: &UserRow,
        image: &str,
        arches: &[String],
    ) -> Result<ResolvedImage, ApiError> {
        if !local(image) {
            return Ok(ResolvedImage {
                reference: image.to_string(),
                pull: None,
            });
        }
        let (repo, tag) = image
            .rsplit_once('@')
            .or_else(|| image.rsplit_once(':'))
            .unwrap_or((image, "latest"));
        let reg = registry(state).await?;
        let resolved = match reg.resolve(image).await {
            Ok(r) => r,
            Err(Error::Rejected {
                status: StatusCode::NOT_FOUND,
                ..
            }) => {
                let mut tags = match super::policy::with_pins(reg.tags(repo)).await {
                    Ok(tags) => tags,
                    Err(Error::Rejected {
                        status: StatusCode::NOT_FOUND,
                        ..
                    }) => vec![],
                    Err(e) => return Err(failure(e)),
                };
                tags.sort_by_cached_key(|t| strsim::levenshtein(tag, &t.tag));
                let near = if tags.is_empty() {
                    "There are no tags in this repository.".into()
                } else {
                    format!(
                        "Nearest tags are {}.",
                        tags.iter()
                            .take(5)
                            .map(|t| t.tag.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                let push = if image.contains('@') { repo } else { image };
                return Err(invalid(
                    "image_not_found",
                    format!(
                        "Quark has no image {image}. {near} Push it with quark image push {push} --docker IMAGE. Alternatively, to pull from Docker Hub, write docker.io/{image}."
                    ),
                ));
            }
            Err(Error::Rejected { message, .. }) => return Err(invalid("invalid_image", message)),
            Err(e) => return Err(failure(e)),
        };
        if let Some(first) = arches.first()
            && !resolved.platforms.iter().any(|p| {
                p.strip_prefix("linux/")
                    .is_some_and(|a| arches.iter().any(|n| a == n))
            })
        {
            let platforms = if resolved.platforms.is_empty() {
                "no known platforms".into()
            } else {
                resolved.platforms.join(", ")
            };
            return Err(invalid(
                "image_platform",
                format!(
                    "{image} has {platforms}. Eligible nodes need Linux on {}. Rebuild with docker build --platform linux/{first} and push the image again.",
                    arches.join(", ")
                ),
            ));
        }
        Ok(ResolvedImage {
            reference: format!(
                "{}/{repo}@{}",
                state.config.registry.pull_host, resolved.digest
            ),
            pull: Some(credential(state)),
        })
    }

    async fn pull(
        &self,
        state: &AppState,
        _owner: &UserRow,
        written: &str,
        pinned: &str,
    ) -> Result<Option<PullCredential>, ApiError> {
        if !local(written) {
            return Ok(None);
        }
        let login = credential(state);
        if !pinned.starts_with(&format!("{}/", login.host)) {
            return Err(ApiError::unavailable(
                "The stored image host no longer matches QUARK_REGISTRY_PULL_HOST. Restore the configured pull host.",
            ));
        }
        Ok(Some(login))
    }
}
