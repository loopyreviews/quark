//! Nodes: the machines Quark schedules onto.
//!
//! Quark learns its nodes from the cluster. What it adds is its own view of each one: which pool
//! it is in, whether Quark may place work on it, and how much of it is held back for the machine
//! itself and for whatever else runs there.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::cu::Cu;
use crate::resources::Resources;

/// The pool of a node that has not been given one.
pub const DEFAULT_POOL: &str = "default";

/// Live use of a node, as the cluster reports it. For display only: never for accounting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveUsage {
    pub cpu: crate::resources::Cpu,
    pub memory: crate::resources::Memory,
}

/// A node as the API returns it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    /// The cluster says it is ready.
    pub ready: bool,
    /// Quark may place new work on it. An admin switches this off to drain a node.
    pub schedulable: bool,
    pub pool: String,
    /// Runtimes it offers.
    pub runtimes: Vec<crate::job::Runtime>,
    /// What the machine has.
    pub capacity: Resources,
    /// What the cluster lets pods use.
    pub allocatable: Resources,
    /// Held back by Quark for the machine and for what runs outside Quark.
    pub reserve: Resources,
    /// Requested by pods that are not Quark workloads.
    pub other: Resources,
    /// Held by Quark workloads.
    pub allocated: Resources,
    /// What a new Quark workload can still get: allocatable minus reserve, other and allocated.
    pub free: Resources,
    /// Units per hour at full use of what Quark may schedule.
    pub capacity_rate: Cu,
    /// Units per hour held right now.
    pub rate: Cu,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<LiveUsage>,
    /// Quark workloads on it.
    pub workloads: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "NodeInfo::is_empty")]
    pub info: NodeInfo,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

/// What the cluster says about the machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeInfo {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub os: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kubelet: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
}

impl NodeInfo {
    pub fn is_empty(&self) -> bool {
        *self == NodeInfo::default()
    }
}

/// An admin's changes to Quark's view of a node.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedulable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// Replaces the node's reserve. Send `null` fields as zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve: Option<Resources>,
}
