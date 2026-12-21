use std::collections::BTreeMap;

use quark_model::{Service, ServiceSpec, job::reason};
use thiserror::Error;

use crate::{
    Kind, Reservation, Snapshot, Time,
    accounting::{Budget, quota_message},
    deadline,
    placement::Shape,
    rate,
};

/// Services do not queue. Retry with a smaller request or when room or quota returns.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AdmissionError {
    /// No simultaneous placement for every requested replica.
    #[error("{0}")]
    Capacity(String),
    /// The owner cannot reserve the additional rate.
    #[error("{0}")]
    Quota(String),
}

impl AdmissionError {
    /// Stable reason code for controllers and API clients.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Capacity(_) => reason::CAPACITY,
            Self::Quota(_) => reason::QUOTA,
        }
    }
}

/// Place a new, validated service. Apply the default TTL only on creation.
pub fn admit_service(
    spec: &ServiceSpec,
    owner: &str,
    snapshot: &Snapshot,
) -> Result<Vec<String>, AdmissionError> {
    let expiry = if spec.persistent {
        None
    } else {
        let ttl = spec.ttl.unwrap_or(snapshot.settings.defaults.service_ttl);
        Some(deadline(snapshot.now, ttl).ok_or_else(|| {
            AdmissionError::Quota(
                "The service lifetime cannot be reserved. Choose a shorter positive lifetime."
                    .into(),
            )
        })?)
    };
    admit(spec, owner, None, spec.replicas, expiry, snapshot)
}

/// Place only the replicas missing from the desired count in service.spec.
/// Existing pods retain their admitted resources, rates and expiry.
pub fn admit_scale_up(
    service: &Service,
    snapshot: &Snapshot,
) -> Result<Vec<String>, AdmissionError> {
    let present = snapshot
        .pods
        .iter()
        .filter(|p| p.kind == Kind::Service && p.id == service.id)
        .count() as u32;
    let count = service.spec.replicas.saturating_sub(present);
    if count == 0 {
        return Ok(Vec::new());
    }
    additional(service, count, snapshot)
}

/// Place one surge replica of the updated spec while all old replicas still run.
/// Repeat against a fresh snapshot for each step of the rollout.
pub fn admit_rollout(service: &Service, snapshot: &Snapshot) -> Result<String, AdmissionError> {
    additional(service, 1, snapshot)?.pop().ok_or_else(|| {
        AdmissionError::Capacity(
            "No node has room for the additional replica. Wait for capacity before rolling out."
                .into(),
        )
    })
}

fn additional(
    service: &Service,
    count: u32,
    snapshot: &Snapshot,
) -> Result<Vec<String>, AdmissionError> {
    let expiry = if service.spec.persistent {
        None
    } else {
        Some(service.expires_at.filter(|t| *t > snapshot.now).ok_or_else(|| AdmissionError::Quota(
            "The temporary service needs a future expiry. Extend its lifetime before adding replicas.".into()
        ))?)
    };
    admit(
        &service.spec,
        &service.owner,
        Some(&service.id),
        count,
        expiry,
        snapshot,
    )
}

fn admit(
    spec: &ServiceSpec,
    owner: &str,
    existing: Option<&str>,
    count: u32,
    end: Option<Time>,
    snapshot: &Snapshot,
) -> Result<Vec<String>, AdmissionError> {
    let account = snapshot.owners.get(owner).ok_or_else(|| {
        AdmissionError::Quota(
            "The owner's policy is missing. Refresh the account before admitting replicas.".into(),
        )
    })?;
    let request = Reservation {
        start: snapshot.now,
        end,
        rate: rate(snapshot.settings.cu.rate(&spec.resources), count),
    };
    Budget::new(owner, account, snapshot)
        .check(request, None)
        .map_err(|w| AdmissionError::Quota(quota_message(w)))?;
    let shape = Shape::service(spec, owner, count, snapshot);
    let mut spread = BTreeMap::new();
    for pod in &snapshot.pods {
        if pod.kind == Kind::Service && Some(pod.id.as_str()) == existing {
            *spread.entry(pod.node.clone()).or_default() += 1;
        }
    }
    shape.place(shape.room(&snapshot.pods, None, &[]), Some(spread)).ok_or_else(|| AdmissionError::Capacity(
        format!("Eligible nodes lack room for the requested replicas ({count} at {} each). Reduce the replica count or resources.", spec.resources)
    ))
}
